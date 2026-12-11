//! The native default player camera.
//!
//! This module implements `docs/spec/humanoid-character.md` section 3.12: the
//! `CameraType.Custom` follow camera that orbits the local character, the
//! mouse-lock and first-person rules, and the collision/occlusion pull-in.
//! The controller only writes `Camera.CFrame`, `Camera.Focus` and the local
//! character's visual properties; it never touches renderer internals or the
//! projection.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Ray, Vector2, Vector3};
use rbx_script::{
    CameraProjection, CameraViewport, ProjectedCameraPoint, QueryFilter, WorldRaycastResult,
};
use rbx_variant::{Ref, Variant};

use super::character;
use super::physics::PhysicsWorldProvider;

/// `Workspace.CurrentCamera`'s camera type value for `Fixed`.
pub const CAMERA_TYPE_FIXED: u32 = 0;
/// `Workspace.CurrentCamera`'s camera type value for `Custom`.
pub const CAMERA_TYPE_CUSTOM: u32 = 5;
/// `Workspace.CurrentCamera`'s camera type value for `Scriptable`.
pub const CAMERA_TYPE_SCRIPTABLE: u32 = 6;
/// `Workspace.CurrentCamera`'s camera type value for `Orbital`.
pub const CAMERA_TYPE_ORBITAL: u32 = 7;

/// The `rbx-script` camera projection provider over the client's tree.
///
/// `rbx-script` does not depend on `rbx-render`, so `player` installs this
/// adapter. It builds the renderer's camera description from the instance on
/// every call, so a script write to `CFrame`, `FieldOfView`, the projection
/// properties or `ViewportSize` is visible to the next screen-space method.
#[derive(Debug, Clone)]
pub(crate) struct CameraProjectionHost {
    dom: Rc<Dom>,
}

impl CameraProjectionHost {
    /// Wraps the client's instance tree.
    pub(crate) fn new(dom: Rc<Dom>) -> Self {
        Self { dom }
    }

    fn render_camera(&self, camera: Ref, client: CameraViewport) -> Option<rbx_render::Camera> {
        let instance = self.dom.instance(camera)?;
        if !instance.is_a("Camera") {
            return None;
        }
        let inset = client.gui_inset;
        let viewport = rbx_render::Viewport::with_insets(
            client.size,
            rbx_render::Insets::ZERO,
            rbx_render::Insets::new(inset.x, inset.y),
        );
        Some(super::scene::camera_from(&instance, viewport))
    }
}

impl CameraProjection for CameraProjectionHost {
    fn project(
        &self,
        camera: Ref,
        point: Vector3,
        viewport: CameraViewport,
        screen: bool,
    ) -> Option<ProjectedCameraPoint> {
        let camera = self.render_camera(camera, viewport)?;
        let projected = if screen {
            camera.world_to_screen_point(point)
        } else {
            camera.world_to_viewport_point(point)
        };
        Some(ProjectedCameraPoint {
            x: projected.x,
            y: projected.y,
            depth: projected.depth,
            on_screen: projected.on_screen,
        })
    }

    fn ray(
        &self,
        camera: Ref,
        x: f32,
        y: f32,
        depth: f32,
        viewport: CameraViewport,
        screen: bool,
    ) -> Option<Ray> {
        let camera = self.render_camera(camera, viewport)?;
        Some(if screen {
            camera.screen_point_to_ray(x, y, depth)
        } else {
            camera.viewport_point_to_ray(x, y, depth)
        })
    }
}

/// Ensures `Workspace.CurrentCamera` names a `Camera`, creating and
/// parenting the default camera when it does not.
///
/// The client calls this before any script boots, so a script reading
/// `workspace.CurrentCamera` on its first line sees the default camera. A
/// place without a `Workspace` is left alone.
pub(crate) fn ensure_current_camera(dom: &Dom) -> Result<Option<Instance>, rbx_dom::DomError> {
    let Some(workspace) = character::workspace(dom) else {
        return Ok(None);
    };
    if let Some(Variant::Ref(Some(referent))) = workspace.get_property("CurrentCamera")
        && let Some(camera) = dom.instance(referent)
        && camera.is_a("Camera")
    {
        ensure_default_viewport(&camera);
        return Ok(Some(camera));
    }
    let camera = dom.create_for_load("Camera")?;
    camera.set_parent(Some(&workspace))?;
    dom.without_event_observer(|| {
        let _ = camera.load_property(
            "CameraType",
            Variant::Enum(rbx_variant::EnumValue(CAMERA_TYPE_CUSTOM)),
        );
        let _ = camera.load_property("ViewportSize", Variant::Vector2(Vector2::new(1.0, 1.0)));
        let _ = workspace.load_property("CurrentCamera", Variant::Ref(Some(camera.referent())));
    });
    Ok(Some(camera))
}

