//! Camera projection, field-of-view conversion and screen-space methods.
//!
//! The contract is `docs/spec/rendering.md` §3.3. The camera looks along its
//! `CFrame.LookVector` (local `-Z`) and a point is in front when its view-space
//! depth is positive. Projection uses the fullscreen pixel size; the
//! `WorldToViewportPoint` and `WorldToScreenPoint` results additionally
//! subtract the device and core GUI insets.

use rbx_math::{CFrame, Ray, Vector2, Vector3};

use crate::mesh::Bounds;
use crate::{finite_clamp, finite_or};

const DEFAULT_FIELD_OF_VIEW: f32 = 70.0;
const MIN_FIELD_OF_VIEW: f32 = 1.0;
const MAX_FIELD_OF_VIEW: f32 = 120.0;
const DEFAULT_ORTHOGRAPHIC_SIZE: f32 = 35.0;
const DEFAULT_NEAR_PLANE_Z: f32 = -0.5;

/// Which field-of-view measure `Camera.FieldOfView` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FieldOfViewMode {
    /// `FieldOfView` is the vertical angle and stays constant on resize.
    #[default]
    Vertical,
    /// `FieldOfView` is the diagonal angle.
    Diagonal,
    /// `FieldOfView` is the angle on the longer viewport axis.
    MaxAxis,
}

impl FieldOfViewMode {
    /// Maps the reflection enum value (`0`, `1`, `2`) to a mode.
    pub const fn from_enum_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Vertical),
            1 => Some(Self::Diagonal),
            2 => Some(Self::MaxAxis),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u8 {
        match self {
            Self::Vertical => 0,
            Self::Diagonal => 1,
            Self::MaxAxis => 2,
        }
    }
}

/// Which measure `Camera.OrthographicSize` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OrthographicMode {
    /// The size is the vertical extent.
    #[default]
    Vertical,
    /// The size is the horizontal extent.
    Horizontal,
    /// The size is the diagonal extent.
    Diagonal,
    /// The size is the extent on the longer viewport axis.
    MaxAxis,
}

impl OrthographicMode {
    /// Maps the reflection enum value (`0`..=`3`) to a mode.
    pub const fn from_enum_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Vertical),
            1 => Some(Self::Horizontal),
            2 => Some(Self::Diagonal),
            3 => Some(Self::MaxAxis),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u8 {
        match self {
            Self::Vertical => 0,
            Self::Horizontal => 1,
            Self::Diagonal => 2,
            Self::MaxAxis => 3,
        }
    }
}

/// Perspective or orthographic projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProjectionType {
    /// Projection divides by view-space depth.
    #[default]
    Perspective,
    /// Projection ignores depth.
    Orthographic,
}

impl ProjectionType {
    /// Maps the reflection enum value (`0`, `1`) to a projection type.
    pub const fn from_enum_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Perspective),
            1 => Some(Self::Orthographic),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u8 {
        match self {
            Self::Perspective => 0,
            Self::Orthographic => 1,
        }
    }
}

/// The eight `Camera.CameraType` modes.
///
/// The renderer only uses these as a description; the default camera
/// controller consumes them in a host-level task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CameraType {
    /// The camera does not move.
    #[default]
    Fixed,
    /// The camera keeps a fixed offset in the subject's local frame.
    Attach,
    /// The camera stays in place and looks at the subject.
    Watch,
    /// The camera keeps a fixed offset and rotation.
    Track,
    /// Like `Track`, but looks at the subject.
    Follow,
    /// The default player orbit camera.
    Custom,
    /// The controller does nothing; scripts set the camera.
    Scriptable,
    /// Horizontal orbit around the subject.
    Orbital,
}

