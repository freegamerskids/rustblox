//! Engine wiring for the effects subsystem.
//!
//! [`EffectsHost`] mirrors the `ParticleEmitter`, `Beam`, `Trail`, legacy
//! `Fire`/`Smoke`/`Sparkles` and `Explosion` instances into the
//! dom-independent [`rbx_effects`] store, implements the script-facing effect
//! methods, runs the row-5 blast phase through the physics provider and runs
//! the row-13 visual effects phase before the render snapshot is built.
//!
//! The visual state is client-only: a server host still mirrors instances and
//! detonates explosions, but [`Effects`] never advances its particles.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rbx_dom::{Dom, Instance};
use rbx_effects::{
    AttachmentPair, AttachmentSample, BeamProperties, BlastFrame, BlastWorld, BuiltinTexture,
    Camera, EffectFrame, EffectId, Effects, ExplosionProperties, ExplosionType, FrameEffects,
    ParticleEmitterProperties, ParticleFlipbookLayout, ParticleFlipbookMode, ParticleInstance,
    ParticleOrientation, SceneInput, TextureId, TextureMode, TextureSet, TrailProperties,
};
use rbx_math::{CFrame, NumberRange, Vector2, Vector3};
use rbx_render::{EffectDraw, EffectLayers, RenderId, TextureData};
use rbx_script::{
    EffectApiError, EffectService, PhysicsStep, PhysicsStepOutput, ScriptContextKind,
    ScriptMetadata,
};
use rbx_variant::{Content, Ref, Variant};

use super::assets::SharedContentHost;
use super::physics::PhysicsWorldProvider;
use super::scene::{
    bool_property, cframe_property, color_sequence_property, color3_property, enum_property,
    f32_property, number_sequence_property, ref_property, vector2_property, vector3_property,
};

/// The classes whose visual state the effects phase owns.
const EFFECT_CLASSES: &[&str] = &[
    "ParticleEmitter",
    "Beam",
    "Trail",
    "Fire",
    "Smoke",
    "Sparkles",
    "Explosion",
];

/// The world axis used by camera-facing orientation modes.
const WORLD_UP: Vector3 = Vector3::Y_AXIS;

/// One mirrored effect instance.
#[derive(Debug, Clone)]
struct MirroredEffect {
    id: EffectId,
    class: String,
}

/// One effect instance and the instances its anchor reads each frame.
struct AnchorWatch {
    effect: Instance,
    deps: Vec<(Instance, u64)>,
}

/// The integration-owned effects state for one engine.
pub struct EffectsHost {
    dom: Rc<Dom>,
    metadata: Rc<dyn ScriptMetadata>,
    content: Option<SharedContentHost>,
    physics: Option<Weak<RefCell<PhysicsWorldProvider>>>,
    store: Effects,
    textures: TextureSet,
    texture_data: HashMap<u32, Arc<TextureData>>,
    effects: HashMap<Ref, MirroredEffect>,
    order: Vec<Ref>,
    frame: FrameEffects,
    frame_delta: f64,
    /// Tree revision the mirror was last reconciled with.
    synced_revision: Option<u64>,
    /// Tree revision the explosion membership was last reconciled with.
    synced_explosion_revision: Option<u64>,
    /// Per-effect anchor dependencies and their change epochs.
    anchor_watch: Vec<AnchorWatch>,
}

impl std::fmt::Debug for EffectsHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EffectsHost")
            .field("side", &self.store.side())
            .field("instances", &self.effects.len())
            .field("frames", &self.frame.frames.len())
            .finish_non_exhaustive()
    }
}

/// The render-facing view of one effects phase.
#[derive(Debug)]
pub struct EffectRenderData<'a> {
    /// The output of the most recent effects phase.
    pub frame: &'a FrameEffects,
    /// The decoded texture of every resolved effect texture id.
    pub textures: &'a HashMap<u32, Arc<TextureData>>,
}

impl EffectRenderData<'_> {
    /// The decoded texture for a resolved effect texture id.
    pub fn texture(&self, id: Option<TextureId>) -> Option<Arc<TextureData>> {
        id.and_then(|id| self.textures.get(&id.get()).cloned())
    }
}

impl EffectsHost {
    /// Builds the effects state for one engine.
    pub fn new(
        dom: Rc<Dom>,
        metadata: Rc<dyn ScriptMetadata>,
        kind: ScriptContextKind,
        content: Option<SharedContentHost>,
        session_seed: u64,
    ) -> Self {
        let side = if kind == ScriptContextKind::Client {
            rbx_effects::Side::Client
        } else {
            rbx_effects::Side::Server
        };
        let textures = TextureSet::new();
        let mut host = Self {
            dom,
            metadata,
            content,
            physics: None,
            store: Effects::with_side(session_seed, side),
            textures,
            texture_data: HashMap::new(),
            effects: HashMap::new(),
            order: Vec::new(),
            frame: FrameEffects::default(),
            frame_delta: 0.0,
            synced_revision: None,
            synced_explosion_revision: None,
            anchor_watch: Vec::new(),
        };
        for builtin in [
            BuiltinTexture::Sparkle,
            BuiltinTexture::Flame,
            BuiltinTexture::Smoke,
            BuiltinTexture::DetailCloud,
            BuiltinTexture::WarpNoise,
        ] {
            let id = host.textures.builtin(builtin);
            host.cache_texture(id);
        }
        host
    }

    /// Installs the weak physics reference used for velocity inheritance.
    pub fn set_physics(&mut self, physics: Weak<RefCell<PhysicsWorldProvider>>) {
        self.physics = Some(physics);
    }

    /// The session effects seed.
    pub const fn session_seed(&self) -> u64 {
        self.store.session_seed()
    }

    /// The effects store, for integration tests and later systems.
    pub const fn store(&self) -> &Effects {
        &self.store
    }

    /// The output of the most recent visual effects phase.
    pub const fn frame(&self) -> &FrameEffects {
        &self.frame
    }