/// Writes the current camera's script-visible `ViewportSize`.
///
/// The client host calls this on window creation and every resize, before the
/// frame that reads the camera. A tree without a `Workspace` or a current
/// camera is not an error: the place may legitimately not render.
pub(crate) fn write_viewport(dom: &Dom, size: Vector2) -> Result<(), rbx_dom::DomError> {
    let Some(workspace) = character::workspace(dom) else {
        return Ok(());
    };
    let Some(Variant::Ref(Some(referent))) = workspace.get_property("CurrentCamera") else {
        return Ok(());
    };
    let Some(camera) = dom.instance(referent) else {
        return Ok(());
    };
    if !camera.is_a("Camera") {
        return Ok(());
    }
    camera.load_property("ViewportSize", Variant::Vector2(size))
}

/// Gives a camera that has never been current the documented initial
/// `ViewportSize` of `(1, 1)`.
fn ensure_default_viewport(camera: &Instance) {
    if camera.get_property("ViewportSize").is_none() {
        let _ = camera.load_property("ViewportSize", Variant::Vector2(Vector2::new(1.0, 1.0)));
    }
}

/// The numeric constants of the default camera.
///
/// They are the values fixed by `docs/spec/humanoid-character.md`; a host and
/// its tests read the same configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraConfig {
    /// Distance in studs a new character starts with.
    pub initial_distance: f32,
    /// Lowest stored distance in studs.
    pub min_distance: f32,
    /// Highest stored distance in studs.
    pub max_distance: f32,
    /// Distance factor of one wheel notch.
    pub zoom_factor: f32,
    /// Largest pitch magnitude in radians.
    pub pitch_limit: f32,
    /// Distances below this many studs are first person.
    pub first_person_distance: f32,
    /// Gap left between the camera and a collision surface.
    pub collision_margin: f32,
    /// Nearest the collision pull-in may place the camera.
    pub collision_minimum: f32,
    /// Distance the occlusion rule clamps to when the character is hidden.
    pub occlusion_distance: f32,
    /// Transparency at or above which a part does not block the camera.
    pub occluder_transparency: f32,
    /// Transparency a part below which counts as a hard occluder.
    pub hidden_transparency: f32,
    /// Highest number of transparent parts a single ray passes through.
    pub ray_passes: usize,
}

impl Default for CameraConfig {
    fn default() -> Self {
        Self {
            initial_distance: 12.5,
            min_distance: 0.5,
            max_distance: 128.0,
            zoom_factor: 1.1,
            pitch_limit: 80.0_f32.to_radians(),
            first_person_distance: 1.0,
            collision_margin: 0.25,
            collision_minimum: 0.5,
            occlusion_distance: 2.0,
            occluder_transparency: 0.99,
            hidden_transparency: 0.25,
            ray_passes: 8,
        }
    }
}

/// The player properties that affect camera clamping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraBounds {
    /// `Player.CameraMinZoomDistance`, clamped to the max.
    pub min_distance: f32,
    /// `Player.CameraMaxZoomDistance`.
    pub max_distance: f32,
    /// `Player.DevCameraOcclusionMode` (`Zoom` or `Invisicam`).
    pub occlusion_mode: u32,
}

/// Reads the local player's occlusion mode.
///
/// The dump's member is `DevCameraOcclusionMode` (`Zoom` = 0,
/// `Invisicam` = 1); `Player.OcclusionMode` does not exist. `Player` itself
/// carries no default for the property, so a missing value falls back to
/// `Zoom`.
pub(crate) fn player_occlusion_mode(player: &Instance) -> u32 {
    enum_property(player, "DevCameraOcclusionMode").unwrap_or(0)
}