impl CameraType {
    /// Maps the reflection enum value (`0`..=`7`) to a camera type.
    pub const fn from_enum_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Fixed),
            1 => Some(Self::Attach),
            2 => Some(Self::Watch),
            3 => Some(Self::Track),
            4 => Some(Self::Follow),
            5 => Some(Self::Custom),
            6 => Some(Self::Scriptable),
            7 => Some(Self::Orbital),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u8 {
        match self {
            Self::Fixed => 0,
            Self::Attach => 1,
            Self::Watch => 2,
            Self::Track => 3,
            Self::Follow => 4,
            Self::Custom => 5,
            Self::Scriptable => 6,
            Self::Orbital => 7,
        }
    }
}

/// Pixel insets on the four sides of a rectangle.
///
/// The projection methods only use `left` and `top`; the viewport and screen
/// sizes subtract the corresponding right and bottom values too.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    /// Inset from the left edge, in pixels.
    pub left: f32,
    /// Inset from the top edge, in pixels.
    pub top: f32,
    /// Inset from the right edge, in pixels.
    pub right: f32,
    /// Inset from the bottom edge, in pixels.
    pub bottom: f32,
}

impl Insets {
    /// No inset on any side.
    pub const ZERO: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };

    /// A left/top inset with zero right and bottom insets.
    pub const fn new(left: f32, top: f32) -> Self {
        Self {
            left,
            top,
            right: 0.0,
            bottom: 0.0,
        }
    }

    /// The same inset on all four sides.
    pub const fn uniform(value: f32) -> Self {
        Self {
            left: value,
            top: value,
            right: value,
            bottom: value,
        }
    }
}

/// The host viewport: fullscreen pixel size plus device-safe and GUI insets.
///
/// `docs/spec/rendering.md` §3.3.7 defines the three derived sizes:
/// `viewport_size` subtracts the device inset and `screen_size` subtracts the
/// device and core insets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Fullscreen render size in pixels. Projection uses this size.
    pub full_size: Vector2,
    /// Cutout/safe-area border.
    pub device_inset: Insets,
    /// Top-bar and core-UI border inside the device-safe area.
    pub core_inset: Insets,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            full_size: Vector2::new(1.0, 1.0),
            device_inset: Insets::ZERO,
            core_inset: Insets::ZERO,
        }
    }
}

impl Viewport {
    /// A viewport of the given fullscreen pixel size with zero insets.
    pub const fn new(full_size: Vector2) -> Self {
        Self {
            full_size,
            device_inset: Insets::ZERO,
            core_inset: Insets::ZERO,
        }
    }

    /// A viewport with explicit device-safe and core insets.
    pub const fn with_insets(full_size: Vector2, device_inset: Insets, core_inset: Insets) -> Self {
        Self {
            full_size,
            device_inset,
            core_inset,
        }
    }

    /// The device-safe area exposed as `Camera.ViewportSize`.
    pub fn viewport_size(self) -> Vector2 {
        Vector2::new(
            (self.full_size.x - self.device_inset.left - self.device_inset.right).max(0.0),
            (self.full_size.y - self.device_inset.top - self.device_inset.bottom).max(0.0),
        )
    }

    /// The area used by GUI absolute positions.
    pub fn screen_size(self) -> Vector2 {
        let viewport = self.viewport_size();
        Vector2::new(
            (viewport.x - self.core_inset.left - self.core_inset.right).max(0.0),
            (viewport.y - self.core_inset.top - self.core_inset.bottom).max(0.0),
        )
    }
}

/// A VR head transform in camera-local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadPose {
    /// Head rotation relative to the camera frame.
    pub rotation: CFrame,
    /// Head translation in studs, before `HeadScale`.
    pub position: Vector3,
}

/// Half-angle tangents of the current field of view, before `ViewStretch`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FovTangents {
    /// Tangent of half the vertical field of view.
    pub tan_v: f64,
    /// Tangent of half the horizontal field of view.
    pub tan_h: f64,
}