    /// The render-facing view of the most recent phase.
    pub(crate) fn render_data(&self) -> EffectRenderData<'_> {
        EffectRenderData {
            frame: &self.frame,
            textures: &self.texture_data,
        }
    }

    /// The number of live particles of an emitter or legacy effect.
    pub fn particle_count(&self, instance: Ref) -> Option<usize> {
        let id = self.effects.get(&instance)?.id;
        if let Some(emitter) = self.store.emitter(id) {
            return Some(emitter.active_particle_count());
        }
        None
    }

    /// The number of recorded cross-sections of a trail.
    pub fn trail_cross_section_count(&self, instance: Ref) -> Option<usize> {
        let id = self.effects.get(&instance)?.id;
        self.store
            .trail(id)
            .map(|trail| trail.cross_section_count())
    }

    /// The number of drawn segments of a trail in the last phase.
    pub fn trail_segment_count(&self, instance: Ref) -> Option<usize> {
        let id = self.effects.get(&instance)?.id;
        self.frame
            .trails()
            .find(|frame| frame.id == id)
            .map(|frame| frame.visual.segments.len())
    }

    /// Implements `ParticleEmitter:Emit`.
    pub fn emit(&mut self, instance: &Instance, count: i32) -> usize {
        let Some(id) = self.ensure_instance(instance) else {
            return 0;
        };
        self.sync_properties(instance, instance.class_name());
        self.update_anchor(instance, instance.class_name());
        self.store.emit(id, count)
    }

    /// Implements `ParticleEmitter:Clear` and `Trail:Clear`.
    pub fn clear(&mut self, instance: &Instance) -> bool {
        let Some(id) = self.ensure_instance(instance) else {
            return false;
        };
        self.store.clear(id)
    }

    /// Implements `Beam:SetTextureOffset`.
    pub fn set_texture_offset(&mut self, instance: &Instance, offset: f32) -> bool {
        let Some(id) = self.ensure_instance(instance) else {
            return false;
        };
        let Some(beam) = self.store.beam_mut(id) else {
            return false;
        };
        beam.set_texture_offset(offset);
        true
    }

    /// Runs the row-5 blast phase and returns the records the host applies.
    ///
    /// The caller supplies the Workspace part and joint snapshots in
    /// depth-first child order. Explosion membership is refreshed here so an
    /// instance created before row 5 detonates in the same frame.
    pub fn blast_phase(
        &mut self,
        frame_delta: f64,
        parts: &[rbx_effects::PartSnapshot],
        joints: &[rbx_effects::JointSnapshot],
    ) -> BlastFrame {
        self.sync_explosions();
        let world = BlastWorld::new(parts, joints);
        self.store.blast_phase(frame_delta, &world)
    }

    /// Runs the client visual effects phase.
    ///
    /// A server host returns an empty frame and keeps no visual state.
    pub fn step_frame(&mut self, frame_delta: f64) {
        self.frame_delta = if frame_delta.is_finite() && frame_delta > 0.0 {
            frame_delta
        } else {
            0.0
        };
        self.sync_instances(false);
        let camera = self.camera();
        let wind = self.global_wind();
        let scene = SceneInput::new(camera, wind, &self.textures);
        self.frame = self.store.step(self.frame_delta, &scene);
    }

    /// The last frame delta the effects phase used.
    pub const fn frame_delta(&self) -> f64 {
        self.frame_delta
    }

    fn ensure_instance(&mut self, instance: &Instance) -> Option<EffectId> {
        let referent = instance.referent();
        if let Some(mirrored) = self.effects.get(&referent) {
            return Some(mirrored.id);
        }
        let class = instance.class_name();
        if !EFFECT_CLASSES.contains(&class) {
            return None;
        }
        let id = EffectId::new(referent.get());
        let full_name = instance.get_full_name();
        let inserted = match class {
            "ParticleEmitter" => self.store.insert_emitter(id, &full_name).is_ok(),
            "Beam" => self
                .store
                .insert_beam(id, BeamProperties::default())
                .is_ok(),
            "Trail" => self
                .store
                .insert_trail(id, TrailProperties::default())
                .is_ok(),
            "Fire" => self.store.insert_fire(id, &full_name).is_ok(),
            "Smoke" => self.store.insert_smoke(id, &full_name).is_ok(),
            "Sparkles" => self.store.insert_sparkles(id, &full_name).is_ok(),
            "Explosion" => self
                .store
                .insert_explosion(id, ExplosionProperties::default())
                .is_ok(),
            _ => false,
        };
        if !inserted {
            return None;
        }
        self.effects.insert(
            referent,
            MirroredEffect {
                id,
                class: class.to_owned(),
            },
        );
        self.order.push(referent);
        Some(id)
    }

    fn sync_instances(&mut self, only_explosions: bool) {
        if !only_explosions {
            let revision = self.effects_revision();
            if self.synced_revision == Some(revision) {
                self.refresh_anchors();
                return;
            }
            self.sync_instances_walk(false);
            self.synced_revision = Some(self.effects_revision());
            return;
        }
        self.sync_instances_walk(true);
    }

    /// A tag combining every tree change that changes the mirror's shape.
    ///
    /// A parent part moving changes only the effect's anchor, not its
    /// membership, so moving parts are handled by [`Self::refresh_anchors`]
    /// instead of forcing a whole-tree walk.
    fn effects_revision(&self) -> u64 {
        let mut revision = self
            .dom
            .structure_epoch()
            .max(self.dom.class_change_epoch("Terrain"))
            .max(self.dom.class_change_epoch("Workspace"));
        for class in EFFECT_CLASSES {
            revision = revision.max(self.dom.class_change_epoch(class));
        }
        revision
    }

    /// Updates anchors whose parent part or attachment changed.
    fn refresh_anchors(&mut self) {
        if self.anchor_watch.is_empty() {
            return;
        }
        let mut watches = std::mem::take(&mut self.anchor_watch);
        for watch in &mut watches {
            if watch
                .deps
                .iter()
                .all(|(instance, epoch)| instance.last_change_epoch() == *epoch)
            {
                continue;
            }
            let referent = watch.effect.referent();
            let Some(mirrored) = self.effects.get(&referent) else {
                continue;
            };
            let class = mirrored.class.clone();
            self.update_anchor(&watch.effect, &class);
            for (instance, epoch) in &mut watch.deps {
                *epoch = instance.last_change_epoch();
            }
        }
        self.anchor_watch = watches;
    }

    /// Rebuilds the anchor watch from the mirrored effects.
    fn rebuild_anchor_watch(&mut self) {
        let mut watches = Vec::with_capacity(self.effects.len());
        for referent in self.order.iter().copied() {
            let Some(effect) = self.dom.instance(referent) else {
                continue;
            };
            let mut deps = Vec::new();
            let mut push_dep = |instance: &Instance| {
                deps.push((instance.clone(), instance.last_change_epoch()));
            };
            if let Some(parent) = effect.parent() {
                push_dep(&parent);
                if parent.class_name() == "Attachment"
                    && let Some(part) = parent.parent()
                {
                    push_dep(&part);
                }
            }
            for property in ["Attachment0", "Attachment1"] {
                let Some(Variant::Ref(Some(referent))) = effect.get_property_for_load(property)
                else {
                    continue;
                };
                let Some(attachment) = self.dom.instance(referent) else {
                    continue;
                };
                push_dep(&attachment);
                if let Some(part) = attachment.parent() {
                    push_dep(&part);
                }
            }
            watches.push(AnchorWatch { effect, deps });
        }
        self.anchor_watch = watches;
    }

    /// Forces the next `sync_instances` to walk the tree.
    ///
    /// The engine calls this when asynchronous content may have changed the
    /// data the mirror reads (resolved effect textures).
    pub fn invalidate_sync(&mut self) {
        self.synced_revision = None;
    }

    fn sync_instances_walk(&mut self, only_explosions: bool) {
        let root = self.dom.root();
        let workspace = root.find_service("Workspace").ok().flatten();
        let workspace_ref = workspace.as_ref().map(Instance::referent);
        let mut seen = HashSet::new();
        for instance in root.descendants() {
            let class = instance.class_name();
            if !EFFECT_CLASSES.contains(&class) {
                continue;
            }
            if only_explosions && class != "Explosion" {
                continue;
            }
            seen.insert(instance.referent());
            let Some(id) = self.ensure_instance(&instance) else {
                continue;
            };
            self.sync_properties(&instance, class);
            let in_workspace =
                workspace_ref.is_some_and(|workspace| is_descendant(&instance, &workspace));
            if class == "Explosion" {
                self.store.set_explosion_parenting(id, true, in_workspace);
            } else {
                self.update_anchor(&instance, class);
            }
        }
        let stale: Vec<Ref> = self
            .order
            .iter()
            .copied()
            .filter(|referent| {
                if seen.contains(referent) {
                    return false;
                }
                if only_explosions {
                    self.effects
                        .get(referent)
                        .is_some_and(|mirrored| mirrored.class == "Explosion")
                } else {
                    true
                }
            })
            .collect();
        for referent in stale {
            if let Some(mirrored) = self.effects.remove(&referent) {
                self.store.remove(mirrored.id);
            }
            self.order.retain(|candidate| *candidate != referent);
        }
        self.rebuild_anchor_watch();
    }

    fn sync_explosions(&mut self) {
        let revision = self
            .dom
            .structure_epoch()
            .max(self.dom.class_change_epoch("Explosion"));
        if self.synced_explosion_revision == Some(revision) {
            return;
        }
        self.sync_instances_walk(true);
        self.synced_explosion_revision = Some(revision);
    }

    fn update_anchor(&mut self, instance: &Instance, class: &str) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let workspace = self.dom.root().find_service("Workspace").ok().flatten();
        let workspace_ref = workspace.as_ref().map(Instance::referent);
        let anchor = self.emitter_anchor(instance, workspace_ref.as_ref());
        match class {
            "ParticleEmitter" => {
                self.store.set_emitter_anchor(id, anchor);
            }
            "Fire" | "Smoke" | "Sparkles" => {
                self.store.set_legacy_anchor(id, anchor);
            }
            "Beam" => {
                let pair = self.attachment_pair(instance, workspace_ref.as_ref());
                self.store.set_beam_attachments(id, pair);
            }
            "Trail" => {
                let pair = self.attachment_pair(instance, workspace_ref.as_ref());
                self.store.set_trail_attachments(id, pair);
            }
            _ => {}
        }
    }

    fn emitter_anchor(
        &self,
        instance: &Instance,
        workspace_ref: Option<&Ref>,
    ) -> EmitterAnchorValue {
        let active = workspace_ref.is_some_and(|workspace| is_descendant(instance, workspace));
        let Some(parent) = instance.parent() else {
            return EmitterAnchorValue::inactive();
        };
        if !active {
            return EmitterAnchorValue::inactive();
        }
        if self.is_base_part(&parent) {
            let frame = cframe_property(&parent, "CFrame").unwrap_or(CFrame::IDENTITY);
            let size = vector3_property(&parent, "Size")
                .unwrap_or(Vector3::new(4.0, 1.0, 2.0))
                .max(Vector3::new(0.001, 0.001, 0.001));
            let velocity = self.parent_velocity(Some(&parent), frame.position());
            return EmitterAnchorValue::part(frame, size).with_parent_velocity(velocity);
        }
        if parent.class_name() == "Attachment" {
            let Some((frame, part)) = self.attachment_world(&parent) else {
                return EmitterAnchorValue::inactive();
            };
            let velocity = self.parent_velocity(part.as_ref(), frame.position());
            return EmitterAnchorValue::attachment(frame).with_parent_velocity(velocity);
        }
        EmitterAnchorValue::inactive()
    }

    fn parent_velocity(&self, part: Option<&Instance>, position: Vector3) -> Vector3 {
        let Some(part) = part else {
            return Vector3::ZERO;
        };
        let Some(physics) = self.physics.as_ref().and_then(Weak::upgrade) else {
            return Vector3::ZERO;
        };
        let Ok(mut physics) = physics.try_borrow_mut() else {
            return Vector3::ZERO;
        };
        physics
            .assembly_velocity_at(part.referent(), position)
            .unwrap_or(Vector3::ZERO)
    }

    fn attachment_world(&self, attachment: &Instance) -> Option<(CFrame, Option<Instance>)> {
        let parent = attachment.parent()?;
        let local = cframe_property(attachment, "CFrame").unwrap_or(CFrame::IDENTITY);
        if parent.class_name() == "Terrain" {
            let frame = cframe_property(&parent, "CFrame").unwrap_or(CFrame::IDENTITY);
            return Some((frame * local, None));
        }
        if !self.is_base_part(&parent) {
            return None;
        }
        let frame = cframe_property(&parent, "CFrame").unwrap_or(CFrame::IDENTITY);
        Some((frame * local, Some(parent)))
    }

    fn attachment_pair(
        &self,
        instance: &Instance,
        workspace_ref: Option<&Ref>,
    ) -> Option<AttachmentPair> {
        let a0 = self.attachment_sample(instance, "Attachment0", workspace_ref)?;
        let a1 = self.attachment_sample(instance, "Attachment1", workspace_ref)?;
        Some(AttachmentPair::new(a0, a1))
    }

    fn attachment_sample(
        &self,
        instance: &Instance,
        property: &str,
        workspace_ref: Option<&Ref>,
    ) -> Option<AttachmentSample> {
        let referent = ref_property(instance, property)?;
        let attachment = self.dom.instance(referent)?;
        if attachment.class_name() != "Attachment" {
            return None;
        }
        let (cframe, _) = self.attachment_world(&attachment)?;
        let in_workspace =
            workspace_ref.is_some_and(|workspace| is_descendant(&attachment, workspace));
        Some(AttachmentSample {
            id: referent.get(),
            cframe,
            in_workspace,
        })
    }

    fn camera(&self) -> Camera {
        let frame = self
            .dom
            .root()
            .find_service("Workspace")
            .ok()
            .flatten()
            .and_then(|workspace| {
                let referent = ref_property(&workspace, "CurrentCamera")?;
                let camera = self.dom.instance(referent)?;
                cframe_property(&camera, "CFrame")
            })
            .unwrap_or_else(|| CFrame::look_at(Vector3::new(0.0, 20.0, 20.0), Vector3::ZERO));
        Camera::new(frame.position(), frame.right_vector(), frame.up_vector())
    }

    fn global_wind(&self) -> Vector3 {
        self.dom
            .root()
            .find_service("Workspace")
            .ok()
            .flatten()
            .and_then(|workspace| vector3_property(&workspace, "GlobalWind"))
            .unwrap_or(Vector3::ZERO)
    }

    fn sync_properties(&mut self, instance: &Instance, class: &str) {
        match class {
            "ParticleEmitter" => self.sync_emitter(instance),
            "Beam" => self.sync_beam(instance),
            "Trail" => self.sync_trail(instance),
            "Fire" => self.sync_fire(instance),
            "Smoke" => self.sync_smoke(instance),
            "Sparkles" => self.sync_sparkles(instance),
            "Explosion" => self.sync_explosion(instance),
            _ => {}
        }
    }

    fn sync_emitter(&mut self, instance: &Instance) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let default = ParticleEmitterProperties::default();
        let mut properties = default.clone();
        if let Some(value) = bool_property(instance, "Enabled") {
            properties.enabled = value;
        }
        if let Some(value) = f32_property(instance, "Rate") {
            properties.rate = value;
        }
        if let Some(value) = range_property(instance, "Lifetime") {
            properties.lifetime = value;
        }
        if let Some(value) = range_property(instance, "Speed") {
            properties.speed = value;
        }
        if let Some(value) = vector2_property(instance, "SpreadAngle") {
            properties.spread_angle = value;
        }
        if let Some(value) = enum_property(instance, "EmissionDirection").and_then(normal_id) {
            properties.emission_direction = value;
        }
        if let Some(value) = range_property(instance, "Rotation") {
            properties.rotation = value;
        }
        if let Some(value) = range_property(instance, "RotSpeed") {
            properties.rot_speed = value;
        }
        if let Some(value) = vector3_property(instance, "Acceleration") {
            properties.acceleration = value;
        }
        if let Some(value) = f32_property(instance, "Drag") {
            properties.drag = value;
        }
        if let Some(value) = f32_property(instance, "VelocityInheritance") {
            properties.velocity_inheritance = value;
        }
        if let Some(value) = bool_property(instance, "LockedToPart") {
            properties.locked_to_part = value;
        }
        if let Some(value) = bool_property(instance, "WindAffectsDrag") {
            properties.wind_affects_drag = value;
        }
        if let Some(value) = f32_property(instance, "TimeScale") {
            properties.time_scale = value;
        }
        if let Some(value) = f32_property(instance, "Brightness") {
            properties.brightness = value;
        }
        if let Some(value) = f32_property(instance, "LightEmission") {
            properties.light_emission = value;
        }
        if let Some(value) = f32_property(instance, "LightInfluence") {
            properties.light_influence = value;
        }
        if let Some(value) = f32_property(instance, "ZOffset") {
            properties.z_offset = value;
        }
        if let Some(value) = f32_property(instance, "LocalTransparencyModifier") {
            properties.local_transparency_modifier = value;
        }
        if let Some(value) = color_sequence_property(instance, "Color") {
            properties.color = value;
        }
        if let Some(value) = number_sequence_property(instance, "Transparency") {
            properties.transparency = value;
        }
        if let Some(value) = number_sequence_property(instance, "Size") {
            properties.size = value;
        }
        if let Some(value) = number_sequence_property(instance, "Squash") {
            properties.squash = value;
        }
        if let Some(value) = enum_property(instance, "Orientation").and_then(orientation) {
            properties.orientation = value;
        }
        if let Some(value) = number_sequence_property(instance, "AlphaErosion") {
            properties.alpha_erosion = value;
        }
        if let Some(value) = bool_property(instance, "DetailEnabled") {
            properties.detail_enabled = value;
        }
        if let Some(value) = content_string(instance, "DetailContent") {
            properties.detail_content = value;
        }
        if let Some(value) = number_sequence_property(instance, "DetailSize") {
            properties.detail_size = value;
        }
        if let Some(value) = number_sequence_property(instance, "DetailSquash") {
            properties.detail_squash = value;
        }
        if let Some(value) = range_property(instance, "DetailRotation") {
            properties.detail_rotation = value;
        }
        if let Some(value) = range_property(instance, "DetailRotSpeed") {
            properties.detail_rot_speed = value;
        }
        if let Some(value) = number_sequence_property(instance, "DetailScrollSpeedX") {
            properties.detail_scroll_speed_x = value;
        }
        if let Some(value) = number_sequence_property(instance, "DetailScrollSpeedY") {
            properties.detail_scroll_speed_y = value;
        }
        if let Some(value) = number_sequence_property(instance, "DetailWarpStrength") {
            properties.detail_warp_strength = value;
        }
        if let Some(value) = bool_property(instance, "WarpEnabled") {
            properties.warp_enabled = value;
        }
        if let Some(value) = content_string(instance, "WarpContent") {
            properties.warp_content = value;
        }
        if let Some(value) = number_sequence_property(instance, "BaseWarpStrength") {
            properties.base_warp_strength = value;
        }
        if let Some(value) = number_sequence_property(instance, "WarpSize") {
            properties.warp_size = value;
        }
        if let Some(value) = number_sequence_property(instance, "WarpSquash") {
            properties.warp_squash = value;
        }
        if let Some(value) = range_property(instance, "WarpRotation") {
            properties.warp_rotation = value;
        }
        if let Some(value) = range_property(instance, "WarpRotSpeed") {
            properties.warp_rot_speed = value;
        }
        if let Some(value) = number_sequence_property(instance, "WarpScrollSpeedX") {
            properties.warp_scroll_speed_x = value;
        }
        if let Some(value) = number_sequence_property(instance, "WarpScrollSpeedY") {
            properties.warp_scroll_speed_y = value;
        }
        if let Some(value) = enum_property(instance, "Shape").and_then(shape) {
            properties.shape = value;
        }
        if let Some(value) = enum_property(instance, "ShapeStyle").and_then(shape_style) {
            properties.shape_style = value;
        }
        if let Some(value) = enum_property(instance, "ShapeInOut").and_then(shape_in_out) {
            properties.shape_in_out = value;
        }
        if let Some(value) = f32_property(instance, "ShapePartial") {
            properties.shape_partial = value;
        }
        if let Some(value) = enum_property(instance, "FlipbookLayout").and_then(flipbook_layout) {
            properties.flipbook_layout = value;
        }
        if let Some(value) = enum_property(instance, "FlipbookMode").and_then(flipbook_mode) {
            properties.flipbook_mode = value;
        }
        if let Some(value) = range_property(instance, "FlipbookFramerate") {
            properties.flipbook_framerate = value;
        }
        if let Some(value) = super::scene::i32_property(instance, "FlipbookSizeX") {
            properties.flipbook_size_x = value;
        }
        if let Some(value) = super::scene::i32_property(instance, "FlipbookSizeY") {
            properties.flipbook_size_y = value;
        }
        if let Some(value) = bool_property(instance, "FlipbookStartRandom") {
            properties.flipbook_start_random = value;
        }
        if let Some(value) = bool_property(instance, "FlipbookBlendFrames") {
            properties.flipbook_blend_frames = value;
        }
        if let Some(value) = content_string(instance, "Texture") {
            properties.set_texture(value);
        }
        if let Some(value) = content_string(instance, "TextureContent") {
            properties.set_texture_content(value);
        }
        let texture = properties.resolved_texture_content().to_owned();
        let detail = properties.detail_content.clone();
        let warp = properties.warp_content.clone();
        let detail_enabled = properties.detail_enabled;
        let warp_enabled = properties.warp_enabled;
        if let Some(emitter) = self.store.emitter_mut(id) {
            *emitter.properties_mut() = properties;
        }
        self.ensure_texture(&texture);
        if detail_enabled {
            self.ensure_texture(&detail);
        }
        if warp_enabled {
            self.ensure_texture(&warp);
        }
    }

    fn sync_beam(&mut self, instance: &Instance) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let mut properties = BeamProperties::default();
        if let Some(value) = bool_property(instance, "Enabled") {
            properties.enabled = value;
        }
        if let Some(value) = f32_property(instance, "Brightness") {
            properties.brightness = value;
        }
        if let Some(value) = color_sequence_property(instance, "Color") {
            properties.color = value;
        }
        if let Some(value) = f32_property(instance, "CurveSize0") {
            properties.curve_size0 = value;
        }
        if let Some(value) = f32_property(instance, "CurveSize1") {
            properties.curve_size1 = value;
        }
        if let Some(value) = bool_property(instance, "FaceCamera") {
            properties.face_camera = value;
        }
        if let Some(value) = f32_property(instance, "LightEmission") {
            properties.light_emission = value;
        }
        if let Some(value) = f32_property(instance, "LightInfluence") {
            properties.light_influence = value;
        }
        if let Some(value) = f32_property(instance, "LocalTransparencyModifier") {
            properties.local_transparency_modifier = value;
        }
        if let Some(value) = super::scene::i32_property(instance, "Segments") {
            properties.segments = value;
        }
        if let Some(value) = f32_property(instance, "TextureLength") {
            properties.texture_length = value;
        }
        if let Some(value) = enum_property(instance, "TextureMode").map(texture_mode) {
            properties.texture_mode = value;
        }
        if let Some(value) = f32_property(instance, "TextureSpeed") {
            properties.texture_speed = value;
        }
        if let Some(value) = number_sequence_property(instance, "Transparency") {
            properties.transparency = value;
        }
        if let Some(value) = f32_property(instance, "Width0") {
            properties.width0 = value;
        }
        if let Some(value) = f32_property(instance, "Width1") {
            properties.width1 = value;
        }
        if let Some(value) = f32_property(instance, "ZOffset") {
            properties.z_offset = value;
        }
        if let Some(value) = content_string(instance, "Texture") {
            properties.set_texture(value);
        }
        if let Some(value) = content_string(instance, "TextureContent") {
            properties.set_texture_content(value);
        }
        let texture = if properties.texture_content().is_empty() {
            properties.texture().to_owned()
        } else {
            properties.texture_content().to_owned()
        };
        if let Some(beam) = self.store.beam_mut(id) {
            *beam.properties_mut() = properties;
        }
        self.ensure_texture(&texture);
    }

    fn sync_trail(&mut self, instance: &Instance) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let mut properties = TrailProperties::default();
        if let Some(value) = bool_property(instance, "Enabled") {
            properties.enabled = value;
        }
        if let Some(value) = f32_property(instance, "Brightness") {
            properties.brightness = value;
        }
        if let Some(value) = color_sequence_property(instance, "Color") {
            properties.color = value;
        }
        if let Some(value) = bool_property(instance, "FaceCamera") {
            properties.face_camera = value;
        }
        if let Some(value) = f32_property(instance, "Lifetime") {
            properties.lifetime = value;
        }
        if let Some(value) = f32_property(instance, "LightEmission") {
            properties.light_emission = value;
        }
        if let Some(value) = f32_property(instance, "LightInfluence") {
            properties.light_influence = value;
        }
        if let Some(value) = f32_property(instance, "LocalTransparencyModifier") {
            properties.local_transparency_modifier = value;
        }
        if let Some(value) = f32_property(instance, "MaxLength") {
            properties.max_length = value;
        }
        if let Some(value) = f32_property(instance, "MinLength") {
            properties.min_length = value;
        }
        if let Some(value) = f32_property(instance, "TextureLength") {
            properties.texture_length = value;
        }
        if let Some(value) = enum_property(instance, "TextureMode").map(texture_mode) {
            properties.texture_mode = value;
        }
        if let Some(value) = number_sequence_property(instance, "Transparency") {
            properties.transparency = value;
        }
        if let Some(value) = number_sequence_property(instance, "WidthScale") {
            properties.width_scale = value;
        }
        if let Some(value) = content_string(instance, "Texture") {
            properties.set_texture(value);
        }
        if let Some(value) = content_string(instance, "TextureContent") {
            properties.set_texture_content(value);
        }
        let texture = if properties.texture_content().is_empty() {
            properties.texture().to_owned()
        } else {
            properties.texture_content().to_owned()
        };
        if let Some(trail) = self.store.trail_mut(id) {
            *trail.properties_mut() = properties;
        }
        self.ensure_texture(&texture);
    }

    fn sync_fire(&mut self, instance: &Instance) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let Some(fire) = self.store.fire_mut(id) else {
            return;
        };
        let properties = fire.properties_mut();
        apply_bool(instance, "Enabled", &mut properties.enabled);
        apply_f32(instance, "Heat", &mut properties.heat);
        apply_f32(instance, "Size", &mut properties.size);
        apply_f32(instance, "size", &mut properties.size);
        apply_f32(instance, "TimeScale", &mut properties.time_scale);
        apply_f32(
            instance,
            "LocalTransparencyModifier",
            &mut properties.local_transparency_modifier,
        );
        if let Some(value) = color3_property(instance, "Color") {
            properties.color = value;
        }
        if let Some(value) = color3_property(instance, "SecondaryColor") {
            properties.secondary_color = value;
        }
    }

    fn sync_smoke(&mut self, instance: &Instance) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let Some(smoke) = self.store.smoke_mut(id) else {
            return;
        };
        let properties = smoke.properties_mut();
        apply_bool(instance, "Enabled", &mut properties.enabled);
        apply_f32(instance, "Opacity", &mut properties.opacity);
        apply_f32(instance, "RiseVelocity", &mut properties.rise_velocity);
        apply_f32(instance, "Size", &mut properties.size);
        apply_f32(instance, "TimeScale", &mut properties.time_scale);
        apply_f32(
            instance,
            "LocalTransparencyModifier",
            &mut properties.local_transparency_modifier,
        );
        if let Some(value) = color3_property(instance, "Color") {
            properties.color = value;
        }
    }

    fn sync_sparkles(&mut self, instance: &Instance) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let Some(sparkles) = self.store.sparkles_mut(id) else {
            return;
        };
        let properties = sparkles.properties_mut();
        apply_bool(instance, "Enabled", &mut properties.enabled);
        apply_f32(instance, "TimeScale", &mut properties.time_scale);
        apply_f32(
            instance,
            "LocalTransparencyModifier",
            &mut properties.local_transparency_modifier,
        );
        if let Some(value) = color3_property(instance, "SparkleColor") {
            properties.sparkle_color = value;
        }
        if let Some(value) = color3_property(instance, "Color") {
            properties.set_color(value);
        }
    }

    fn sync_explosion(&mut self, instance: &Instance) {
        let Some(mirrored) = self.effects.get(&instance.referent()) else {
            return;
        };
        let id = mirrored.id;
        let Some(explosion) = self.store.explosion_mut(id) else {
            return;
        };
        let properties = explosion.properties_mut();
        apply_f32(instance, "BlastPressure", &mut properties.blast_pressure);
        apply_f32(instance, "BlastRadius", &mut properties.blast_radius);
        apply_f32(
            instance,
            "DestroyJointRadiusPercent",
            &mut properties.destroy_joint_radius_percent,
        );
        apply_f32(
            instance,
            "LocalTransparencyModifier",
            &mut properties.local_transparency_modifier,
        );
        apply_f32(instance, "TimeScale", &mut properties.time_scale);
        apply_bool(instance, "Visible", &mut properties.visible);
        if let Some(value) = vector3_property(instance, "Position") {
            properties.position = value;
        }
        if let Some(value) = enum_property(instance, "ExplosionType") {
            properties.explosion_type = if value == 1 {
                ExplosionType::Craters
            } else {
                ExplosionType::NoCraters
            };
        }
    }

    fn ensure_texture(&mut self, content: &str) {
        if content.is_empty() || self.textures.lookup(content).is_some() {
            return;
        }
        let Some(host) = self.content.clone() else {
            return;
        };
        let decoded = {
            let Ok(mut host) = host.try_borrow_mut() else {
                return;
            };
            host.ensure_image_rgba(content)
        };
        let Some((width, height, rgba)) = decoded else {
            return;
        };
        let Ok(texture) = rbx_effects::Texture::from_rgba8(width, height, rgba) else {
            return;
        };
        let id = self.textures.insert(content.to_owned(), texture);
        self.cache_texture(id);
    }

    fn is_base_part(&self, instance: &Instance) -> bool {
        let class = instance.class_name();
        class == "BasePart" || self.metadata.inherits(class, "BasePart")
    }

    fn cache_texture(&mut self, id: TextureId) {
        if self.texture_data.contains_key(&id.get()) {
            return;
        }
        let Some(texture) = self.textures.get(id) else {
            return;
        };
        if let Some(data) =
            TextureData::new(texture.width(), texture.height(), texture.rgba().to_vec())
        {
            self.texture_data.insert(id.get(), Arc::new(data));
        }
    }
}