impl CameraBounds {
    /// Resolves the public min/max adjustment rule.
    ///
    /// A minimum above the maximum is clamped down to the maximum; the result
    /// is always usable.
    pub fn new(min_distance: f32, max_distance: f32, occlusion_mode: u32) -> Self {
        let max = if max_distance.is_finite() {
            max_distance.max(0.0)
        } else {
            128.0
        };
        let min = if min_distance.is_finite() {
            min_distance.min(max).max(0.0)
        } else {
            0.5_f32.min(max)
        };
        Self {
            min_distance: min,
            max_distance: max,
            occlusion_mode,
        }
    }
}

/// A resolved camera subject: what the default follow camera orbits.
pub(crate) enum CameraSubject {
    /// The local character's Humanoid.
    LocalHumanoid {
        /// The Humanoid instance.
        humanoid: Instance,
        /// The character model.
        model: Instance,
    },
    /// The local character's Humanoid, resolved for a subject comparison.
    OtherHumanoid {
        /// The Humanoid instance.
        humanoid: Instance,
        /// The character model.
        model: Instance,
    },
    /// A `BasePart`.
    Part(Instance),
    /// A `Model` with a pivot part.
    Model(Instance),
    /// An instance that exposes a `CFrame` but is not a part.
    Framed(Instance),
}

/// The camera state that persists between frames.
#[derive(Debug)]
pub struct CameraController {
    config: CameraConfig,
    yaw: f32,
    pitch: f32,
    distance: f32,
    mouse_locked: bool,
    forced_first_person: bool,
    first_person: bool,
    bounds: CameraBounds,
    subject: Option<u64>,
    installed_character: Option<u64>,
    invisicam_saved: HashMap<u64, Option<f32>>,
}

impl Default for CameraController {
    fn default() -> Self {
        Self::new()
    }
}

impl CameraController {
    /// A camera controller in its initial state.
    pub fn new() -> Self {
        let config = CameraConfig::default();
        Self {
            config,
            yaw: 0.0,
            pitch: 0.0,
            distance: config.initial_distance,
            mouse_locked: false,
            forced_first_person: false,
            first_person: false,
            bounds: CameraBounds::new(config.min_distance, config.max_distance, 0),
            subject: None,
            installed_character: None,
            invisicam_saved: HashMap::new(),
        }
    }

    /// The numeric configuration.
    pub fn config(&self) -> &CameraConfig {
        &self.config
    }

    /// Replaces the numeric configuration.
    pub fn set_config(&mut self, config: CameraConfig) {
        self.config = config;
        self.bounds = CameraBounds::new(
            config.min_distance,
            config.max_distance,
            self.bounds.occlusion_mode,
        );
        self.reclamp_distance();
    }

    /// The stored yaw in radians.
    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    /// Sets the stored yaw.
    pub fn set_yaw(&mut self, yaw: f32) {
        if yaw.is_finite() {
            self.yaw = yaw;
        }
    }

    /// The stored pitch in radians, already clamped.
    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    /// Sets the pitch, clamped to `[-80°, +80°]`.
    pub fn set_pitch(&mut self, pitch: f32) {
        if pitch.is_finite() {
            self.pitch = pitch.clamp(-self.config.pitch_limit, self.config.pitch_limit);
        }
    }

    /// The stored third-person distance in studs.
    pub fn distance(&self) -> f32 {
        self.distance
    }

    /// Sets the distance, clamped to the active player bounds.
    pub fn set_distance(&mut self, distance: f32) {
        if distance.is_finite() {
            self.distance = distance.clamp(self.bounds.min_distance, self.bounds.max_distance);
            self.refresh_first_person();
        }
    }

    /// The current player zoom and occlusion bounds.
    pub fn bounds(&self) -> CameraBounds {
        self.bounds
    }

    /// Multiplies the distance by `factor^notches`, clamped.
    pub fn zoom(&mut self, notches: f32) {
        if !notches.is_finite() {
            return;
        }
        let factor = self.config.zoom_factor.powf(notches);
        if factor.is_finite() {
            self.set_distance(self.distance * factor);
        }
    }

    /// Adds a mouse or stick look delta.
    pub fn look(&mut self, delta_yaw: f32, delta_pitch: f32) {
        if delta_yaw.is_finite() {
            self.yaw = (self.yaw + delta_yaw).rem_euclid(std::f32::consts::TAU);
        }
        if delta_pitch.is_finite() {
            self.set_pitch(self.pitch + delta_pitch);
        }
    }