/// The resolved projection for one viewport.
///
/// Perspective cameras use the tangent fields and leave the half-extent
/// fields at zero; orthographic cameras do the reverse. `ViewStretch` is
/// already folded into `tan_h` and `half_w`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Projection {
    /// Whether the camera is orthographic.
    pub perspective: bool,
    /// Stretched horizontal half-angle tangent.
    pub tan_v: f64,
    /// Stretched vertical half-angle tangent.
    pub tan_h: f64,
    /// Stretched horizontal half extent in studs.
    pub half_w: f64,
    /// Vertical half extent in studs.
    pub half_h: f64,
    /// Fullscreen aspect ratio, `W / H`.
    pub aspect: f64,
}

/// A projected point in fullscreen, viewport or GUI coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedPoint {
    /// Horizontal coordinate in pixels.
    pub x: f32,
    /// Vertical coordinate in pixels, measured down.
    pub y: f32,
    /// View-space depth in studs.
    pub depth: f32,
    /// Whether the point is in front of the camera and inside the fullscreen
    /// rectangle, inclusive of the edges.
    pub on_screen: bool,
}

/// A `Camera` property set as seen by the renderer.
///
/// The fields are plain data so a host can copy them from the dom without
/// handing the renderer a live instance. All numeric limits are applied when
/// the value is used, not when it is stored; see [`Camera::field_of_view_value`]
/// and the other `*_value` accessors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Position and orientation, before the VR head offset.
    pub cframe: CFrame,
    /// Priority point for lighting and detail; only the position is read.
    pub focus: CFrame,
    /// Default-controller mode.
    pub camera_type: CameraType,
    /// Field-of-view magnitude in degrees for `field_of_view_mode`.
    pub field_of_view: f32,
    /// Which angle `field_of_view` names.
    pub field_of_view_mode: FieldOfViewMode,
    /// Perspective or orthographic.
    pub projection_type: ProjectionType,
    /// Extent in studs along the axis selected by `orthographic_mode`.
    pub orthographic_size: f32,
    /// Which extent `orthographic_size` names.
    pub orthographic_mode: OrthographicMode,
    /// Negative near distance; clipping happens at `depth < -near_plane_z`.
    pub near_plane_z: f32,
    /// Horizontal stretch factor for perspective cameras.
    pub view_stretch: f32,
    /// Whether a VR head transform is applied.
    pub head_locked: bool,
    /// Scale applied to the head translation.
    pub head_scale: f32,
    /// Most recent head transform from the host, if any.
    pub head_pose: Option<HeadPose>,
    /// Fullscreen size and GUI insets.
    pub viewport: Viewport,
    /// Whether the head rotation may tilt the horizon.
    pub vr_tilt_and_roll_enabled: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            cframe: CFrame::look_at(Vector3::new(0.0, 20.0, 20.0), Vector3::ZERO),
            focus: CFrame::new(0.0, 0.0, -5.0),
            camera_type: CameraType::Fixed,
            field_of_view: DEFAULT_FIELD_OF_VIEW,
            field_of_view_mode: FieldOfViewMode::Vertical,
            projection_type: ProjectionType::Perspective,
            orthographic_size: DEFAULT_ORTHOGRAPHIC_SIZE,
            orthographic_mode: OrthographicMode::Vertical,
            near_plane_z: DEFAULT_NEAR_PLANE_Z,
            view_stretch: 1.0,
            head_locked: true,
            head_scale: 1.0,
            head_pose: None,
            viewport: Viewport::default(),
            vr_tilt_and_roll_enabled: false,
        }
    }
}

impl Camera {
    /// A camera with the spec defaults and the given fullscreen viewport.
    pub fn with_viewport(full_size: Vector2) -> Self {
        Self {
            viewport: Viewport::new(full_size),
            ..Self::default()
        }
    }

    /// The stored field of view clamped to `[1, 120]`.
    pub fn field_of_view_value(self) -> f32 {
        finite_clamp(
            self.field_of_view,
            MIN_FIELD_OF_VIEW,
            MAX_FIELD_OF_VIEW,
            DEFAULT_FIELD_OF_VIEW,
        )
    }

    /// The stored `ViewStretch`, clamped to `[1, 2]`.
    pub fn view_stretch_value(self) -> f32 {
        finite_clamp(self.view_stretch, 1.0, 2.0, 1.0)
    }