/// The client physics step: character replication plus the row-5 blast.
///
/// A client does not run its own world simulation, but it still detonates
/// explosions for the assemblies it owns and for the visual burst. Running
/// the blast after the character hook keeps the row order: world updates,
/// blast, then `Touched`.
pub(crate) struct ClientPhysicsStep {
    characters: super::humanoid::ClientCharacterHook,
    physics: Rc<RefCell<PhysicsWorldProvider>>,
}

impl ClientPhysicsStep {
    /// Builds the client step over the character hook and physics mirror.
    pub(crate) fn new(
        characters: super::humanoid::ClientCharacterHook,
        physics: Rc<RefCell<PhysicsWorldProvider>>,
    ) -> Self {
        Self {
            characters,
            physics,
        }
    }
}

impl PhysicsStep for ClientPhysicsStep {
    fn step(&mut self, sim_delta: f64, output: &mut PhysicsStepOutput) {
        PhysicsStep::step(&mut self.characters, sim_delta, output);
        if let Ok(mut physics) = self.physics.try_borrow_mut() {
            physics.client_blast(output);
        }
    }
}

impl EffectService for EffectsHost {
    fn emit_particles(&mut self, emitter: Ref, count: i32) -> Result<(), EffectApiError> {
        let instance = self
            .dom
            .instance(emitter)
            .ok_or_else(|| EffectApiError::new("the emitter is not in the DataModel"))?;
        if instance.class_name() != "ParticleEmitter" {
            return Err(EffectApiError::new("the instance is not a ParticleEmitter"));
        }
        self.emit(&instance, count);
        Ok(())
    }