    /// Whether mouse look is active.
    ///
    /// First person derives a lock even when the player has not toggled it.
    pub fn mouse_locked(&self) -> bool {
        self.mouse_locked || self.first_person
    }

    /// Sets the mouse-lock flag.
    pub fn set_mouse_locked(&mut self, locked: bool) {
        self.mouse_locked = locked;
    }

    /// Toggles mouse lock and returns the new value.
    pub fn toggle_mouse_lock(&mut self) -> bool {
        self.mouse_locked = !self.mouse_locked;
        self.mouse_locked
    }

    /// Whether the controller is presenting a first-person view.
    pub fn first_person(&self) -> bool {
        self.first_person
    }

    /// Forces first person for `LockFirstPerson`, independent of distance.
    pub fn set_forced_first_person(&mut self, forced: bool) {
        self.forced_first_person = forced;
        self.refresh_first_person();
    }

    /// Recomputes the derived first-person flag.
    fn refresh_first_person(&mut self) {
        self.first_person =
            self.forced_first_person || self.distance < self.config.first_person_distance;
    }

    /// Re-clamps the stored distance to the active bounds.
    fn reclamp_distance(&mut self) {
        self.distance = self
            .distance
            .max(self.bounds.min_distance)
            .min(self.bounds.max_distance);
        self.refresh_first_person();
    }

    /// The camera's world position for a focus and orientation.
    pub fn camera_position(&self, focus: Vector3) -> Vector3 {
        let direction = self.view_direction();
        if self.first_person {
            focus
        } else {
            focus + direction * self.distance
        }
    }

    /// The unit direction from the focus toward the third-person camera.
    pub fn view_direction(&self) -> Vector3 {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        Vector3::new(sin_yaw * cos_pitch, sin_pitch, cos_yaw * cos_pitch)
    }

    /// The orientation the camera uses at the current yaw and pitch.
    pub fn orientation(&self) -> CFrame {
        let direction = self.view_direction();
        CFrame::look_at_with_up(Vector3::ZERO, -direction, Vector3::Y_AXIS)
    }

    /// Installs the default camera and follows the current subject.
    ///
    /// `local_character` is the character model the local player owns, or
    /// `None` while it does not exist. Returns the camera `CFrame` written,
    /// or `None` when the camera was left untouched.
    pub(crate) fn update(
        &mut self,
        dom: &Dom,
        physics: &RefCell<PhysicsWorldProvider>,
        local_character: Option<&Instance>,
        bounds: CameraBounds,
        forced_first_person: bool,
    ) -> Option<CFrame> {
        let workspace = character::workspace(dom)?;
        let camera = self.ensure_camera(dom, &workspace)?;
        self.bounds = bounds;
        self.set_forced_first_person(forced_first_person);
        self.reclamp_distance();

        if self.installed_character != local_character.map(Instance::referent).map(|r| r.get()) {
            if let Some(model) = local_character
                && let Some(humanoid) = character::find_humanoid(model)
            {
                // The default controller claims the camera only while it is
                // still at its untouched `Fixed` default. A script that set
                // `Scriptable` (or any other mode) before the character
                // spawned keeps its choice; the controller resumes as soon as
                // the script sets `Custom` again.
                let camera_type =
                    enum_property(&camera, "CameraType").unwrap_or(CAMERA_TYPE_CUSTOM);
                dom.without_event_observer(|| {
                    if camera_type == CAMERA_TYPE_FIXED {
                        let _ = camera.load_property(
                            "CameraType",
                            Variant::Enum(rbx_variant::EnumValue(CAMERA_TYPE_CUSTOM)),
                        );
                    }
                    let _ = camera
                        .load_property("CameraSubject", Variant::Ref(Some(humanoid.referent())));
                });
                self.reset_for_character(model);
            }
            self.installed_character = local_character.map(Instance::referent).map(|r| r.get());
        }

        let camera_type = enum_property(&camera, "CameraType").unwrap_or(CAMERA_TYPE_CUSTOM);
        if camera_type == CAMERA_TYPE_SCRIPTABLE {
            return None;
        }
        if camera_type != CAMERA_TYPE_CUSTOM && camera_type != CAMERA_TYPE_ORBITAL {
            return None;
        }

        let subject = self.resolve_subject(dom, &camera, local_character)?;
        let subject_key = subject.key();
        if self.subject != Some(subject_key) {
            self.subject = Some(subject_key);
            self.pitch = 0.0;
            if let Some(yaw) = subject.pivot(dom).map(|(_, yaw)| yaw) {
                self.yaw = yaw;
            }
            self.reclamp_distance();
        }
        let (focus, local_humanoid) = subject.focus(dom)?;

        if camera_type == CAMERA_TYPE_ORBITAL {
            self.pitch = 0.0;
        }
        self.refresh_first_person();

        let direction = self.view_direction();
        let mut effective = self.distance;
        let excluded = subject.excluded_parts(dom);
        if !self.first_person {
            effective =
                self.collision_distance(dom, physics, focus, direction, effective, &excluded);
            if let Some(head) = subject.head(dom) {
                if self.bounds.occlusion_mode == 0 {
                    let camera_position = focus + direction * effective;
                    if self.head_is_occluded(dom, physics, camera_position, head, &excluded) {
                        effective = effective.min(self.config.occlusion_distance);
                    }
                } else {
                    let camera_position = focus + direction * effective;
                    self.apply_invisicam(dom, physics, camera_position, head, &excluded);
                }
            } else {
                self.clear_invisicam(dom);
            }
        } else {
            self.clear_invisicam(dom);
        }

        let position = if self.first_person {
            focus
        } else {
            focus + direction * effective
        };
        let rotation = CFrame::look_at_with_up(Vector3::ZERO, -direction, Vector3::Y_AXIS);
        let camera_cframe = CFrame::from_position(position) * rotation;
        let focus_cframe = CFrame::from_position(focus) * camera_cframe.rotation();
        dom.without_event_observer(|| {
            let _ = camera.load_property("CFrame", Variant::CFrame(camera_cframe));
            let _ = camera.load_property("Focus", Variant::CFrame(focus_cframe));
        });

        if local_humanoid.is_some() {
            self.set_first_person_transparency(dom, local_character);
        } else if let Some(model) = local_character {
            self.set_parts_transparency(dom, model, 0.0);
        }
        Some(camera_cframe)
    }