    /// The stored orthographic size, with a positive lower bound.
    pub fn orthographic_size_value(self) -> f32 {
        finite_or(self.orthographic_size, DEFAULT_ORTHOGRAPHIC_SIZE).max(0.001)
    }

    /// The stored head scale.
    pub fn head_scale_value(self) -> f32 {
        finite_or(self.head_scale, 1.0)
    }

    /// The device-safe viewport size.
    pub fn viewport_size(self) -> Vector2 {
        self.viewport.viewport_size()
    }

    /// The GUI coordinate area size.
    pub fn screen_size(self) -> Vector2 {
        self.viewport.screen_size()
    }

    /// The fullscreen aspect ratio used by projection.
    pub fn aspect(self) -> f64 {
        let w = f64::from(self.viewport.full_size.x.max(0.001));
        let h = f64::from(self.viewport.full_size.y.max(0.001));
        w / h
    }

    /// The CFrame used for rendering, including the VR head offset.
    pub fn render_cframe(self) -> CFrame {
        if !self.head_locked {
            return self.cframe;
        }
        let Some(head) = self.head_pose else {
            return self.cframe;
        };
        let rotation = if self.vr_tilt_and_roll_enabled {
            head.rotation
        } else {
            // Keep yaw and pitch, remove roll by looking along the head's
            // forward vector with world up.
            CFrame::look_along_with_up(Vector3::ZERO, head.rotation.look_vector(), Vector3::Y_AXIS)
        };
        self.cframe * CFrame::from_position(head.position * self.head_scale_value()) * rotation
    }

    /// The camera position used for projection and ray origins.
    pub fn render_position(self) -> Vector3 {
        self.render_cframe().position()
    }

    /// The point the engine prioritises for shadow maps and light updates.
    pub fn focus_position(self) -> Vector3 {
        self.focus.position()
    }

    /// The current field-of-view half-angle tangents before `ViewStretch`.
    pub fn fov_tangents(self) -> FovTangents {
        let aspect = self.aspect();
        let half = (f64::from(self.field_of_view_value()) * 0.5).to_radians();
        let tangent = half.tan();
        let landscape = self.viewport.full_size.x >= self.viewport.full_size.y;
        let (tan_v, tan_h) = match self.field_of_view_mode {
            FieldOfViewMode::Vertical => (tangent, tangent * aspect),
            FieldOfViewMode::Diagonal => {
                let tan_v = tangent / (1.0 + aspect * aspect).sqrt();
                (tan_v, tan_v * aspect)
            }
            FieldOfViewMode::MaxAxis => {
                if landscape {
                    let tan_h = tangent;
                    (tan_h / aspect, tan_h)
                } else {
                    (tangent, tangent * aspect)
                }
            }
        };
        FovTangents { tan_v, tan_h }
    }

    /// The projection for the current viewport, with `ViewStretch` applied.
    pub fn projection(self) -> Projection {
        let tangents = self.fov_tangents();
        let aspect = self.aspect();
        let stretch = f64::from(self.view_stretch_value());
        let perspective = self.projection_type == ProjectionType::Perspective;
        if perspective {
            Projection {
                perspective,
                tan_v: tangents.tan_v,
                tan_h: tangents.tan_h * stretch,
                half_w: 0.0,
                half_h: 0.0,
                aspect,
            }
        } else {
            let half = f64::from(self.orthographic_size_value()) * 0.5;
            let landscape = self.viewport.full_size.x >= self.viewport.full_size.y;
            let (half_w, half_h) = match self.orthographic_mode {
                OrthographicMode::Vertical => (half * aspect, half),
                OrthographicMode::Horizontal => (half, half / aspect),
                OrthographicMode::Diagonal => (
                    half * aspect / (1.0 + aspect * aspect).sqrt(),
                    half / (1.0 + aspect * aspect).sqrt(),
                ),
                OrthographicMode::MaxAxis => {
                    if landscape {
                        (half, half / aspect)
                    } else {
                        (half * aspect, half)
                    }
                }
            };
            Projection {
                perspective,
                tan_v: 0.0,
                tan_h: 0.0,
                half_w: half_w * stretch,
                half_h,
                aspect,
            }
        }
    }