    fn clear_particles(&mut self, emitter: Ref) -> Result<(), EffectApiError> {
        let instance = self
            .dom
            .instance(emitter)
            .ok_or_else(|| EffectApiError::new("the emitter is not in the DataModel"))?;
        self.clear(&instance);
        Ok(())
    }

    fn set_beam_texture_offset(&mut self, beam: Ref, offset: f32) -> Result<(), EffectApiError> {
        let instance = self
            .dom
            .instance(beam)
            .ok_or_else(|| EffectApiError::new("the beam is not in the DataModel"))?;
        self.set_texture_offset(&instance, offset);
        Ok(())
    }

    fn clear_trail(&mut self, trail: Ref) -> Result<(), EffectApiError> {
        let instance = self
            .dom
            .instance(trail)
            .ok_or_else(|| EffectApiError::new("the trail is not in the DataModel"))?;
        self.clear(&instance);
        Ok(())
    }
}

fn apply_bool(instance: &Instance, property: &str, field: &mut bool) {
    if let Some(value) = bool_property(instance, property) {
        *field = value;
    }
}

fn apply_f32(instance: &Instance, property: &str, field: &mut f32) {
    if let Some(value) = f32_property(instance, property) {
        *field = value;
    }
}

fn range_property(instance: &Instance, name: &str) -> Option<NumberRange> {
    match instance.get_property(name)? {
        Variant::NumberRange(value) => Some(value),
        _ => None,
    }
}

