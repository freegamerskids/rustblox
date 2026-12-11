//! `ParticleEmitter` simulation: emission credit, shape sampling, motion,
//! envelopes and flipbook frames.

use std::f32::consts::{PI, TAU};

use rbx_math::{
    CFrame, Color3, ColorSequence, NormalId, NumberRange, NumberSequence, Vector2, Vector3,
};

use crate::enums::{
    ParticleEmitterShape, ParticleEmitterShapeInOut, ParticleEmitterShapeStyle,
    ParticleFlipbookLayout, ParticleFlipbookMode, ParticleOrientation, axis_direction,
    perpendicular_axes,
};
use crate::particle::{
    FlipbookSample, ParticleInstance, ParticleLayers, combine_transparency, squash_scales,
};
use crate::rng::SplitMix64;
use crate::sequence::{self, EnvelopeLayout, SequenceSlot};
use crate::texture::{BuiltinTexture, Texture, TextureId, TextureSet, UvRect};
use crate::vec3d::DVec3;

const WORLD_UP: Vector3 = Vector3::new(0.0, 1.0, 0.0);

fn range(min: f32, max: f32) -> NumberRange {
    NumberRange::try_new(min, max).unwrap_or_else(|_| NumberRange::new(min))
}

fn white() -> Color3 {
    Color3::new(1.0, 1.0, 1.0)
}

fn white_sequence() -> ColorSequence {
    ColorSequence::constant(white()).expect("white is an in-gamut Color3")
}

fn sanitize(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn clamp_finite(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    }
}

/// The public properties of a `ParticleEmitter`.
///
/// Every property is observed by the next visual effects phase. `Texture` and
/// `TextureContent` are private so that the legacy alias and the authoritative
/// content view stay consistent; use [`Self::set_texture`] and
/// [`Self::set_texture_content`].
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleEmitterProperties {
    /// Enables natural `Rate` emission.
    pub enabled: bool,
    /// Natural emission rate in particles per second.
    pub rate: f32,
    /// Per-particle lifetime range.
    pub lifetime: NumberRange,
    /// Per-particle speed range.
    pub speed: NumberRange,
    /// Maximum angular deviation per local axis, in degrees.
    pub spread_angle: Vector2,
    /// The face used for the base direction and the shape's north axis.
    pub emission_direction: NormalId,
    /// Initial rotation range in degrees.
    pub rotation: NumberRange,
    /// Angular speed range in degrees per second.
    pub rot_speed: NumberRange,
    /// Constant world-space acceleration.
    pub acceleration: Vector3,
    /// Exponential damping; the source velocity halves every `1/Drag`
    /// seconds when acceleration is zero.
    pub drag: f32,
    /// Fraction of the parent velocity added at emission.
    pub velocity_inheritance: f32,
    /// Store positions in the parent's local space.
    pub locked_to_part: bool,
    /// Use `Workspace.GlobalWind` as the drag target while `Drag > 0`.
    pub wind_affects_drag: bool,
    /// Effect-time multiplier clamped to `0..=1`.
    pub time_scale: f32,
    /// Light-emission brightness scale.
    pub brightness: f32,
    /// Normal (`0`) to additive (`1`) blend.
    pub light_emission: f32,
    /// Scene-light influence.
    pub light_influence: f32,
    /// Camera-space depth bias in studs.
    pub z_offset: f32,
    /// Hidden local transparency modifier.
    pub local_transparency_modifier: f32,
    /// RGB multiplier across life.
    pub color: ColorSequence,
    /// Alpha across life.
    pub transparency: NumberSequence,
    /// Square world size across life.
    pub size: NumberSequence,
    /// Horizontal/vertical aspect across life.
    pub squash: NumberSequence,
    /// Billboard orientation mode.
    pub orientation: ParticleOrientation,
    /// Dissolve amount across life.
    pub alpha_erosion: NumberSequence,
    /// Enables the detail layer.
    pub detail_enabled: bool,
    /// Detail texture content.
    pub detail_content: String,
    /// Detail UV scale across life.
    pub detail_size: NumberSequence,
    /// Detail aspect across life.
    pub detail_squash: NumberSequence,
    /// Detail initial rotation range.
    pub detail_rotation: NumberRange,
    /// Detail angular speed range.
    pub detail_rot_speed: NumberRange,
    /// Detail horizontal scroll speed across life.
    pub detail_scroll_speed_x: NumberSequence,
    /// Detail vertical scroll speed across life.
    pub detail_scroll_speed_y: NumberSequence,
    /// Detail warp strength across life.
    pub detail_warp_strength: NumberSequence,
    /// Enables the warp layer.
    pub warp_enabled: bool,
    /// Warp texture content.
    pub warp_content: String,
    /// Base warp strength across life.
    pub base_warp_strength: NumberSequence,
    /// Warp-field UV scale across life.
    pub warp_size: NumberSequence,
    /// Warp-field aspect across life.
    pub warp_squash: NumberSequence,
    /// Warp-field initial rotation range.
    pub warp_rotation: NumberRange,
    /// Warp-field angular speed range.
    pub warp_rot_speed: NumberRange,
    /// Warp-field horizontal scroll across life.
    pub warp_scroll_speed_x: NumberSequence,
    /// Warp-field vertical scroll across life.
    pub warp_scroll_speed_y: NumberSequence,
    /// Sampling shape.
    pub shape: ParticleEmitterShape,
    /// Sampling style.
    pub shape_style: ParticleEmitterShapeStyle,
    /// Normal direction selection.
    pub shape_in_out: ParticleEmitterShapeInOut,
    /// Shape-specific factor clamped to `0..=1`.
    pub shape_partial: f32,
    /// Flipbook grid.
    pub flipbook_layout: ParticleFlipbookLayout,
    /// Flipbook playback mode.
    pub flipbook_mode: ParticleFlipbookMode,
    /// Frames per second range.
    pub flipbook_framerate: NumberRange,
    /// Custom flipbook columns.
    pub flipbook_size_x: i32,
    /// Custom flipbook rows.
    pub flipbook_size_y: i32,
    /// Start each particle at a random phase/frame.
    pub flipbook_start_random: bool,
    /// Crossfade adjacent frames.
    pub flipbook_blend_frames: bool,
    /// Diagnostic string; never displayed.
    pub flipbook_incompatible: String,
    texture: String,
    texture_content: String,
}