    /// The vertical field of view in degrees, ignoring `ViewStretch`.
    pub fn vertical_field_of_view(self) -> f64 {
        2.0 * self.fov_tangents().tan_v.atan().to_degrees()
    }

    /// The horizontal field of view in degrees, ignoring `ViewStretch`.
    pub fn horizontal_field_of_view(self) -> f64 {
        2.0 * self.fov_tangents().tan_h.atan().to_degrees()
    }

    /// The diagonal field of view in degrees.
    pub fn diagonal_field_of_view(self) -> f64 {
        let tangents = self.fov_tangents();
        2.0 * tangents.tan_v.hypot(tangents.tan_h).atan().to_degrees()
    }

    /// The field of view on the longer viewport axis, in degrees.
    pub fn max_axis_field_of_view(self) -> f64 {
        let tangents = self.fov_tangents();
        2.0 * tangents.tan_v.max(tangents.tan_h).atan().to_degrees()
    }

    /// Writes `FieldOfView`, clamped to `[1, 120]`.
    pub fn set_field_of_view(&mut self, degrees: f32) {
        self.field_of_view = if degrees.is_finite() {
            degrees.clamp(MIN_FIELD_OF_VIEW, MAX_FIELD_OF_VIEW)
        } else {
            DEFAULT_FIELD_OF_VIEW
        };
    }

    /// Writes `DiagonalFieldOfView`, preserving the active mode and clamping
    /// the stored `FieldOfView`.
    pub fn set_diagonal_field_of_view(&mut self, degrees: f32) {
        if !degrees.is_finite() {
            return;
        }
        let diagonal = f64::from(degrees);
        let aspect = self.aspect();
        let tangent = (diagonal * 0.5).to_radians().tan();
        let landscape = self.viewport.full_size.x >= self.viewport.full_size.y;
        let field = match self.field_of_view_mode {
            FieldOfViewMode::Vertical => {
                (2.0 * (tangent / (1.0 + aspect * aspect).sqrt()).atan()).to_degrees()
            }
            FieldOfViewMode::Diagonal => diagonal,
            FieldOfViewMode::MaxAxis => {
                let angle = if landscape {
                    2.0 * (tangent / (1.0 + 1.0 / (aspect * aspect)).sqrt()).atan()
                } else {
                    2.0 * (tangent * (1.0 + aspect * aspect).sqrt()).atan()
                };
                angle.to_degrees()
            }
        };
        self.set_field_of_view(field as f32);
    }

    /// Writes `MaxAxisFieldOfView`, preserving the active mode and clamping
    /// the stored `FieldOfView`.
    pub fn set_max_axis_field_of_view(&mut self, degrees: f32) {
        if !degrees.is_finite() {
            return;
        }
        let max_axis = f64::from(degrees);
        let aspect = self.aspect();
        let tangent = (max_axis * 0.5).to_radians().tan();
        let landscape = self.viewport.full_size.x >= self.viewport.full_size.y;
        let field = match self.field_of_view_mode {
            FieldOfViewMode::Vertical => {
                if landscape {
                    (2.0 * (tangent / aspect).atan()).to_degrees()
                } else {
                    max_axis
                }
            }
            FieldOfViewMode::Diagonal => {
                let angle = if landscape {
                    2.0 * (tangent * (1.0 + 1.0 / (aspect * aspect)).sqrt()).atan()
                } else {
                    2.0 * (tangent * (1.0 + aspect * aspect).sqrt()).atan()
                };
                angle.to_degrees()
            }
            FieldOfViewMode::MaxAxis => max_axis,
        };
        self.set_field_of_view(field as f32);
    }