fn content_string(instance: &Instance, name: &str) -> Option<String> {
    match instance.get_property(name)? {
        Variant::Content(Content::Uri(uri)) => Some(uri),
        Variant::Content(Content::None) => Some(String::new()),
        Variant::Content(Content::Object(_)) => None,
        Variant::ContentId(id) => Some(id.0),
        Variant::String(text) => Some(text),
        _ => None,
    }
}

fn is_descendant(instance: &Instance, ancestor: &Ref) -> bool {
    let mut current = Some(instance.clone());
    while let Some(node) = current {
        if node.referent() == *ancestor {
            return true;
        }
        current = node.parent();
    }
    false
}

fn normal_id(value: u32) -> Option<rbx_math::NormalId> {
    Some(match value {
        0 => rbx_math::NormalId::Right,
        1 => rbx_math::NormalId::Top,
        2 => rbx_math::NormalId::Back,
        3 => rbx_math::NormalId::Left,
        4 => rbx_math::NormalId::Bottom,
        5 => rbx_math::NormalId::Front,
        _ => return None,
    })
}

fn shape(value: u32) -> Option<rbx_effects::ParticleEmitterShape> {
    use rbx_effects::ParticleEmitterShape;
    Some(match value {
        0 => ParticleEmitterShape::Box,
        1 => ParticleEmitterShape::Sphere,
        2 => ParticleEmitterShape::Cylinder,
        3 => ParticleEmitterShape::Disc,
        _ => return None,
    })
}