    /// Adopts the stored state for a new local character.
    fn reset_for_character(&mut self, model: &Instance) {
        if let Some(root) = character::find_root(model) {
            let cframe = cframe_property(&root, "CFrame").unwrap_or(CFrame::IDENTITY);
            self.yaw = yaw_of(cframe);
        } else {
            self.yaw = 0.0;
        }
        self.pitch = 0.0;
        self.distance = self
            .config
            .initial_distance
            .clamp(self.bounds.min_distance, self.bounds.max_distance);
        self.first_person = false;
        self.invisicam_saved.clear();
    }

    /// Ensures `Workspace.CurrentCamera` is a `Camera` and returns it.
    fn ensure_camera(&self, dom: &Dom, _workspace: &Instance) -> Option<Instance> {
        ensure_current_camera(dom).ok().flatten()
    }

    /// Picks the camera subject: an explicit `CameraSubject` or the local
    /// character's Humanoid.
    fn resolve_subject(
        &self,
        dom: &Dom,
        camera: &Instance,
        local_character: Option<&Instance>,
    ) -> Option<CameraSubject> {
        let explicit = match camera.get_property("CameraSubject") {
            Some(Variant::Ref(referent)) => referent.and_then(|referent| dom.instance(referent)),
            _ => None,
        };
        let local_humanoid = local_character.and_then(character::find_humanoid);
        let subject = explicit.or_else(|| local_humanoid.clone())?;
        let is_local = local_humanoid
            .as_ref()
            .is_some_and(|humanoid| humanoid.referent() == subject.referent());
        if subject.is_a("Humanoid") {
            let model = subject.parent()?;
            return Some(if is_local {
                CameraSubject::LocalHumanoid {
                    humanoid: subject,
                    model,
                }
            } else {
                CameraSubject::OtherHumanoid {
                    humanoid: subject,
                    model,
                }
            });
        }
        if subject.is_a("BasePart") {
            return Some(CameraSubject::Part(subject));
        }
        if subject.is_a("Model") {
            return Some(CameraSubject::Model(subject));
        }
        Some(CameraSubject::Framed(subject))
    }