impl ParticleEmitterProperties {
    /// The legacy texture view.
    pub fn texture(&self) -> &str {
        &self.texture
    }

    /// The authoritative content view when non-empty.
    pub fn texture_content(&self) -> &str {
        &self.texture_content
    }

    /// Assigns the legacy texture view and mirrors it into the content view.
    pub fn set_texture(&mut self, value: impl Into<String>) {
        let value = value.into();
        self.texture.clone_from(&value);
        self.texture_content = value;
    }

    /// Assigns the content view; a non-empty value also updates the legacy
    /// view.
    pub fn set_texture_content(&mut self, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.texture.clone_from(&value);
        }
        self.texture_content = value;
    }

    /// The deprecated `VelocitySpread` compatibility alias.
    ///
    /// Reading returns the larger `SpreadAngle` component.
    pub fn velocity_spread(&self) -> f32 {
        self.spread_angle.x.max(self.spread_angle.y)
    }

    /// Writes both `SpreadAngle` components to the clamped value.
    pub fn set_velocity_spread(&mut self, value: f32) {
        let value = clamp_finite(value, 0.0, 360.0);
        self.spread_angle = Vector2::new(value, value);
    }

    /// The content string used to resolve the base image.
    pub fn resolved_texture_content(&self) -> &str {
        if self.texture_content.is_empty() {
            &self.texture
        } else {
            &self.texture_content
        }
    }

    fn sequences(&self) -> [&NumberSequence; 14] {
        [
            &self.size,
            &self.transparency,
            &self.squash,
            &self.alpha_erosion,
            &self.detail_size,
            &self.detail_squash,
            &self.detail_scroll_speed_x,
            &self.detail_scroll_speed_y,
            &self.warp_size,
            &self.warp_squash,
            &self.warp_scroll_speed_x,
            &self.warp_scroll_speed_y,
            &self.base_warp_strength,
            &self.detail_warp_strength,
        ]
    }
}

impl Default for ParticleEmitterProperties {
    fn default() -> Self {
        Self {
            enabled: true,
            rate: 20.0,
            lifetime: range(5.0, 10.0),
            speed: range(5.0, 5.0),
            spread_angle: Vector2::new(0.0, 0.0),
            emission_direction: NormalId::Top,
            rotation: range(0.0, 0.0),
            rot_speed: range(0.0, 0.0),
            acceleration: Vector3::new(0.0, 0.0, 0.0),
            drag: 0.0,
            velocity_inheritance: 0.0,
            locked_to_part: false,
            wind_affects_drag: false,
            time_scale: 1.0,
            brightness: 1.0,
            light_emission: 0.0,
            light_influence: 0.0,
            z_offset: 0.0,
            local_transparency_modifier: 0.0,
            color: white_sequence(),
            transparency: NumberSequence::constant(0.0),
            size: NumberSequence::constant(1.0),
            squash: NumberSequence::constant(0.0),
            orientation: ParticleOrientation::FacingCamera,
            alpha_erosion: NumberSequence::constant(0.0),
            detail_enabled: false,
            detail_content: String::new(),
            detail_size: NumberSequence::constant(1.0),
            detail_squash: NumberSequence::constant(0.0),
            detail_rotation: range(0.0, 0.0),
            detail_rot_speed: range(0.0, 0.0),
            detail_scroll_speed_x: NumberSequence::constant(0.0),
            detail_scroll_speed_y: NumberSequence::constant(0.0),
            detail_warp_strength: NumberSequence::constant(1.0),
            warp_enabled: false,
            warp_content: String::new(),
            base_warp_strength: NumberSequence::constant(1.0),
            warp_size: NumberSequence::constant(1.0),
            warp_squash: NumberSequence::constant(0.0),
            warp_rotation: range(0.0, 0.0),
            warp_rot_speed: range(0.0, 0.0),
            warp_scroll_speed_x: NumberSequence::constant(0.0),
            warp_scroll_speed_y: NumberSequence::constant(0.0),
            shape: ParticleEmitterShape::Box,
            shape_style: ParticleEmitterShapeStyle::Volume,
            shape_in_out: ParticleEmitterShapeInOut::Outward,
            shape_partial: 1.0,
            flipbook_layout: ParticleFlipbookLayout::None,
            flipbook_mode: ParticleFlipbookMode::Loop,
            flipbook_framerate: range(1.0, 1.0),
            flipbook_size_x: 1,
            flipbook_size_y: 1,
            flipbook_start_random: false,
            flipbook_blend_frames: true,
            flipbook_incompatible: String::from(
                "Particle texture must be 1024 by 1024 to use flipbooks.",
            ),
            texture: String::from(crate::texture::DEFAULT_PARTICLE_TEXTURE),
            texture_content: String::new(),
        }
    }
}

/// Where an emitter's parent currently is, supplied by the host every frame.
///
/// `active` is false when the emitter is not a Workspace descendant or its
/// parent is neither a `BasePart` nor a valid `Attachment`. `part_size` is
/// `Some` for a `BasePart` parent and `None` for an `Attachment` parent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmitterAnchor {
    /// Whether the emitter may emit and keep particles.
    pub active: bool,
    /// The parent's world CFrame.
    pub frame: CFrame,
    /// The parent's bounding-box size, or `None` for a point attachment.
    pub part_size: Option<Vector3>,
    /// The parent assembly's linear velocity at the emitter position.
    pub parent_velocity: Vector3,
}

impl EmitterAnchor {
    /// A dormant anchor at the origin.
    pub fn inactive() -> Self {
        Self {
            active: false,
            frame: CFrame::new(0.0, 0.0, 0.0),
            part_size: None,
            parent_velocity: Vector3::new(0.0, 0.0, 0.0),
        }
    }