fn shape_style(value: u32) -> Option<rbx_effects::ParticleEmitterShapeStyle> {
    use rbx_effects::ParticleEmitterShapeStyle;
    Some(match value {
        0 => ParticleEmitterShapeStyle::Volume,
        1 => ParticleEmitterShapeStyle::Surface,
        _ => return None,
    })
}

fn shape_in_out(value: u32) -> Option<rbx_effects::ParticleEmitterShapeInOut> {
    use rbx_effects::ParticleEmitterShapeInOut;
    Some(match value {
        0 => ParticleEmitterShapeInOut::Outward,
        1 => ParticleEmitterShapeInOut::Inward,
        2 => ParticleEmitterShapeInOut::InAndOut,
        _ => return None,
    })
}

fn orientation(value: u32) -> Option<ParticleOrientation> {
    Some(match value {
        0 => ParticleOrientation::FacingCamera,
        1 => ParticleOrientation::FacingCameraWorldUp,
        2 => ParticleOrientation::VelocityParallel,
        3 => ParticleOrientation::VelocityPerpendicular,
        _ => return None,
    })
}

fn flipbook_layout(value: u32) -> Option<ParticleFlipbookLayout> {
    Some(match value {
        0 => ParticleFlipbookLayout::None,
        1 => ParticleFlipbookLayout::Grid2x2,
        2 => ParticleFlipbookLayout::Grid4x4,
        3 => ParticleFlipbookLayout::Grid8x8,
        4 => ParticleFlipbookLayout::Custom,
        _ => return None,
    })
}