    /// The collision-limited distance from `focus` along `direction`.
    fn collision_distance(
        &self,
        dom: &Dom,
        physics: &RefCell<PhysicsWorldProvider>,
        focus: Vector3,
        direction: Vector3,
        distance: f32,
        excluded: &[rbx_variant::Ref],
    ) -> f32 {
        if !(distance.is_finite() && distance > 0.0) {
            return 0.0;
        }
        let mut exclude = excluded.to_vec();
        let mut origin = focus;
        let mut remaining = distance;
        for _ in 0..self.config.ray_passes {
            let filter = QueryFilter {
                exclude: exclude.clone(),
                ..QueryFilter::default()
            };
            let hit = physics
                .borrow()
                .raycast_current(origin, direction * remaining, &filter);
            let Ok(Some(hit)) = hit else {
                break;
            };
            if self.is_clear_hit(dom, &hit, excluded) {
                let effective = (hit.distance - self.config.collision_margin)
                    .clamp(self.config.collision_minimum, distance);
                return effective;
            }
            let step = hit.distance + 1.0e-3;
            if step > remaining {
                break;
            }
            origin = origin + direction * step;
            remaining -= step;
            exclude.push(hit.instance);
        }
        distance
    }

    /// Whether a ray hit is a camera-blocking surface.
    fn is_clear_hit(
        &self,
        dom: &Dom,
        hit: &WorldRaycastResult,
        excluded: &[rbx_variant::Ref],
    ) -> bool {
        if excluded.contains(&hit.instance) {
            return false;
        }
        let part = match dom.instance(hit.instance) {
            Some(part) => part,
            None => return false,
        };
        transparency(&part) < self.config.occluder_transparency
    }

    /// Whether the character's head is hidden from the camera.
    fn head_is_occluded(
        &self,
        dom: &Dom,
        physics: &RefCell<PhysicsWorldProvider>,
        camera_position: Vector3,
        head: Vector3,
        excluded: &[rbx_variant::Ref],
    ) -> bool {
        let delta = head - camera_position;
        let length = delta.magnitude();
        if !(length.is_finite() && length > 1.0e-4) {
            return false;
        }
        let direction = delta.unit();
        let mut origin = camera_position;
        let mut remaining = length;
        let mut exclude = excluded.to_vec();
        for _ in 0..self.config.ray_passes {
            let filter = QueryFilter {
                exclude: exclude.clone(),
                ..QueryFilter::default()
            };
            let Ok(Some(hit)) =
                physics
                    .borrow()
                    .raycast_current(origin, direction * remaining, &filter)
            else {
                return false;
            };
            if hit.distance >= remaining - 1.0e-3 {
                return false;
            }
            let Some(part) = dom.instance(hit.instance) else {
                return false;
            };
            if transparency(&part) < self.config.hidden_transparency {
                return true;
            }
            let step = hit.distance + 1.0e-3;
            if step >= remaining {
                return false;
            }
            origin = origin + direction * step;
            remaining -= step;
            exclude.push(hit.instance);
        }
        false
    }

    /// Applies the `Invisicam` rule: fade the occluding part for this client.
    fn apply_invisicam(
        &mut self,
        dom: &Dom,
        physics: &RefCell<PhysicsWorldProvider>,
        camera_position: Vector3,
        head: Vector3,
        excluded: &[rbx_variant::Ref],
    ) {
        let delta = head - camera_position;
        let length = delta.magnitude();
        if !(length.is_finite() && length > 1.0e-4) {
            self.clear_invisicam(dom);
            return;
        }
        let filter = QueryFilter {
            exclude: excluded.to_vec(),
            ..QueryFilter::default()
        };
        let hit = physics
            .borrow()
            .raycast_current(camera_position, delta.unit() * length, &filter)
            .ok()
            .flatten()
            .filter(|hit| hit.distance < length - 1.0e-3)
            .and_then(|hit| dom.instance(hit.instance))
            .filter(|part| transparency(part) < self.config.occluder_transparency);
        let mut kept = HashMap::new();
        if let Some(part) = hit {
            let key = part.referent().get();
            let previous = self
                .invisicam_saved
                .get(&key)
                .copied()
                .unwrap_or_else(|| float_property(&part, "LocalTransparencyModifier"));
            kept.insert(key, previous);
            dom.without_event_observer(|| {
                let _ = part.load_property("LocalTransparencyModifier", Variant::Float32(0.75));
            });
        }
        for (referent, previous) in &self.invisicam_saved {
            if kept.contains_key(referent) {
                continue;
            }
            if let Some(part) = rbx_variant::Ref::new(*referent).and_then(|r| dom.instance(r)) {
                let value = match previous {
                    Some(value) => Variant::Float32(*value),
                    None => Variant::Float32(0.0),
                };
                dom.without_event_observer(|| {
                    let _ = part.load_property("LocalTransparencyModifier", value);
                });
            }
        }
        self.invisicam_saved = kept;
    }