    /// A point anchor at an attachment's world CFrame.
    pub fn attachment(frame: CFrame) -> Self {
        Self {
            active: true,
            frame,
            part_size: None,
            parent_velocity: Vector3::new(0.0, 0.0, 0.0),
        }
    }

    /// A box anchor at a part's world CFrame and size.
    pub fn part(frame: CFrame, size: Vector3) -> Self {
        Self {
            active: true,
            frame,
            part_size: Some(size),
            parent_velocity: Vector3::new(0.0, 0.0, 0.0),
        }
    }

    /// Sets the parent velocity used by `VelocityInheritance`.
    pub fn with_parent_velocity(mut self, velocity: Vector3) -> Self {
        self.parent_velocity = velocity;
        self
    }
}

impl Default for EmitterAnchor {
    fn default() -> Self {
        Self::inactive()
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ShapePoint {
    offset: Vector3,
    normal: Option<Vector3>,
}

#[derive(Debug, Clone)]
struct RandomFlipbook {
    frame: u32,
    previous: u32,
    next_change: f64,
    rng: SplitMix64,
}

#[derive(Debug, Clone)]
struct EmitterParticle {
    position: DVec3,
    velocity: DVec3,
    local_position: Option<DVec3>,
    age: f64,
    lifetime: f64,
    rotation: f32,
    rot_speed: f32,
    offsets: Vec<f32>,
    flipbook_framerate: f32,
    flipbook_start_uniform: f32,
    flipbook_random_seed: u64,
    random_flipbook: Option<RandomFlipbook>,
    detail_rotation: f32,
    detail_rot_speed: f32,
    warp_rotation: f32,
    warp_rot_speed: f32,
}

/// The camera-agnostic visual state produced by one emitter.
#[derive(Debug, Clone, PartialEq)]
pub struct EmitterVisual {
    /// The resolved base texture; `None` draws a solid quad.
    pub texture: Option<TextureId>,
    /// The resolved detail texture, when the layer is enabled.
    pub detail: Option<TextureId>,
    /// The resolved warp texture, when the layer is enabled.
    pub warp: Option<TextureId>,
    /// Live particles in emission order.
    pub particles: Vec<ParticleInstance>,
}

/// A `ParticleEmitter` and its deterministic stream.
#[derive(Debug, Clone)]
pub struct ParticleEmitter {
    properties: ParticleEmitterProperties,
    anchor: EmitterAnchor,
    seed: u64,
    rng: SplitMix64,
    credit: f64,
    particles: Vec<EmitterParticle>,
    layout: EnvelopeLayout,
    sequences: [NumberSequence; 14],
    was_active: bool,
    was_locked: bool,
    serial: u64,
}

impl ParticleEmitter {
    /// Builds an emitter seeded from its full name and the session seed.
    pub fn new(full_name: &str, session_seed: u64) -> Self {
        let properties = ParticleEmitterProperties::default();
        let sequences: [NumberSequence; 14] =
            properties.sequences().map(|sequence| sequence.clone());
        let layout = EnvelopeLayout::new(std::array::from_fn(|index| &sequences[index]));
        let seed = crate::rng::effect_seed(full_name, session_seed);
        Self {
            properties,
            anchor: EmitterAnchor::inactive(),
            seed,
            rng: SplitMix64::new(seed),
            credit: 0.0,
            particles: Vec::new(),
            layout,
            sequences,
            was_active: false,
            was_locked: false,
            serial: 0,
        }
    }

    /// The seed derived from the full name and session seed.
    pub const fn seed(&self) -> u64 {
        self.seed
    }

    /// The emitter's properties.
    pub fn properties(&self) -> &ParticleEmitterProperties {
        &self.properties
    }

    /// Mutable properties; the next phase observes the write.
    pub fn properties_mut(&mut self) -> &mut ParticleEmitterProperties {
        &mut self.properties
    }

    /// The current parent anchor.
    pub const fn anchor(&self) -> EmitterAnchor {
        self.anchor
    }

    /// Sets the parent anchor for the next phase.
    pub fn set_anchor(&mut self, anchor: EmitterAnchor) {
        self.anchor = anchor;
    }

    /// The number of live particles.
    pub fn active_particle_count(&self) -> usize {
        self.particles.len()
    }

    /// Removes every live particle without touching the credit or stream.
    pub fn clear(&mut self) -> usize {
        let removed = self.particles.len();
        self.particles.clear();
        removed
    }

    /// Spawns particles immediately, as the script `Emit` method does.
    ///
    /// The call is local; a replicated request is delivered by the host at
    /// the next visual effects phase. A dormant emitter spawns nothing.
    pub fn emit(&mut self, count: i32) -> usize {
        if !self.anchor.active || count <= 0 {
            return 0;
        }
        self.refresh_sequences();
        let mut spawned = 0;
        for _ in 0..count {
            if self.spawn_one().is_some() {
                spawned += 1;
            }
        }
        spawned
    }

    /// Advances the emitter by `frame_delta` and reports its visual state.
    pub fn step(
        &mut self,
        frame_delta: f64,
        global_wind: Vector3,
        textures: &TextureSet,
    ) -> EmitterVisual {
        let frame_delta = if frame_delta > 0.0 { frame_delta } else { 0.0 };
        let time_scale = clamp_finite(self.properties.time_scale, 0.0, 1.0);
        let dt = frame_delta * f64::from(time_scale);
        self.advance(dt, global_wind, textures)
    }

    /// Advances `num_frames` sixtieths of a second without producing output.
    pub fn fast_forward(&mut self, num_frames: i32, global_wind: Vector3, textures: &TextureSet) {
        let frames = num_frames.max(0);
        for _ in 0..frames {
            let _ = self.step(1.0 / 60.0, global_wind, textures);
        }
    }

    fn advance(&mut self, dt: f64, global_wind: Vector3, textures: &TextureSet) -> EmitterVisual {
        if !self.anchor.active {
            if self.was_active || !self.particles.is_empty() {
                self.particles.clear();
                self.credit = 0.0;
            }
            self.was_active = false;
            return self.build_visual(textures);
        }
        if !self.was_active {
            self.credit = 0.0;
            self.was_active = true;
        }

        if self.was_locked != self.properties.locked_to_part {
            let frame = self.anchor.frame;
            if self.properties.locked_to_part {
                for particle in &mut self.particles {
                    let local = frame.point_to_object_space(particle.position.to_vector3());
                    particle.local_position = Some(DVec3::from_vector3(local));
                }
            } else {
                for particle in &mut self.particles {
                    if let Some(local) = particle.local_position.take() {
                        particle.position =
                            DVec3::from_vector3(frame.point_to_world_space(local.to_vector3()));
                    }
                }
            }
            self.was_locked = self.properties.locked_to_part;
        }

        self.refresh_sequences();

        for particle in &mut self.particles {
            particle.age += dt;
        }
        self.particles
            .retain(|particle| particle.age + 1e-9 < particle.lifetime);

        let acceleration = DVec3::from_vector3(Vector3::new(
            sanitize(self.properties.acceleration.x),
            sanitize(self.properties.acceleration.y),
            sanitize(self.properties.acceleration.z),
        ));
        let drag = f64::from(sanitize(self.properties.drag));
        let wind = if self.properties.wind_affects_drag && drag > 0.0 {
            DVec3::from_vector3(global_wind)
        } else {
            DVec3::default()
        };
        let frame = self.anchor.frame;
        let locked = self.properties.locked_to_part;
        for particle in &mut self.particles {
            if let Some(local) = particle.local_position {
                particle.position =
                    DVec3::from_vector3(frame.point_to_world_space(local.to_vector3()));
            }
            integrate_motion(particle, dt, acceleration, drag, wind);
            if locked {
                particle.local_position = Some(DVec3::from_vector3(
                    frame.point_to_object_space(particle.position.to_vector3()),
                ));
            }
        }

        if self.properties.enabled {
            let rate = f64::from(clamp_finite(self.properties.rate, 0.0, 400.0));
            self.credit += rate * dt;
            let count = (self.credit + 1e-9).floor();
            if count > 0.0 {
                self.credit -= count;
                for _ in 0..(count as u64) {
                    self.spawn_one();
                }
            }
        } else {
            self.credit = 0.0;
        }

        for particle in &mut self.particles {
            update_random_flipbook(particle, &self.properties);
        }

        self.build_visual(textures)
    }

    fn refresh_sequences(&mut self) {
        let current: [NumberSequence; 14] =
            self.properties.sequences().map(|sequence| sequence.clone());
        let changed: [bool; 14] =
            std::array::from_fn(|index| current[index] != self.sequences[index]);
        if !changed.contains(&true) {
            return;
        }
        let new_layout = EnvelopeLayout::new(std::array::from_fn(|index| &current[index]));
        let old_layout = self.layout;
        // Rebuild each particle's offset buffer. Unchanged slots keep their
        // old values; changed slots are filled below in slot-major order.
        for particle in &mut self.particles {
            let old_offsets = std::mem::take(&mut particle.offsets);
            let mut offsets = vec![0.0_f32; new_layout.total()];
            for slot in SequenceSlot::ALL {
                let index = slot.index();
                if !changed[index] {
                    let old_start = old_layout.start(slot);
                    let old_end = old_start + old_layout.count(slot);
                    let new_start = new_layout.start(slot);
                    let count = new_layout.count(slot);
                    if let Some(source) = old_offsets.get(old_start..old_end) {
                        offsets[new_start..new_start + count].copy_from_slice(source);
                    }
                }
            }
            particle.offsets = offsets;
        }
        // Draw order: changed slots in the fixed order, each in particle
        // emission order.
        for slot in SequenceSlot::ALL {
            let index = slot.index();
            if !changed[index] {
                continue;
            }
            let start = new_layout.start(slot);
            for particle in &mut self.particles {
                let mut offset_index = start;
                for keypoint in current[index].keypoints() {
                    if keypoint.envelope() > 0.0 {
                        let value = self.rng.signed_range(keypoint.envelope());
                        if let Some(cell) = particle.offsets.get_mut(offset_index) {
                            *cell = value;
                        }
                        offset_index += 1;
                    }
                }
            }
        }
        self.sequences = current;
        self.layout = new_layout;
    }

    fn spawn_one(&mut self) -> Option<()> {
        let serial = self.serial;
        self.serial = self.serial.wrapping_add(1);
        let sequences = self.properties.sequences();
        let layout = self.layout;
        let draw = draw_spawn(
            &self.properties,
            self.anchor,
            &mut self.rng,
            &sequences,
            layout,
        )?;
        let (axis_index, axis_sign) = axis_direction(self.properties.emission_direction);
        let axis_local = axis_vector(axis_index, axis_sign);
        let axis_world = normalize(self.anchor.frame.vector_to_world_space(axis_local));
        let normal = draw
            .shape
            .normal
            .map(|normal| normalize(self.anchor.frame.vector_to_world_space(normal)));
        let base_direction = match self.properties.shape {
            ParticleEmitterShape::Box | ParticleEmitterShape::Disc => axis_world,
            ParticleEmitterShape::Sphere | ParticleEmitterShape::Cylinder => normal
                .filter(|normal| normal.magnitude() > 0.0)
                .unwrap_or(axis_world),
        };
        let direction = base_direction * draw.in_out;
        let direction = apply_spread(direction, draw.spread_x, draw.spread_y);
        let position = if self.anchor.part_size.is_some() {
            self.anchor.frame.point_to_world_space(draw.shape.offset)
        } else {
            self.anchor.frame.position()
        };
        let velocity = direction * draw.speed
            + self.anchor.parent_velocity * sanitize(self.properties.velocity_inheritance);
        let position = DVec3::from_vector3(position);
        let local_position = if self.properties.locked_to_part {
            Some(DVec3::from_vector3(
                self.anchor
                    .frame
                    .point_to_object_space(position.to_vector3()),
            ))
        } else {
            None
        };
        self.particles.push(EmitterParticle {
            position,
            velocity: DVec3::from_vector3(velocity),
            local_position,
            age: 0.0,
            lifetime: draw.lifetime,
            rotation: draw.rotation,
            rot_speed: draw.rot_speed,
            offsets: draw.offsets,
            flipbook_framerate: draw.flipbook_framerate,
            flipbook_start_uniform: draw.flipbook_start_uniform,
            flipbook_random_seed: self.seed ^ serial.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            random_flipbook: None,
            detail_rotation: draw.detail_rotation,
            detail_rot_speed: draw.detail_rot_speed,
            warp_rotation: draw.warp_rotation,
            warp_rot_speed: draw.warp_rot_speed,
        });
        Some(())
    }

    fn build_visual(&self, textures: &TextureSet) -> EmitterVisual {
        let base_id = textures.lookup(self.properties.resolved_texture_content());
        let detail_id = if self.properties.detail_enabled {
            if self.properties.detail_content.is_empty() {
                Some(textures.builtin(BuiltinTexture::DetailCloud))
            } else {
                textures.lookup(&self.properties.detail_content)
            }
        } else {
            None
        };
        let warp_id = if self.properties.warp_enabled {
            if self.properties.warp_content.is_empty() {
                Some(textures.builtin(BuiltinTexture::WarpNoise))
            } else {
                textures.lookup(&self.properties.warp_content)
            }
        } else {
            None
        };
        let base_texture = base_id.and_then(|id| textures.get(id));
        let particles = self
            .particles
            .iter()
            .map(|particle| self.instance(particle, base_texture))
            .collect();
        EmitterVisual {
            texture: base_id,
            detail: detail_id,
            warp: warp_id,
            particles,
        }
    }

    fn instance(&self, particle: &EmitterParticle, texture: Option<&Texture>) -> ParticleInstance {
        let fraction = if particle.lifetime > 0.0 {
            (particle.age / particle.lifetime).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let slot = |slot: SequenceSlot| -> f32 {
            sequence::sample_number(
                self.properties.sequences()[slot.index()],
                self.layout.offset_slice(&particle.offsets, slot),
                fraction,
            )
        };
        let integrate = |slot: SequenceSlot| -> f32 {
            sequence::integrate_number(
                self.properties.sequences()[slot.index()],
                self.layout.offset_slice(&particle.offsets, slot),
                fraction,
            ) as f32
        };
        let size = slot(SequenceSlot::Size).max(0.0);
        let squash = slot(SequenceSlot::Squash);
        let (width_scale, height_scale) = squash_scales(squash);
        let transparency = combine_transparency(
            slot(SequenceSlot::Transparency),
            self.properties.local_transparency_modifier,
        );
        let rotation =
            (particle.rotation + particle.rot_speed * particle.age as f32).rem_euclid(360.0);
        let layers = ParticleLayers {
            alpha_erosion: clamp_finite(slot(SequenceSlot::AlphaErosion), 0.0, 1.0),
            detail_size: slot(SequenceSlot::DetailSize),
            detail_squash: slot(SequenceSlot::DetailSquash),
            detail_rotation: particle.detail_rotation
                + particle.detail_rot_speed * particle.age as f32,
            detail_scroll: Vector2::new(
                integrate(SequenceSlot::DetailScrollSpeedX),
                integrate(SequenceSlot::DetailScrollSpeedY),
            ),
            detail_warp_strength: slot(SequenceSlot::DetailWarpStrength),
            warp_size: slot(SequenceSlot::WarpSize),
            warp_squash: slot(SequenceSlot::WarpSquash),
            warp_rotation: particle.warp_rotation + particle.warp_rot_speed * particle.age as f32,
            warp_scroll: Vector2::new(
                integrate(SequenceSlot::WarpScrollSpeedX),
                integrate(SequenceSlot::WarpScrollSpeedY),
            ),
            base_warp_strength: slot(SequenceSlot::BaseWarpStrength),
        };
        ParticleInstance {
            position: particle.position.to_vector3(),
            size: Vector2::new(size * width_scale, size * height_scale),
            rotation,
            color: sequence::sample_color(&self.properties.color, fraction),
            transparency,
            frame: flipbook_sample(&self.properties, particle, texture, fraction),
            orientation: self.properties.orientation,
            velocity: particle.velocity.to_vector3(),
            age: particle.age as f32,
            lifetime: particle.lifetime as f32,
            age_fraction: fraction,
            light_emission: clamp_finite(self.properties.light_emission, 0.0, 1.0),
            light_influence: clamp_finite(self.properties.light_influence, 0.0, 1.0),
            brightness: clamp_finite(self.properties.brightness, 0.0, 10_000.0),
            z_offset: self.properties.z_offset,
            layers,
        }
    }
}

struct SpawnDraw {
    lifetime: f64,
    speed: f32,
    shape: ShapePoint,
    in_out: f32,
    spread_x: f32,
    spread_y: f32,
    rotation: f32,
    rot_speed: f32,
    offsets: Vec<f32>,
    flipbook_framerate: f32,
    flipbook_start_uniform: f32,
    detail_rotation: f32,
    detail_rot_speed: f32,
    warp_rotation: f32,
    warp_rot_speed: f32,
}

fn draw_spawn(
    properties: &ParticleEmitterProperties,
    anchor: EmitterAnchor,
    rng: &mut SplitMix64,
    sequences: &[&NumberSequence; 14],
    layout: EnvelopeLayout,
) -> Option<SpawnDraw> {
    let lifetime_raw = rng.range(properties.lifetime.min(), properties.lifetime.max());
    let lifetime = if lifetime_raw.is_nan() {
        0.0
    } else {
        f64::from(lifetime_raw.clamp(0.0, 20.0))
    };
    let speed = sanitize(rng.range(properties.speed.min(), properties.speed.max()));
    let shape = match anchor.part_size {
        Some(size) => sample_shape(properties, size, rng),
        None => ShapePoint::default(),
    };
    let in_out = match properties.shape_in_out {
        ParticleEmitterShapeInOut::Outward => 1.0,
        ParticleEmitterShapeInOut::Inward => -1.0,
        ParticleEmitterShapeInOut::InAndOut => {
            if rng.uniform() < 0.5 {
                -1.0
            } else {
                1.0
            }
        }
    };
    let spread_limit = Vector2::new(
        clamp_finite(properties.spread_angle.x, 0.0, 360.0),
        clamp_finite(properties.spread_angle.y, 0.0, 360.0),
    );
    let spread_x = rng.range(-spread_limit.x, spread_limit.x);
    let spread_y = rng.range(-spread_limit.y, spread_limit.y);
    let rotation = sanitize(rng.range(properties.rotation.min(), properties.rotation.max()));
    let rot_speed = sanitize(rng.range(properties.rot_speed.min(), properties.rot_speed.max()));
    let offsets = layout.draw(*sequences, rng);
    let framerate = sanitize(rng.range(
        properties.flipbook_framerate.min(),
        properties.flipbook_framerate.max(),
    ))
    .clamp(0.0, 30.0);
    let start_uniform = rng.uniform_f32();
    let detail_rotation = sanitize(rng.range(
        properties.detail_rotation.min(),
        properties.detail_rotation.max(),
    ));
    let detail_rot_speed = sanitize(rng.range(
        properties.detail_rot_speed.min(),
        properties.detail_rot_speed.max(),
    ));
    let warp_rotation = sanitize(rng.range(
        properties.warp_rotation.min(),
        properties.warp_rotation.max(),
    ));
    let warp_rot_speed = sanitize(rng.range(
        properties.warp_rot_speed.min(),
        properties.warp_rot_speed.max(),
    ));
    if lifetime <= 0.0 {
        return None;
    }
    Some(SpawnDraw {
        lifetime,
        speed,
        shape,
        in_out,
        spread_x,
        spread_y,
        rotation,
        rot_speed,
        offsets,
        flipbook_framerate: framerate,
        flipbook_start_uniform: start_uniform,
        detail_rotation,
        detail_rot_speed,
        warp_rotation,
        warp_rot_speed,
    })
}

fn sample_shape(
    properties: &ParticleEmitterProperties,
    size: Vector3,
    rng: &mut SplitMix64,
) -> ShapePoint {
    let half = Vector3::new(
        size.x.max(0.001) * 0.5,
        size.y.max(0.001) * 0.5,
        size.z.max(0.001) * 0.5,
    );
    let partial = clamp_finite(properties.shape_partial, 0.0, 1.0);
    let (axis_index, axis_sign) = axis_direction(properties.emission_direction);
    match properties.shape {
        ParticleEmitterShape::Box => sample_box(properties.shape_style, half, rng),
        ParticleEmitterShape::Sphere => sample_sphere(
            properties.shape_style,
            half,
            partial,
            axis_index,
            axis_sign,
            rng,
        ),
        ParticleEmitterShape::Cylinder => sample_cylinder(
            properties.shape_style,
            half,
            partial,
            axis_index,
            axis_sign,
            rng,
        ),
        ParticleEmitterShape::Disc => sample_disc(half, partial, axis_index, axis_sign, rng),
    }
}

fn sample_box(style: ParticleEmitterShapeStyle, half: Vector3, rng: &mut SplitMix64) -> ShapePoint {
    match style {
        ParticleEmitterShapeStyle::Volume => {
            let offset = Vector3::new(
                (rng.uniform_f32() * 2.0 - 1.0) * half.x,
                (rng.uniform_f32() * 2.0 - 1.0) * half.y,
                (rng.uniform_f32() * 2.0 - 1.0) * half.z,
            );
            ShapePoint {
                offset,
                normal: None,
            }
        }
        ParticleEmitterShapeStyle::Surface => {
            let areas = [
                4.0 * half.y * half.z,
                4.0 * half.x * half.z,
                4.0 * half.x * half.y,
                4.0 * half.y * half.z,
                4.0 * half.x * half.z,
                4.0 * half.x * half.y,
            ];
            let total: f32 = areas.iter().sum();
            let pick = rng.uniform_f32() * total;
            let mut face = 0;
            let mut cumulative = 0.0;
            for (index, area) in areas.iter().enumerate() {
                cumulative += *area;
                if pick < cumulative {
                    face = index;
                    break;
                }
            }
            let a = rng.uniform_f32() * 2.0 - 1.0;
            let b = rng.uniform_f32() * 2.0 - 1.0;
            let offset = match face {
                0 => Vector3::new(half.x, a * half.y, b * half.z),
                1 => Vector3::new(a * half.x, half.y, b * half.z),
                2 => Vector3::new(a * half.x, b * half.y, half.z),
                3 => Vector3::new(-half.x, a * half.y, b * half.z),
                4 => Vector3::new(a * half.x, -half.y, b * half.z),
                _ => Vector3::new(a * half.x, b * half.y, -half.z),
            };
            let normal = match face {
                0 => Vector3::new(1.0, 0.0, 0.0),
                1 => Vector3::new(0.0, 1.0, 0.0),
                2 => Vector3::new(0.0, 0.0, 1.0),
                3 => Vector3::new(-1.0, 0.0, 0.0),
                4 => Vector3::new(0.0, -1.0, 0.0),
                _ => Vector3::new(0.0, 0.0, -1.0),
            };
            ShapePoint {
                offset,
                normal: Some(normal),
            }
        }
    }
}

fn sample_sphere(
    style: ParticleEmitterShapeStyle,
    half: Vector3,
    partial: f32,
    axis_index: usize,
    axis_sign: f32,
    rng: &mut SplitMix64,
) -> ShapePoint {
    let theta_max = PI * partial;
    let cos_max = theta_max.cos();
    let (radius, cos_theta, phi) = match style {
        ParticleEmitterShapeStyle::Volume => {
            let radius = rng.uniform_f32().cbrt();
            let cos_theta = 1.0 - rng.uniform_f32() * (1.0 - cos_max);
            let phi = TAU * rng.uniform_f32();
            (radius, cos_theta, phi)
        }
        ParticleEmitterShapeStyle::Surface => {
            let cos_theta = 1.0 - rng.uniform_f32() * (1.0 - cos_max);
            let phi = TAU * rng.uniform_f32();
            (1.0, cos_theta, phi)
        }
    };
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let (b, c) = perpendicular_axes(axis_index);
    let mut offset = [0.0_f32; 3];
    let mut scaled = [0.0_f32; 3];
    offset[axis_index] = axis_sign * half_component(half, axis_index) * radius * cos_theta;
    offset[b] = half_component(half, b) * radius * sin_theta * phi.cos();
    offset[c] = half_component(half, c) * radius * sin_theta * phi.sin();
    for index in 0..3 {
        scaled[index] = offset[index] / (half_component(half, index) * half_component(half, index));
    }
    let normal = Vector3::new(scaled[0], scaled[1], scaled[2]);
    let normal = normalize(normal);
    ShapePoint {
        offset: Vector3::new(offset[0], offset[1], offset[2]),
        normal: if normal.magnitude() > 0.0 {
            Some(normal)
        } else {
            None
        },
    }
}

fn sample_cylinder(
    style: ParticleEmitterShapeStyle,
    half: Vector3,
    partial: f32,
    axis_index: usize,
    axis_sign: f32,
    rng: &mut SplitMix64,
) -> ShapePoint {
    let (b, c) = perpendicular_axes(axis_index);
    let half_axis = half_component(half, axis_index);
    let half_b = half_component(half, b);
    let half_c = half_component(half, c);
    let mean_radius = (half_b + half_c) * 0.5;
    let south_radius = mean_radius;
    let north_radius = mean_radius * partial;
    let slant = ((2.0 * half_axis).powi(2) + (south_radius - north_radius).powi(2)).sqrt();
    let lateral_area = PI * (south_radius + north_radius) * slant;
    let south_cap = PI * half_b * half_c;
    let north_cap = PI * half_b * half_c * partial * partial;
    let total = lateral_area + south_cap + north_cap;
    let (t, rho, phi, cap_normal) = match style {
        ParticleEmitterShapeStyle::Volume => {
            let t = rng.uniform_f32() * 2.0 - 1.0;
            let rho = rng.uniform_f32().sqrt();
            let phi = TAU * rng.uniform_f32();
            (t, rho, phi, None)
        }
        ParticleEmitterShapeStyle::Surface => {
            let pick = rng.uniform_f32() * total;
            if pick < lateral_area {
                let t = rng.uniform_f32() * 2.0 - 1.0;
                let phi = TAU * rng.uniform_f32();
                (t, 1.0, phi, None)
            } else {
                let north = pick >= lateral_area + south_cap;
                let t = if north { 1.0 } else { -1.0 };
                let rho = rng.uniform_f32().sqrt();
                let phi = TAU * rng.uniform_f32();
                let normal = if north {
                    axis_vector(axis_index, axis_sign)
                } else {
                    axis_vector(axis_index, axis_sign) * -1.0
                };
                (t, rho, phi, Some(normal))
            }
        }
    };
    let profile = 1.0 - (1.0 - partial) * (t + 1.0) * 0.5;
    let mut offset = [0.0_f32; 3];
    offset[axis_index] = axis_sign * half_axis * t;
    offset[b] = half_b * rho * profile * phi.cos();
    offset[c] = half_c * rho * profile * phi.sin();
    let normal = if let Some(normal) = cap_normal {
        normal
    } else {
        let mut components = [0.0_f32; 3];
        components[b] = offset[b] / (half_b * half_b);
        components[c] = offset[c] / (half_c * half_c);
        let normal = Vector3::new(components[0], components[1], components[2]);
        let normal = normalize(normal);
        if normal.magnitude() > 0.0 {
            normal
        } else {
            axis_vector(axis_index, axis_sign)
        }
    };
    ShapePoint {
        offset: Vector3::new(offset[0], offset[1], offset[2]),
        normal: Some(normal),
    }
}

fn sample_disc(
    half: Vector3,
    partial: f32,
    axis_index: usize,
    axis_sign: f32,
    rng: &mut SplitMix64,
) -> ShapePoint {
    let (b, c) = perpendicular_axes(axis_index);
    let inner_squared = partial * partial;
    let rho = (inner_squared + rng.uniform_f32() * (1.0 - inner_squared)).sqrt();
    let phi = TAU * rng.uniform_f32();
    let mut offset = [0.0_f32; 3];
    offset[b] = half_component(half, b) * rho * phi.cos();
    offset[c] = half_component(half, c) * rho * phi.sin();
    ShapePoint {
        offset: Vector3::new(offset[0], offset[1], offset[2]),
        normal: Some(axis_vector(axis_index, axis_sign)),
    }
}

fn half_component(vector: Vector3, index: usize) -> f32 {
    match index {
        0 => vector.x,
        1 => vector.y,
        _ => vector.z,
    }
}

fn axis_vector(index: usize, sign: f32) -> Vector3 {
    let mut components = [0.0_f32; 3];
    components[index] = sign;
    Vector3::new(components[0], components[1], components[2])
}

fn normalize(vector: Vector3) -> Vector3 {
    let magnitude = vector.magnitude();
    if magnitude > 0.0 && magnitude.is_finite() {
        vector / magnitude
    } else {
        Vector3::new(0.0, 0.0, 0.0)
    }
}

fn rotate_about(vector: Vector3, axis: Vector3, angle: f32) -> Vector3 {
    let (sin, cos) = angle.sin_cos();
    vector * cos + axis.cross(vector) * sin + axis * (axis.dot(vector) * (1.0 - cos))
}

pub(crate) fn apply_spread(direction: Vector3, spread_x: f32, spread_y: f32) -> Vector3 {
    let direction = normalize(direction);
    if direction.magnitude() <= 0.0 {
        return Vector3::new(0.0, 1.0, 0.0);
    }
    let right = {
        let cross = WORLD_UP.cross(direction);
        if cross.magnitude() > 1e-6 {
            normalize(cross)
        } else {
            Vector3::new(1.0, 0.0, 0.0)
        }
    };
    let up = normalize(direction.cross(right));
    let after_x = rotate_about(direction, up, spread_x.to_radians());
    let after_y = rotate_about(after_x, right, spread_y.to_radians());
    normalize(after_y)
}

fn integrate_motion(
    particle: &mut EmitterParticle,
    dt: f64,
    acceleration: DVec3,
    drag: f64,
    wind: DVec3,
) {
    crate::vec3d::integrate_kinematics(
        &mut particle.position,
        &mut particle.velocity,
        dt,
        acceleration,
        drag,
        wind,
    );
}

fn grid_count(properties: &ParticleEmitterProperties) -> u32 {
    let (columns, rows) = properties
        .flipbook_layout
        .grid(properties.flipbook_size_x, properties.flipbook_size_y);
    columns.saturating_mul(rows)
}

fn random_interval(particle: &EmitterParticle) -> f64 {
    if particle.flipbook_framerate > 0.0 {
        1.0 / f64::from(particle.flipbook_framerate)
    } else {
        f64::INFINITY
    }
}

fn update_random_flipbook(particle: &mut EmitterParticle, properties: &ParticleEmitterProperties) {
    if properties.flipbook_mode != ParticleFlipbookMode::Random {
        return;
    }
    let count = grid_count(properties);
    if count == 0 {
        return;
    }
    let interval = random_interval(particle);
    match &mut particle.random_flipbook {
        None => {
            let start = if properties.flipbook_start_random {
                ((particle.flipbook_start_uniform * count as f32).floor() as u32).min(count - 1)
            } else {
                0
            };
            particle.random_flipbook = Some(RandomFlipbook {
                frame: start,
                previous: start,
                next_change: interval,
                rng: SplitMix64::new(particle.flipbook_random_seed),
            });
        }
        Some(state) => {
            state.frame = state.frame.min(count - 1);
            state.previous = state.previous.min(count - 1);
            if interval.is_finite() && interval > 0.0 {
                while particle.age >= state.next_change {
                    state.previous = state.frame;
                    state.frame = choose_other_frame(state.frame, count, &mut state.rng);
                    state.next_change += interval;
                }
            }
        }
    }
}

fn choose_other_frame(frame: u32, count: u32, rng: &mut SplitMix64) -> u32 {
    if count <= 1 {
        return 0;
    }
    let choice = rng.integer(count - 1);
    if choice >= frame { choice + 1 } else { choice }
}

fn flipbook_sample(
    properties: &ParticleEmitterProperties,
    particle: &EmitterParticle,
    texture: Option<&Texture>,
    age_fraction: f32,
) -> FlipbookSample {
    if properties.flipbook_layout == ParticleFlipbookLayout::None {
        return FlipbookSample::FULL;
    }
    let (columns, rows) = properties
        .flipbook_layout
        .grid(properties.flipbook_size_x, properties.flipbook_size_y);
    let count = columns.saturating_mul(rows);
    if count <= 1 {
        return FlipbookSample::FULL;
    }
    let compatible = texture
        .map(|texture| texture.width() % columns == 0 && texture.height() % rows == 0)
        .unwrap_or(false);
    if !compatible {
        return FlipbookSample::FULL;
    }
    let (frame, next, blend) = match properties.flipbook_mode {
        ParticleFlipbookMode::Loop => {
            let start = if properties.flipbook_start_random {
                particle.flipbook_start_uniform * count as f32
            } else {
                0.0
            };
            let progress = start + particle.flipbook_framerate * particle.age as f32;
            let wrapped = progress.rem_euclid(count as f32);
            let index = (wrapped.floor() as u32).min(count - 1);
            let fraction = wrapped - index as f32;
            let next = (index + 1) % count;
            (index, next, fraction)
        }
        ParticleFlipbookMode::OneShot => {
            let start = if properties.flipbook_start_random {
                (particle.flipbook_start_uniform * count as f32).floor()
            } else {
                0.0
            };
            let progress = start + age_fraction * count as f32;
            let index = (progress.floor() as u32).min(count - 1);
            let fraction = if index >= count - 1 {
                0.0
            } else {
                progress - index as f32
            };
            (index, (index + 1).min(count - 1), fraction)
        }
        ParticleFlipbookMode::PingPong => {
            let period = (2 * count).saturating_sub(2).max(1) as f32;
            let start = if properties.flipbook_start_random {
                particle.flipbook_start_uniform * period
            } else {
                0.0
            };
            let progress =
                (start + particle.flipbook_framerate * particle.age as f32).rem_euclid(period);
            let floor = progress.floor();
            let fraction = progress - floor;
            if progress <= (count - 1) as f32 {
                let index = (floor as u32).min(count - 1);
                let next = if index + 1 < count {
                    index + 1
                } else {
                    count.saturating_sub(2)
                };
                (index, next, fraction)
            } else {
                let index = ((2 * count).saturating_sub(2) as f32 - floor) as u32;
                let index = index.min(count - 1);
                let next = if index > 0 {
                    index - 1
                } else {
                    1.min(count - 1)
                };
                (index, next, fraction)
            }
        }
        ParticleFlipbookMode::Random => {
            let Some(state) = &particle.random_flipbook else {
                return FlipbookSample::FULL;
            };
            if !properties.flipbook_blend_frames {
                (state.frame, state.frame, 0.0)
            } else {
                let interval = random_interval(particle);
                let blend = if interval.is_finite() && interval > 0.0 {
                    ((particle.age - (state.next_change - interval)) / interval).clamp(0.0, 1.0)
                        as f32
                } else {
                    0.0
                };
                (state.previous, state.frame, blend)
            }
        }
    };
    let frame_rect = UvRect::frame(frame % columns, frame / columns, columns, rows);
    let next_rect = UvRect::frame(next % columns, next / columns, columns, rows);
    let blend = if properties.flipbook_blend_frames && next != frame {
        blend
    } else {
        0.0
    };
    let next = if blend > 0.0 { next } else { frame };
    FlipbookSample {
        frame,
        next_frame: next,
        blend,
        uv: frame_rect,
        next_uv: if next == frame { frame_rect } else { next_rect },
    }
}