fn flipbook_mode(value: u32) -> Option<ParticleFlipbookMode> {
    Some(match value {
        0 => ParticleFlipbookMode::Loop,
        1 => ParticleFlipbookMode::OneShot,
        2 => ParticleFlipbookMode::PingPong,
        3 => ParticleFlipbookMode::Random,
        _ => return None,
    })
}

fn texture_mode(value: u32) -> TextureMode {
    match value {
        1 => TextureMode::Wrap,
        2 => TextureMode::Static,
        _ => TextureMode::Stretch,
    }
}

/// The render draw items for one effects frame.
pub(crate) fn build_draws(
    dom: &Dom,
    data: &EffectRenderData<'_>,
    camera: Option<&rbx_render::Camera>,
) -> Vec<EffectDraw> {
    let basis = ViewBasis::from_camera(camera);
    let mut draws = Vec::new();
    for frame in &data.frame.frames {
        match frame {
            EffectFrame::Emitter(frame) => {
                let mut draw = draw_for(dom, frame.id);
                draw.texture = data.texture(frame.visual.texture);
                draw.detail_texture = data.texture(frame.visual.detail);
                draw.warp_texture = data.texture(frame.visual.warp);
                append_particles(&mut draw, &frame.visual.particles, &basis);
                if !draw.is_empty() {
                    draws.push(draw);
                }
            }
            EffectFrame::Legacy(frame) => {
                let mut draw = draw_for(dom, frame.id);
                draw.texture = data.texture(Some(frame.visual.texture));
                append_particles(&mut draw, &frame.visual.particles, &basis);
                if !draw.is_empty() {
                    draws.push(draw);
                }
            }
            EffectFrame::Beam(frame) => {
                let visual = &frame.visual;
                let mut draw = draw_for(dom, frame.id);
                draw.texture = data.texture(visual.texture);
                append_beam(&mut draw, visual);
                if !draw.is_empty() {
                    draws.push(draw);
                }
            }
            EffectFrame::Trail(frame) => {
                let visual = &frame.visual;
                let mut draw = draw_for(dom, frame.id);
                draw.texture = data.texture(visual.texture);
                append_trail(&mut draw, visual);
                if !draw.is_empty() {
                    draws.push(draw);
                }
            }
            EffectFrame::Burst(frame) => {
                for sprite in &frame.sprites {
                    let mut draw = draw_for(dom, frame.id);
                    draw.texture = data.texture(Some(sprite.texture));
                    append_sprite(&mut draw, sprite, &basis);
                    if !draw.is_empty() {
                        draws.push(draw);
                    }
                }
            }
        }
    }
    draws
}

fn draw_for(dom: &Dom, id: EffectId) -> EffectDraw {
    let path = Ref::new(id.get())
        .and_then(|referent| dom.instance(referent))
        .map(|instance| instance.get_full_name())
        .unwrap_or_default();
    EffectDraw::new(RenderId(id.get()), path, id.get())
}

/// Camera right/up/position used by billboards.
#[derive(Debug, Clone, Copy)]
struct ViewBasis {
    position: Vector3,
    right: Vector3,
    up: Vector3,
}

impl ViewBasis {
    fn from_camera(camera: Option<&rbx_render::Camera>) -> Self {
        let Some(camera) = camera else {
            return Self {
                position: Vector3::new(0.0, 20.0, 20.0),
                right: Vector3::X_AXIS,
                up: Vector3::Y_AXIS,
            };
        };
        let cframe = camera.render_cframe();
        Self {
            position: cframe.position(),
            right: unit_or(cframe.right_vector(), Vector3::X_AXIS),
            up: unit_or(cframe.up_vector(), Vector3::Y_AXIS),
        }
    }
}