    /// Restores every `Invisicam` transparency change.
    fn clear_invisicam(&mut self, dom: &Dom) {
        for (referent, previous) in self.invisicam_saved.drain() {
            if let Some(part) = rbx_variant::Ref::new(referent).and_then(|r| dom.instance(r)) {
                let value = match previous {
                    Some(value) => Variant::Float32(value),
                    None => Variant::Float32(0.0),
                };
                dom.without_event_observer(|| {
                    let _ = part.load_property("LocalTransparencyModifier", value);
                });
            }
        }
    }

    /// Sets or clears the local character's first-person transparency.
    fn set_first_person_transparency(&self, dom: &Dom, local_character: Option<&Instance>) {
        let value = if self.first_person { 1.0 } else { 0.0 };
        if let Some(model) = local_character {
            self.set_parts_transparency(dom, model, value);
        }
    }

    /// Sets every body part's `LocalTransparencyModifier`, keeping tool parts.
    fn set_parts_transparency(&self, dom: &Dom, model: &Instance, value: f32) {
        let mut tool_parts = Vec::new();
        for descendant in model.descendants() {
            if descendant.is_a("Tool") {
                tool_parts.extend(
                    descendant
                        .descendants()
                        .into_iter()
                        .filter(|part| part.is_a("BasePart"))
                        .map(|part| part.referent()),
                );
                if let Some(handle) = descendant.find_first_child("Handle", false) {
                    tool_parts.push(handle.referent());
                }
            }
        }
        for part in model
            .descendants()
            .into_iter()
            .filter(|part| part.is_a("BasePart"))
        {
            if tool_parts.contains(&part.referent()) {
                continue;
            }
            dom.without_event_observer(|| {
                let _ = part.load_property("LocalTransparencyModifier", Variant::Float32(value));
            });
        }
    }
}

impl CameraSubject {
    /// A stable key for change detection.
    fn key(&self) -> u64 {
        match self {
            Self::LocalHumanoid { humanoid, .. } | Self::OtherHumanoid { humanoid, .. } => {
                humanoid.referent().get()
            }
            Self::Part(part) | Self::Model(part) | Self::Framed(part) => part.referent().get(),
        }
    }

    /// The subject pivot position and yaw.
    fn pivot(&self, dom: &Dom) -> Option<(Vector3, f32)> {
        match self {
            Self::LocalHumanoid { model, .. } | Self::OtherHumanoid { model, .. } => {
                let root = character::find_root(model)?;
                let cframe = cframe_property(&root, "CFrame")?;
                Some((cframe.position(), yaw_of(cframe)))
            }
            Self::Part(part) | Self::Framed(part) => {
                let cframe = cframe_property(part, "CFrame")?;
                Some((cframe.position(), yaw_of(cframe)))
            }
            Self::Model(model) => {
                let pivot = model_pivot(dom, model)?;
                Some((pivot.position(), yaw_of(pivot)))
            }
        }
    }