    /// The world point in camera view space: `(x_v, y_v, z_v)` with `z_v` the
    /// positive forward depth.
    pub fn world_to_view_space(self, point: Vector3) -> Vector3 {
        let render = self.render_cframe();
        let offset = point - render.position();
        Vector3::new(
            offset.dot(render.right_vector()),
            offset.dot(render.up_vector()),
            offset.dot(render.look_vector()),
        )
    }

    fn project_fullscreen(self, point: Vector3) -> ProjectedPoint {
        let render = self.render_cframe();
        let offset = point - render.position();
        let view_x = f64::from(offset.dot(render.right_vector()));
        let view_y = f64::from(offset.dot(render.up_vector()));
        let depth = offset.dot(render.look_vector());
        let z = f64::from(depth);
        let width = f64::from(self.viewport.full_size.x.max(0.001));
        let height = f64::from(self.viewport.full_size.y.max(0.001));
        if z <= 0.0 {
            return ProjectedPoint {
                x: f32::NAN,
                y: f32::NAN,
                depth,
                on_screen: false,
            };
        }
        let projection = self.projection();
        let (x_ndc, y_ndc) = if projection.perspective {
            let tan_v = if projection.tan_v == 0.0 {
                1.0
            } else {
                projection.tan_v
            };
            let tan_h = if projection.tan_h == 0.0 {
                1.0
            } else {
                projection.tan_h
            };
            (view_x / z / tan_h, view_y / z / tan_v)
        } else {
            let half_w = if projection.half_w == 0.0 {
                1.0
            } else {
                projection.half_w
            };
            let half_h = if projection.half_h == 0.0 {
                1.0
            } else {
                projection.half_h
            };
            (view_x / half_w, view_y / half_h)
        };
        let x = (x_ndc + 1.0) * 0.5 * width;
        let y = (1.0 - y_ndc) * 0.5 * height;
        let on_screen = depth > 0.0 && (0.0..=width).contains(&x) && (0.0..=height).contains(&y);
        ProjectedPoint {
            x: x as f32,
            y: y as f32,
            depth,
            on_screen,
        }
    }

    fn project_inset(self, point: Vector3, core: bool) -> ProjectedPoint {
        let fullscreen = self.project_fullscreen(point);
        if fullscreen.x.is_nan() || fullscreen.y.is_nan() {
            return fullscreen;
        }
        let device = self.viewport.device_inset;
        let gui = self.viewport.core_inset;
        let x = fullscreen.x
            - finite_or(device.left, 0.0)
            - if core { finite_or(gui.left, 0.0) } else { 0.0 };
        let y = fullscreen.y
            - finite_or(device.top, 0.0)
            - if core { finite_or(gui.top, 0.0) } else { 0.0 };
        ProjectedPoint {
            x,
            y,
            depth: fullscreen.depth,
            on_screen: fullscreen.on_screen,
        }
    }

    /// `Camera:WorldToViewportPoint` in device-safe viewport pixels.
    pub fn world_to_viewport_point(self, point: Vector3) -> ProjectedPoint {
        self.project_inset(point, false)
    }

    /// `Camera:WorldToScreenPoint` in GUI coordinates.
    pub fn world_to_screen_point(self, point: Vector3) -> ProjectedPoint {
        self.project_inset(point, true)
    }

    fn ray_at_fullscreen(self, x: f32, y: f32, depth: f32) -> Ray {
        let width = f64::from(self.viewport.full_size.x.max(0.001));
        let height = f64::from(self.viewport.full_size.y.max(0.001));
        let x_ndc = 2.0 * f64::from(x) / width - 1.0;
        let y_ndc = 1.0 - 2.0 * f64::from(y) / height;
        let projection = self.projection();
        let render = self.render_cframe();
        let forward = render.look_vector();
        let right = render.right_vector();
        let up = render.up_vector();
        if projection.perspective {
            let direction = right * (x_ndc * projection.tan_h) as f32
                + up * (y_ndc * projection.tan_v) as f32
                + forward;
            let direction = direction.unit();
            Ray::new(render.position() + direction * depth, direction)
        } else {
            let origin = render.position()
                + right * (x_ndc * projection.half_w) as f32
                + up * (y_ndc * projection.half_h) as f32
                + forward * depth;
            Ray::new(origin, forward)
        }
    }