fn append_particles(draw: &mut EffectDraw, particles: &[ParticleInstance], view: &ViewBasis) {
    let detail = draw.detail_texture.is_some();
    let warp = draw.warp_texture.is_some();
    for particle in particles {
        if particle.size.x <= 0.0 || particle.size.y <= 0.0 || particle.transparency >= 1.0 {
            continue;
        }
        let (mut right, mut up) = particle_basis(particle, view);
        let theta = particle.rotation.to_radians();
        let (sin, cos) = theta.sin_cos();
        let rotated_right = right * cos + up * -sin;
        let rotated_up = right * sin + up * cos;
        right = rotated_right;
        up = rotated_up;
        let half_width = particle.size.x * 0.5;
        let half_height = particle.size.y * 0.5;
        let position = particle.position;
        let corners = [
            position - right * half_width - up * half_height,
            position + right * half_width - up * half_height,
            position + right * half_width + up * half_height,
            position - right * half_width + up * half_height,
        ];
        let normal = right.cross(up);
        let uv = particle.frame.uv;
        let next = particle.frame.next_uv;
        let uvs = [
            Vector2::new(uv.u0, uv.v1),
            Vector2::new(uv.u1, uv.v1),
            Vector2::new(uv.u1, uv.v0),
            Vector2::new(uv.u0, uv.v0),
        ];
        let next_uvs = [
            Vector2::new(next.u0, next.v1),
            Vector2::new(next.u1, next.v1),
            Vector2::new(next.u1, next.v0),
            Vector2::new(next.u0, next.v0),
        ];
        let color = [
            particle.color.r,
            particle.color.g,
            particle.color.b,
            1.0 - particle.transparency.clamp(0.0, 1.0),
        ];
        let params = [
            particle.light_emission,
            particle.light_influence,
            particle.brightness,
            particle.z_offset,
        ];
        let layers = EffectLayers {
            alpha_erosion: particle.layers.alpha_erosion,
            detail_size: particle.layers.detail_size,
            detail_squash: particle.layers.detail_squash,
            detail_rotation: particle.layers.detail_rotation,
            detail_scroll: particle.layers.detail_scroll,
            detail_warp_strength: particle.layers.detail_warp_strength,
            warp_size: particle.layers.warp_size,
            warp_squash: particle.layers.warp_squash,
            warp_rotation: particle.layers.warp_rotation,
            warp_scroll: particle.layers.warp_scroll,
            base_warp_strength: particle.layers.base_warp_strength,
            detail,
            warp,
            frame_rect: [uv.u0, uv.v0, uv.u1, uv.v1],
        };
        draw.push_quad_layered(
            corners,
            normal,
            uvs,
            next_uvs,
            particle.frame.blend,
            color,
            params,
            layers,
        );
    }
}

fn particle_basis(particle: &ParticleInstance, view: &ViewBasis) -> (Vector3, Vector3) {
    let to_camera = unit_or(view.position - particle.position, -Vector3::Z_AXIS);
    let velocity = unit_or(particle.velocity, Vector3::ZERO);
    match particle.orientation {
        ParticleOrientation::FacingCamera => (view.right, view.up),
        ParticleOrientation::FacingCameraWorldUp => {
            let right = unit_or(WORLD_UP.cross(to_camera), Vector3::X_AXIS);
            let up = unit_or(to_camera.cross(right), Vector3::Y_AXIS);
            (right, up)
        }
        ParticleOrientation::VelocityParallel => {
            if particle.velocity.magnitude() <= f32::EPSILON {
                return (view.right, view.up);
            }
            let up = velocity;
            let right = unit_or(up.cross(to_camera), view.right);
            (right, up)
        }
        ParticleOrientation::VelocityPerpendicular => {
            if particle.velocity.magnitude() <= f32::EPSILON {
                return (view.right, view.up);
            }
            let normal = velocity;
            let right = unit_or(WORLD_UP.cross(normal), Vector3::X_AXIS);
            let up = normal.cross(right);
            (right, up)
        }
    }
}

fn append_sprite(draw: &mut EffectDraw, sprite: &rbx_effects::BurstSprite, view: &ViewBasis) {
    let half = sprite.size * 0.5;
    let normal = view.right.cross(view.up);
    let position = sprite.position;
    let corners = [
        position - view.right * half - view.up * half,
        position + view.right * half - view.up * half,
        position + view.right * half + view.up * half,
        position - view.right * half + view.up * half,
    ];
    let uvs = [
        Vector2::new(0.0, 1.0),
        Vector2::new(1.0, 1.0),
        Vector2::new(1.0, 0.0),
        Vector2::new(0.0, 0.0),
    ];
    let color = [
        sprite.color.r,
        sprite.color.g,
        sprite.color.b,
        1.0 - sprite.transparency.clamp(0.0, 1.0),
    ];
    let params = [sprite.light_emission, sprite.light_influence, 1.0, 0.0];
    draw.push_quad(corners, normal, uvs, uvs, 0.0, color, params);
}

fn append_beam(draw: &mut EffectDraw, visual: &rbx_effects::BeamVisual) {
    let params = [
        visual.light_emission,
        visual.light_influence,
        visual.brightness,
        visual.z_offset,
    ];
    append_cross_sections(draw, &visual.cross_sections, params);
}

fn append_trail(draw: &mut EffectDraw, visual: &rbx_effects::TrailVisual) {
    let params = [
        visual.light_emission,
        visual.light_influence,
        visual.brightness,
        0.0,
    ];
    for segment in &visual.segments {
        let Some(start) = visual.cross_sections.get(segment.start) else {
            continue;
        };
        let Some(end) = visual.cross_sections.get(segment.end) else {
            continue;
        };
        let direction = unit_or(end.position - start.position, Vector3::Z_AXIS);
        let side = unit_or(end.left - end.right, Vector3::X_AXIS);
        let normal = unit_or(direction.cross(side), Vector3::Z_AXIS);
        let color0 = [
            start.color.r,
            start.color.g,
            start.color.b,
            1.0 - start.transparency.clamp(0.0, 1.0),
        ];
        let color1 = [
            end.color.r,
            end.color.g,
            end.color.b,
            1.0 - end.transparency.clamp(0.0, 1.0),
        ];
        draw.push_strip_segment(
            start.left,
            start.right,
            start.uv_along,
            color0,
            end.left,
            end.right,
            end.uv_along,
            color1,
            normal,
            params,
        );
    }
}

fn append_cross_sections(
    draw: &mut EffectDraw,
    sections: &[rbx_effects::BeamCrossSection],
    params: [f32; 4],
) {
    for pair in sections.windows(2) {
        let start = pair[0];
        let end = pair[1];
        let normal = unit_or(start.tangent.cross(start.side), Vector3::Z_AXIS);
        let color0 = [
            start.color.r,
            start.color.g,
            start.color.b,
            1.0 - start.transparency.clamp(0.0, 1.0),
        ];
        let color1 = [
            end.color.r,
            end.color.g,
            end.color.b,
            1.0 - end.transparency.clamp(0.0, 1.0),
        ];
        draw.push_strip_segment(
            start.left,
            start.right,
            start.uv_along,
            color0,
            end.left,
            end.right,
            end.uv_along,
            color1,
            normal,
            params,
        );
    }
}

fn unit_or(vector: Vector3, fallback: Vector3) -> Vector3 {
    if vector.magnitude() > 1e-8 && vector.magnitude().is_finite() {
        vector / vector.magnitude()
    } else {
        fallback
    }
}

/// Local alias so the anchor type does not collide with the script-facing
/// host.
type EmitterAnchorValue = rbx_effects::EmitterAnchor;