    /// The focus point and the local Humanoid when the subject is the local
    /// character.
    fn focus(&self, dom: &Dom) -> Option<(Vector3, Option<Instance>)> {
        match self {
            Self::LocalHumanoid { humanoid, model } | Self::OtherHumanoid { humanoid, model } => {
                let root = character::find_root(model)?;
                let root_cframe = cframe_property(&root, "CFrame").unwrap_or(CFrame::IDENTITY);
                let head_offset = if let Some(head) = character::find_part(model, "Head") {
                    head.get_property("CFrame")
                        .and_then(|value| match value {
                            Variant::CFrame(cframe) => {
                                Some(cframe.position() - root_cframe.position())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| Vector3::new(0.0, 1.5, 0.0))
                } else if model.find_first_child("Torso", false).is_some() {
                    Vector3::new(0.0, 1.5, 0.0)
                } else {
                    Vector3::new(0.0, 0.5 * size_property(&root).y, 0.0)
                };
                let camera_offset = match humanoid.get_property("CameraOffset") {
                    Some(Variant::Vector3(offset)) => offset,
                    _ => Vector3::ZERO,
                };
                let world_offset = root_cframe.vector_to_world_space(camera_offset);
                let focus = root_cframe.position() + head_offset + world_offset;
                let local = matches!(self, Self::LocalHumanoid { .. }).then(|| humanoid.clone());
                Some((focus, local))
            }
            Self::Part(part) | Self::Framed(part) => {
                let cframe = cframe_property(part, "CFrame")?;
                Some((cframe.position(), None))
            }
            Self::Model(model) => {
                let pivot = model_pivot(dom, model)?;
                Some((pivot.position(), None))
            }
        }
    }

    /// The head position used by the occlusion rules.
    fn head(&self, dom: &Dom) -> Option<Vector3> {
        match self {
            Self::LocalHumanoid { model, .. } | Self::OtherHumanoid { model, .. } => {
                let head = character::find_part(model, "Head")?;
                Some(cframe_property(&head, "CFrame")?.position())
            }
            Self::Part(part) | Self::Framed(part) => {
                Some(cframe_property(part, "CFrame")?.position())
            }
            Self::Model(model) => Some(model_pivot(dom, model)?.position()),
        }
    }

    /// Every part the camera ray must ignore.
    fn excluded_parts(&self, _dom: &Dom) -> Vec<rbx_variant::Ref> {
        let instance = match self {
            Self::LocalHumanoid { model, .. } | Self::OtherHumanoid { model, .. } => model,
            Self::Part(part) | Self::Model(part) | Self::Framed(part) => part,
        };
        let mut parts: Vec<rbx_variant::Ref> = instance
            .descendants()
            .into_iter()
            .filter(|part| part.is_a("BasePart"))
            .map(|part| part.referent())
            .collect();
        if instance.is_a("BasePart") {
            parts.push(instance.referent());
        }
        parts
    }
}

/// The `Model:GetPivot()` reading for the rigs this crate builds.
fn model_pivot(dom: &Dom, model: &Instance) -> Option<CFrame> {
    if let Some(Variant::Ref(Some(referent))) = model.get_property("PrimaryPart")
        && let Some(part) = dom.instance(referent)
        && let Some(cframe) = cframe_property(&part, "CFrame")
    {
        return Some(cframe);
    }
    model
        .descendants()
        .into_iter()
        .filter(|part| part.is_a("BasePart"))
        .find_map(|part| cframe_property(&part, "CFrame"))
}

fn yaw_of(cframe: CFrame) -> f32 {
    let look = cframe.look_vector();
    (-look.x).atan2(-look.z)
}

fn cframe_property(instance: &Instance, name: &str) -> Option<CFrame> {
    match instance.get_property(name) {
        Some(Variant::CFrame(cframe)) => Some(cframe),
        _ => None,
    }
}

fn size_property(instance: &Instance) -> Vector3 {
    match instance.get_property("Size") {
        Some(Variant::Vector3(size)) => size,
        _ => Vector3::new(2.0, 2.0, 1.0),
    }
}

fn enum_property(instance: &Instance, name: &str) -> Option<u32> {
    match instance.get_property(name) {
        Some(Variant::Enum(value)) => Some(value.0),
        _ => None,
    }
}

fn float_property(instance: &Instance, name: &str) -> Option<f32> {
    match instance.get_property(name) {
        Some(Variant::Float32(value)) => Some(value),
        Some(Variant::Float64(value)) => Some(value as f32),
        _ => None,
    }
}

fn transparency(part: &Instance) -> f32 {
    float_property(part, "Transparency")
        .or_else(|| float_property(part, "LocalTransparencyModifier"))
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom::ReflectionClasses;
    use rbx_variant::EnumValue;

    #[test]
    fn player_occlusion_mode_reads_dev_camera_occlusion_mode() {
        let dom = Dom::new(ReflectionClasses::default());
        let player = dom.create_for_load("Player").expect("Player loads");
        assert_eq!(player_occlusion_mode(&player), 0);
        assert_eq!(player.get_property("OcclusionMode"), None);
        player
            .set_property("DevCameraOcclusionMode", Variant::Enum(EnumValue(1)))
            .expect("DevCameraOcclusionMode is settable");
        assert_eq!(player_occlusion_mode(&player), 1);
    }
}