    /// `Camera:ViewportPointToRay`; `(x, y)` are in device-safe viewport
    /// pixels and `depth` is the distance along the ray to its origin.
    pub fn viewport_point_to_ray(self, x: f32, y: f32, depth: f32) -> Ray {
        let device = self.viewport.device_inset;
        self.ray_at_fullscreen(
            x + finite_or(device.left, 0.0),
            y + finite_or(device.top, 0.0),
            depth,
        )
    }

    /// `Camera:ScreenPointToRay`; `(x, y)` are in GUI coordinates.
    ///
    /// The core inset is removed, matching the prose "therefore subtracts the
    /// core inset first" and vector V3 of the spec.
    pub fn screen_point_to_ray(self, x: f32, y: f32, depth: f32) -> Ray {
        let device = self.viewport.device_inset;
        let gui = self.viewport.core_inset;
        self.ray_at_fullscreen(
            x + finite_or(device.left, 0.0) - finite_or(gui.left, 0.0),
            y + finite_or(device.top, 0.0) - finite_or(gui.top, 0.0),
            depth,
        )
    }

    /// Whether an axis-aligned world box can intersect the view frustum.
    ///
    /// The test is conservative: the box is culled only when all eight
    /// corners lie on the outside of one frustum plane. A box that encloses
    /// the frustum is therefore kept.
    pub fn bounds_visible(self, bounds: Bounds) -> bool {
        let corners = bounds.corners();
        let view: [Vector3; 8] = corners.map(|point| self.world_to_view_space(point));
        let near = -finite_or(self.near_plane_z, DEFAULT_NEAR_PLANE_Z);
        if view.iter().all(|point| point.z < near) {
            return false;
        }
        let projection = self.projection();
        if projection.perspective {
            let tan_v = projection.tan_v as f32;
            let tan_h = projection.tan_h as f32;
            let planes: [&dyn Fn(Vector3) -> f32; 4] = [
                &|p| p.x + p.z * tan_h,
                &|p| -p.x + p.z * tan_h,
                &|p| p.y + p.z * tan_v,
                &|p| -p.y + p.z * tan_v,
            ];
            for plane in planes {
                if view.iter().all(|point| plane(*point) < 0.0) {
                    return false;
                }
            }
        } else {
            let half_w = projection.half_w as f32;
            let half_h = projection.half_h as f32;
            if view.iter().all(|p| p.x + half_w < 0.0)
                || view.iter().all(|p| -p.x + half_w < 0.0)
                || view.iter().all(|p| p.y + half_h < 0.0)
                || view.iter().all(|p| -p.y + half_h < 0.0)
            {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Camera, FieldOfViewMode, Viewport};
    use rbx_math::Vector2;

    #[test]
    fn fov_limits_are_applied_on_read() {
        let mut camera = Camera::with_viewport(Vector2::new(800.0, 600.0));
        camera.field_of_view = 0.0;
        assert!((camera.field_of_view_value() - 1.0).abs() <= f32::EPSILON);
        camera.field_of_view = 200.0;
        assert!((camera.field_of_view_value() - 120.0).abs() <= f32::EPSILON);
    }

    #[test]
    fn default_viewport_is_one_pixel_with_zero_insets() {
        let camera = Camera::default();
        assert_eq!(camera.viewport, Viewport::default());
        assert_eq!(camera.viewport.viewport_size(), Vector2::new(1.0, 1.0));
    }

    #[test]
    fn camera_type_round_trips_enum_values() {
        for value in 0_u8..=7 {
            let kind = super::CameraType::from_enum_value(value).unwrap();
            assert_eq!(kind.enum_value(), value);
        }
        assert!(super::CameraType::from_enum_value(8).is_none());
        assert_eq!(FieldOfViewMode::from_enum_value(2).unwrap().enum_value(), 2);
    }
}
