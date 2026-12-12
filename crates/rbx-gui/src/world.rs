//! World-space GUI placement: `SurfaceGui` face mapping and `BillboardGui`
//! projection.
//!
//! The observable contract is `docs/spec/world-gui.md`; `docs/spec/gui-layout.md`
//! section 3.2 owns the canvas sizing rules these types carry. The module is
//! plain math over [`rbx_math`] values so the layout crate stays independent of
//! the renderer and the instance tree.

use rbx_math::{CFrame, NormalId, Ray, UDim2, Vector2, Vector3};

const MIN_TANGENT: f32 = 1.0e-6;
const MIN_EXTENT: f32 = 0.001;
const FACE_EPSILON: f32 = 1.0e-4;

/// A perspective or orthographic camera used to place world-space GUI canvases.
///
/// `cframe` is the camera's render frame: it looks along local `-Z`, local
/// `+X` is right and local `+Y` is up, matching `Camera.CFrame` and
/// `docs/spec/rendering.md` section 3.3. `viewport` is the fullscreen logical
/// GUI size, so a projected point is in the same coordinates as a `ScreenGui`
/// pointer after the top-left inset is added back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldCamera {
    /// Camera position and orientation.
    pub cframe: CFrame,
    /// Fullscreen logical viewport size.
    pub viewport: Vector2,
    /// Tangent of half the vertical field of view, after `ViewStretch`.
    pub tan_half_vertical: f32,
    /// Tangent of half the horizontal field of view, after `ViewStretch`.
    pub tan_half_horizontal: f32,
    /// Whether the projection divides by view depth.
    pub perspective: bool,
    /// Vertical half extent in studs for an orthographic projection.
    pub half_vertical: f32,
    /// Horizontal half extent in studs for an orthographic projection.
    pub half_horizontal: f32,
}

/// One projected world point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedGuiPoint {
    /// Fullscreen logical pixel position, measured down from the top-left.
    pub position: Vector2,
    /// Positive view-space depth in studs.
    pub depth: f32,
}

impl WorldCamera {
    /// Builds a perspective camera.
    pub fn perspective(
        cframe: CFrame,
        viewport: Vector2,
        tan_half_v: f32,
        tan_half_h: f32,
    ) -> Self {
        Self {
            cframe,
            viewport: sanitize_viewport(viewport),
            tan_half_vertical: finite_positive(tan_half_v),
            tan_half_horizontal: finite_positive(tan_half_h),
            perspective: true,
            half_vertical: 0.0,
            half_horizontal: 0.0,
        }
    }

    /// Builds an orthographic camera.
    pub fn orthographic(cframe: CFrame, viewport: Vector2, half_v: f32, half_h: f32) -> Self {
        Self {
            cframe,
            viewport: sanitize_viewport(viewport),
            tan_half_vertical: 0.0,
            tan_half_horizontal: 0.0,
            perspective: false,
            half_vertical: finite_positive(half_v),
            half_horizontal: finite_positive(half_h),
        }
    }

    /// The camera position in world space.
    pub fn position(self) -> Vector3 {
        self.cframe.position()
    }

    /// Converts a camera distance into logical pixels per stud.
    ///
    /// This is the canonical perspective conversion of
    /// `docs/spec/gui-layout.md` section 3.2.2. An orthographic camera has no
    /// perspective divide, so it uses a constant conversion from the vertical
    /// extent. A non-positive or non-finite distance returns `0`.
    pub fn pixels_per_stud(self, distance: f32) -> f32 {
        if !self.perspective {
            return self.viewport.y / (2.0 * self.half_vertical.max(MIN_EXTENT));
        }
        if !distance.is_finite() || distance <= 0.0 {
            return 0.0;
        }
        self.viewport.y / (2.0 * distance * self.tan_half_vertical)
    }

    /// Projects a world point to fullscreen logical pixels.
    ///
    /// Returns `None` for a point at or behind the camera plane, where no
    /// finite screen position exists.
    pub fn project(self, point: Vector3) -> Option<ProjectedGuiPoint> {
        let offset = point - self.position();
        let view = Vector3::new(
            offset.dot(self.cframe.right_vector()),
            offset.dot(self.cframe.up_vector()),
            offset.dot(self.cframe.look_vector()),
        );
        if view.z <= MIN_EXTENT {
            return None;
        }
        let (ndc_x, ndc_y) = if self.perspective {
            (
                view.x / (view.z * self.tan_half_horizontal),
                view.y / (view.z * self.tan_half_vertical),
            )
        } else {
            (view.x / self.half_horizontal, view.y / self.half_vertical)
        };
        Some(ProjectedGuiPoint {
            position: Vector2::new(
                (ndc_x * 0.5 + 0.5) * self.viewport.x,
                (0.5 - ndc_y * 0.5) * self.viewport.y,
            ),
            depth: view.z,
        })
    }

    /// The world-space ray through a fullscreen logical pixel.
    ///
    /// The ray's direction has length one. A point on the top-left pixel edge
    /// maps to the same direction the renderer's projection uses for that
    /// pixel, so a `SurfaceGui` raycast and the rendered image agree.
    pub fn ray(self, point: Vector2) -> Ray {
        let ndc_x = point.x / self.viewport.x * 2.0 - 1.0;
        let ndc_y = 1.0 - point.y / self.viewport.y * 2.0;
        let right = self.cframe.right_vector();
        let up = self.cframe.up_vector();
        let forward = self.cframe.look_vector();
        if self.perspective {
            let direction = right * (ndc_x * self.tan_half_horizontal)
                + up * (ndc_y * self.tan_half_vertical)
                + forward;
            Ray::new(self.position(), direction.unit())
        } else {
            let origin = self.position()
                + right * (ndc_x * self.half_horizontal)
                + up * (ndc_y * self.half_vertical);
            Ray::new(origin, forward)
        }
    }
}

/// A face rectangle in part-local coordinates.
///
/// The basis matches the `Decal` basis of `docs/spec/rendering.md` section
/// 3.7.1: `+u` runs to the canvas's right and `+v` runs down, chosen so the
/// canvas is not mirrored when viewed from outside the face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceFace {
    /// Part-local position of the canvas's top-left corner.
    pub corner: Vector3,
    /// Part-local unit direction of increasing canvas X.
    pub u_axis: Vector3,
    /// Part-local unit direction of increasing canvas Y.
    pub v_axis: Vector3,
    /// Part-local outward face normal.
    pub normal: Vector3,
    /// Face width in studs.
    pub u_size: f32,
    /// Face height in studs.
    pub v_size: f32,
}

/// The canonical face rectangle of a box part.
pub fn surface_face(face: NormalId, part_size: Vector3) -> SurfaceFace {
    let half = Vector3::new(
        finite_size(part_size.x) * 0.5,
        finite_size(part_size.y) * 0.5,
        finite_size(part_size.z) * 0.5,
    );
    let (corner, u_axis, v_axis, u_size, v_size) = match face {
        NormalId::Front => (
            Vector3::new(half.x, half.y, -half.z),
            Vector3::new(-1.0, 0.0, 0.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.x * 2.0,
            half.y * 2.0,
        ),
        NormalId::Back => (
            Vector3::new(-half.x, half.y, half.z),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.x * 2.0,
            half.y * 2.0,
        ),
        NormalId::Right => (
            Vector3::new(half.x, half.y, -half.z),
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.z * 2.0,
            half.y * 2.0,
        ),
        NormalId::Left => (
            Vector3::new(-half.x, half.y, half.z),
            Vector3::new(0.0, 0.0, -1.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.z * 2.0,
            half.y * 2.0,
        ),
        NormalId::Top => (
            Vector3::new(-half.x, half.y, -half.z),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
            half.x * 2.0,
            half.z * 2.0,
        ),
        NormalId::Bottom => (
            Vector3::new(-half.x, -half.y, half.z),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, -1.0),
            half.x * 2.0,
            half.z * 2.0,
        ),
    };
    SurfaceFace {
        corner,
        u_axis,
        v_axis,
        normal: face_normal(face),
        u_size,
        v_size,
    }
}

/// The part-local outward normal of a face.
pub const fn face_normal(face: NormalId) -> Vector3 {
    match face {
        NormalId::Right => Vector3::new(1.0, 0.0, 0.0),
        NormalId::Top => Vector3::new(0.0, 1.0, 0.0),
        NormalId::Back => Vector3::new(0.0, 0.0, 1.0),
        NormalId::Left => Vector3::new(-1.0, 0.0, 0.0),
        NormalId::Bottom => Vector3::new(0.0, -1.0, 0.0),
        NormalId::Front => Vector3::new(0.0, 0.0, -1.0),
    }
}

/// The placement of one `SurfaceGui` layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfacePlacement {
    /// World frame of the adorned `BasePart`.
    pub cframe: CFrame,
    /// The adorned face.
    pub face: NormalId,
    /// The adorned part's size in studs.
    pub part_size: Vector3,
    /// The logical canvas size in pixels.
    pub canvas_size: Vector2,
    /// Outward offset of the canvas plane in studs.
    pub z_offset: f32,
    /// Whether the layer can receive input.
    pub active: bool,
    /// Whether the canvas ignores scene depth.
    pub always_on_top: bool,
    /// Canvas colour multiplier.
    pub brightness: f32,
    /// Blend towards the world light factor.
    pub light_influence: f32,
    /// Maximum camera distance, or a non-positive value for no limit.
    pub max_distance: f32,
}

/// One `SurfaceGui` ray hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    /// World-space hit point.
    pub world: Vector3,
    /// Canvas-relative logical pixel position.
    pub canvas: Vector2,
    /// Distance from the ray origin in studs.
    pub depth: f32,
}

impl SurfacePlacement {
    /// The decorated face basis.
    pub fn face_basis(&self) -> SurfaceFace {
        surface_face(self.face, self.part_size)
    }

    /// The face plane origin in world space, including `ZOffset`.
    pub fn plane_origin(&self) -> Vector3 {
        let basis = self.face_basis();
        let origin = basis.corner + basis.normal * finite_or_zero(self.z_offset);
        self.cframe * origin
    }

    /// The face plane normal in world space.
    pub fn plane_normal(&self) -> Vector3 {
        self.cframe.vector_to_world_space(face_normal(self.face))
    }

    /// The four world-space canvas corners, in top-left, top-right,
    /// bottom-right, bottom-left order.
    pub fn world_corners(&self) -> [Vector3; 4] {
        let basis = self.face_basis();
        let origin = basis.corner + basis.normal * finite_or_zero(self.z_offset);
        let u = basis.u_axis * basis.u_size;
        let v = basis.v_axis * basis.v_size;
        [
            self.cframe * origin,
            self.cframe * (origin + u),
            self.cframe * (origin + u + v),
            self.cframe * (origin + v),
        ]
    }

    /// Maps face coordinates in studs to canvas pixels.
    ///
    /// The mapping is anisotropic in `FixedSize` mode and isotropic in
    /// `PixelsPerStud` mode because the layer's canvas size already carries the
    /// chosen sizing mode.
    pub fn canvas_point(&self, u_studs: f32, v_studs: f32) -> Vector2 {
        let basis = self.face_basis();
        Vector2::new(
            u_studs / basis.u_size.max(MIN_EXTENT) * self.canvas_size.x,
            v_studs / basis.v_size.max(MIN_EXTENT) * self.canvas_size.y,
        )
    }

    /// Intersects a world ray with the canvas plane.
    ///
    /// Only front-facing hits inside the face rectangle are returned. The hit
    /// is the same surface a `SurfaceGui` is drawn on, so a pointer over the
    /// canvas maps to the canvas pixel under it.
    pub fn ray_hit(&self, ray: Ray) -> Option<SurfaceHit> {
        if self.canvas_size.x <= 0.0 || self.canvas_size.y <= 0.0 {
            return None;
        }
        let normal = self.plane_normal();
        let denominator = ray.direction.dot(normal);
        if denominator >= -FACE_EPSILON {
            return None;
        }
        let origin = self.plane_origin();
        let depth = (origin - ray.origin).dot(normal) / denominator;
        if !depth.is_finite() || depth <= 0.0 {
            return None;
        }
        let world = ray.origin + ray.direction * depth;
        if self.max_distance > 0.0 && depth > self.max_distance {
            return None;
        }
        let local = self.cframe.inverse() * world;
        let basis = self.face_basis();
        let offset = local - basis.corner;
        let u = offset.dot(basis.u_axis);
        let v = offset.dot(basis.v_axis);
        if u < -FACE_EPSILON
            || v < -FACE_EPSILON
            || u > basis.u_size + FACE_EPSILON
            || v > basis.v_size + FACE_EPSILON
        {
            return None;
        }
        Some(SurfaceHit {
            world,
            canvas: self.canvas_point(u.clamp(0.0, basis.u_size), v.clamp(0.0, basis.v_size)),
            depth,
        })
    }
}

/// The placement of one `BillboardGui` layer.
///
/// The anchor already includes `StudsOffset`, `StudsOffsetWorldSpace`,
/// `ExtentsOffset` and `ExtentsOffsetWorldSpace`; the canvas is camera-facing
/// and centred according to [`Self::anchor_point`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BillboardPlacement {
    /// World-space anchor the canvas is positioned around.
    pub anchor: Vector3,
    /// Scale in studs and offset in logical pixels.
    pub size: UDim2,
    /// Size-relative anchor offset.
    pub size_offset: Vector2,
    /// Pixels-per-stud used to resolve the layer's logical canvas size.
    pub pixels_per_stud: f32,
    /// Whether the layer can receive input.
    pub active: bool,
    /// Whether the canvas ignores scene depth.
    pub always_on_top: bool,
    /// Canvas colour multiplier.
    pub brightness: f32,
    /// Blend towards the world light factor.
    pub light_influence: f32,
    /// Maximum camera distance, or a non-positive value for no limit.
    pub max_distance: f32,
    /// Lower clamp applied to `CurrentDistance`; non-positive disables it.
    pub distance_lower_limit: f32,
    /// Upper clamp applied to `CurrentDistance`; non-positive disables it.
    pub distance_upper_limit: f32,
    /// Rounding step for `CurrentDistance`; non-positive disables it.
    pub distance_step: f32,
}

/// One projected billboard rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BillboardRect {
    /// Screen top-left in fullscreen logical pixels.
    pub top_left: Vector2,
    /// Canvas size in logical pixels.
    pub size: Vector2,
    /// Euclidean camera distance to the anchor in studs.
    pub distance: f32,
    /// Positive view-space depth of the anchor in studs.
    pub depth: f32,
}

impl BillboardPlacement {
    /// The canonical anchor point derived from `SizeOffset`.
    pub fn anchor_point(&self) -> Vector2 {
        Vector2::new(0.5 - self.size_offset.x, 0.5 + self.size_offset.y)
    }

    /// The canvas size in logical pixels from the stored conversion.
    pub fn canvas_size(&self) -> Vector2 {
        Vector2::new(
            self.size.x.offset as f32 + self.size.x.scale * self.pixels_per_stud,
            self.size.y.offset as f32 + self.size.y.scale * self.pixels_per_stud,
        )
    }

    /// The canvas size at a camera, resolving the perspective conversion from
    /// the current anchor distance.
    pub fn canvas_size_at(&self, camera: WorldCamera) -> Vector2 {
        let pps = self.pixels_per_stud_at(camera);
        Vector2::new(
            self.size.x.offset as f32 + self.size.x.scale * pps,
            self.size.y.offset as f32 + self.size.y.scale * pps,
        )
    }

    /// Pixels per stud at the billboard's current distance.
    pub fn pixels_per_stud_at(&self, camera: WorldCamera) -> f32 {
        camera.pixels_per_stud(self.distance_to(camera))
    }

    /// Euclidean distance from the camera to the anchor in studs.
    pub fn distance_to(&self, camera: WorldCamera) -> f32 {
        (self.anchor - camera.position()).magnitude()
    }

    /// `CurrentDistance`: the camera distance rounded to `DistanceStep` and
    /// clamped by the lower and upper limits when they are positive.
    pub fn current_distance(&self, camera: WorldCamera) -> f32 {
        let distance = self.distance_to(camera);
        let rounded = if self.distance_step > 0.0 && distance.is_finite() {
            (distance / self.distance_step).round() * self.distance_step
        } else {
            distance
        };
        let mut value = rounded;
        if self.distance_lower_limit > 0.0 {
            value = value.max(self.distance_lower_limit);
        }
        if self.distance_upper_limit > 0.0 {
            value = value.min(self.distance_upper_limit);
        }
        value
    }

    /// Whether the canvas is within `MaxDistance` and has a positive size.
    pub fn is_visible(&self, camera: WorldCamera) -> bool {
        let distance = self.distance_to(camera);
        let size = self.canvas_size_at(camera);
        size.x > 0.0
            && size.y > 0.0
            && distance.is_finite()
            && (self.max_distance <= 0.0 || distance <= self.max_distance)
    }

    /// Projects the canvas rectangle to fullscreen logical pixels.
    pub fn projected_rect(&self, camera: WorldCamera) -> Option<BillboardRect> {
        if !self.is_visible(camera) {
            return None;
        }
        let anchor = camera.project(self.anchor)?;
        let size = self.canvas_size_at(camera);
        let anchor_point = self.anchor_point();
        Some(BillboardRect {
            top_left: anchor.position - anchor_point * size,
            size,
            distance: self.distance_to(camera),
            depth: anchor.depth,
        })
    }

    /// Maps a fullscreen logical pixel to canvas coordinates.
    pub fn screen_to_canvas(&self, camera: WorldCamera, point: Vector2) -> Option<Vector2> {
        let rect = self.projected_rect(camera)?;
        let local = point - rect.top_left;
        if local.x < 0.0 || local.y < 0.0 || local.x > rect.size.x || local.y > rect.size.y {
            return None;
        }
        Some(local)
    }

    /// The four camera-facing world-space corners, in top-left, top-right,
    /// bottom-right, bottom-left order.
    ///
    /// The quad is sized at the anchor distance, so the projected canvas
    /// matches [`Self::projected_rect`] at the anchor.
    pub fn world_corners(&self, camera: WorldCamera) -> Option<[Vector3; 4]> {
        if !self.is_visible(camera) {
            return None;
        }
        let pps = self.pixels_per_stud_at(camera);
        if pps <= 0.0 {
            return None;
        }
        let size = self.canvas_size_at(camera) / pps;
        let anchor_point = self.anchor_point();
        let right = camera.cframe.right_vector();
        let up = camera.cframe.up_vector();
        let top_left =
            self.anchor - right * (anchor_point.x * size.x) + up * (anchor_point.y * size.y);
        let top_right = top_left + right * size.x;
        Some([
            top_left,
            top_right,
            top_right - up * size.y,
            top_left - up * size.y,
        ])
    }
}

/// One `SurfaceGui` hit found by a pointer ray.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfacePointerHit {
    /// The layer index in [`crate::layout::GuiLayout::layers`].
    pub layer: usize,
    /// Canvas-relative position in logical pixels.
    pub point: Vector2,
    /// Distance from the camera in studs.
    pub depth: f32,
}

/// The world-space placement of a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayerWorld {
    /// A `ScreenGui`; its canvas is in screen space.
    Screen,
    /// A `SurfaceGui`.
    Surface(SurfacePlacement),
    /// A `BillboardGui`.
    Billboard(BillboardPlacement),
}

fn finite_size(value: f32) -> f32 {
    if value.is_finite() {
        value.max(MIN_EXTENT)
    } else {
        MIN_EXTENT
    }
}

fn finite_positive(value: f32) -> f32 {
    if value.is_finite() && value > MIN_TANGENT {
        value
    } else {
        MIN_TANGENT
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn sanitize_viewport(viewport: Vector2) -> Vector2 {
    Vector2::new(
        if viewport.x.is_finite() {
            viewport.x.max(1.0)
        } else {
            1.0
        },
        if viewport.y.is_finite() {
            viewport.y.max(1.0)
        } else {
            1.0
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn camera() -> WorldCamera {
        // Looking down -Z from (0, 0, 10); a 90-degree vertical and horizontal
        // field of view over a 1000x1000 viewport gives 500 px per stud at a
        // distance of 1 and 100 px per stud at a distance of 5.
        WorldCamera::perspective(
            CFrame::new(0.0, 0.0, 10.0),
            Vector2::new(1000.0, 1000.0),
            1.0,
            1.0,
        )
    }

    fn billboard(size: UDim2) -> BillboardPlacement {
        BillboardPlacement {
            anchor: Vector3::new(0.0, 0.0, 0.0),
            size,
            size_offset: Vector2::ZERO,
            pixels_per_stud: 100.0,
            active: true,
            always_on_top: false,
            brightness: 1.0,
            light_influence: 0.0,
            max_distance: f32::INFINITY,
            distance_lower_limit: 0.0,
            distance_upper_limit: -1.0,
            distance_step: 0.0,
        }
    }

    #[test]
    fn projection_matches_the_documented_perspective_conversion() {
        let camera = camera();
        let point = camera.project(Vector3::ZERO).expect("in front");
        assert_eq!(point.position, Vector2::new(500.0, 500.0));
        assert!((point.depth - 10.0).abs() < 1e-5);
        assert!((camera.pixels_per_stud(10.0) - 50.0).abs() < 1e-4);
        // A point one stud to the right and one stud up is one tenth of the
        // half-viewport right and up: (550, 450).
        let offset = camera
            .project(Vector3::new(1.0, 1.0, 0.0))
            .expect("in front");
        assert!((offset.position.x - 550.0).abs() < 1e-3);
        assert!((offset.position.y - 450.0).abs() < 1e-3);
        assert!(camera.project(Vector3::new(0.0, 0.0, 20.0)).is_none());
    }

    #[test]
    fn a_ray_through_screen_centre_hits_the_anchor() {
        let camera = camera();
        let ray = camera.ray(Vector2::new(500.0, 500.0));
        assert_eq!(ray.origin, Vector3::new(0.0, 0.0, 10.0));
        assert!((ray.direction - Vector3::new(0.0, 0.0, -1.0)).magnitude() < 1e-6);
        let corner = camera.ray(Vector2::new(0.0, 0.0));
        let unit = 1.0 / 3.0_f32.sqrt();
        assert!((corner.direction.x + unit).abs() < 1e-6);
        assert!((corner.direction.y - unit).abs() < 1e-6);
        assert!((corner.direction.z + unit).abs() < 1e-6);
    }

    #[test]
    fn surface_faces_follow_the_canonical_decal_basis() {
        let size = Vector3::new(10.0, 4.0, 2.0);
        let front = surface_face(NormalId::Front, size);
        assert_eq!(front.corner, Vector3::new(5.0, 2.0, -1.0));
        assert_eq!(front.u_axis, Vector3::new(-1.0, 0.0, 0.0));
        assert_eq!(front.v_axis, Vector3::new(0.0, -1.0, 0.0));
        assert_eq!((front.u_size, front.v_size), (10.0, 4.0));
        assert_eq!(front.normal, Vector3::new(0.0, 0.0, -1.0));

        let top = surface_face(NormalId::Top, size);
        assert_eq!((top.u_size, top.v_size), (10.0, 2.0));
        let right = surface_face(NormalId::Right, size);
        assert_eq!((right.u_size, right.v_size), (2.0, 4.0));
        // Canvas (0, 0) is the corner and the canvas centre is the face centre.
        let placement = SurfacePlacement {
            cframe: CFrame::IDENTITY,
            face: NormalId::Front,
            part_size: size,
            canvas_size: Vector2::new(500.0, 200.0),
            z_offset: 0.0,
            active: true,
            always_on_top: false,
            brightness: 1.0,
            light_influence: 0.0,
            max_distance: 0.0,
        };
        assert_eq!(placement.canvas_point(0.0, 0.0), Vector2::ZERO);
        assert_eq!(placement.canvas_point(5.0, 2.0), Vector2::new(250.0, 100.0));
        let corners = placement.world_corners();
        assert_eq!(corners[0], Vector3::new(5.0, 2.0, -1.0));
        assert_eq!(corners[2], Vector3::new(-5.0, -2.0, -1.0));
    }

    #[test]
    fn a_surface_ray_hit_maps_to_canvas_pixels() {
        let placement = SurfacePlacement {
            cframe: CFrame::IDENTITY,
            face: NormalId::Front,
            part_size: Vector3::new(10.0, 4.0, 2.0),
            canvas_size: Vector2::new(800.0, 600.0),
            z_offset: 0.0,
            active: true,
            always_on_top: false,
            brightness: 1.0,
            light_influence: 0.0,
            max_distance: 0.0,
        };
        // The front face is the plane z = -1 and its outward normal is -Z, so
        // the camera observes it from the -Z side.
        let centre = placement
            .ray_hit(Ray::new(
                Vector3::new(0.0, 0.0, -10.0),
                Vector3::new(0.0, 0.0, 1.0),
            ))
            .expect("centre hit");
        assert!((centre.canvas.x - 400.0).abs() < 1e-3);
        assert!((centre.canvas.y - 300.0).abs() < 1e-3);
        assert!((centre.depth - 9.0).abs() < 1e-3);
        // The front face's +u runs along -X, so x = -2.5 is 7.5 studs from
        // the canvas's left edge: u = 7.5, v = 1.
        let target = Vector3::new(-2.5, 1.0, -1.0);
        let direction = (target - Vector3::new(0.0, 0.0, -10.0)).unit();
        let hit = placement
            .ray_hit(Ray::new(Vector3::new(0.0, 0.0, -10.0), direction))
            .expect("off-centre hit");
        assert!((hit.canvas.x - 600.0).abs() < 1e-3);
        assert!((hit.canvas.y - 150.0).abs() < 1e-3);
        // A ray approaching the front face from its inside misses, and a ray
        // outside the rectangle misses.
        assert!(
            placement
                .ray_hit(Ray::new(
                    Vector3::new(0.0, 0.0, 10.0),
                    Vector3::new(0.0, 0.0, -1.0)
                ))
                .is_none()
        );
        let outside = Ray::new(
            Vector3::new(20.0, 20.0, -10.0),
            (Vector3::new(20.0, 20.0, -1.0) - Vector3::new(20.0, 20.0, -10.0)).unit(),
        );
        assert!(placement.ray_hit(outside).is_none());
    }

    #[test]
    fn a_surface_z_offset_moves_the_canvas_off_the_face() {
        let placement = SurfacePlacement {
            cframe: CFrame::new(0.0, 0.0, 0.0),
            face: NormalId::Front,
            part_size: Vector3::new(2.0, 2.0, 2.0),
            canvas_size: Vector2::new(100.0, 100.0),
            z_offset: 0.25,
            active: true,
            always_on_top: false,
            brightness: 1.0,
            light_influence: 0.0,
            max_distance: 0.0,
        };
        // Front normal is -Z, so a positive ZOffset moves the plane to z=-1.25.
        assert!((placement.plane_origin().z + 1.25).abs() < 1e-6);
        assert!((placement.world_corners()[0].z + 1.25).abs() < 1e-6);
    }

    #[test]
    fn billboard_canvas_follows_scale_and_offset() {
        // BB1: pps = 10, Size = UDim2 (2, 10, 1, 5) gives 30x15 pixels and a
        // physical size of 3x1.5 studs.
        let placement = billboard(UDim2::new(2.0, 10.0, 1.0, 5.0));
        let mut fixed = placement;
        fixed.pixels_per_stud = 10.0;
        assert_eq!(fixed.canvas_size(), Vector2::new(30.0, 15.0));
        let camera = WorldCamera::perspective(
            CFrame::new(0.0, 0.0, 5.0),
            Vector2::new(1000.0, 1000.0),
            1.0,
            1.0,
        );
        // distance 5 with tan 1: pps = 1000 / (2*5) = 100.
        assert!((fixed.pixels_per_stud_at(camera) - 100.0).abs() < 1e-4);
        assert_eq!(fixed.canvas_size_at(camera), Vector2::new(210.0, 105.0));
    }

    #[test]
    fn billboard_size_offset_moves_the_anchor() {
        let mut placement = billboard(UDim2::new(0.0, 30.0, 0.0, 15.0));
        placement.size_offset = Vector2::new(0.5, 0.5);
        assert_eq!(placement.anchor_point(), Vector2::new(0.0, 1.0));
        placement.size_offset = Vector2::new(-0.5, -0.5);
        assert_eq!(placement.anchor_point(), Vector2::new(1.0, 0.0));
    }

    #[test]
    fn billboard_projection_and_canvas_mapping_agree() {
        // Anchor at the origin, camera at (0, 0, 10) looking down -Z. The
        // anchor is 10 studs away; pps = 50 at a 1000 px viewport with tan 1.
        let mut placement = billboard(UDim2::new(0.0, 100.0, 0.0, 50.0));
        placement.pixels_per_stud = 50.0;
        let camera = camera();
        let rect = placement.projected_rect(camera).expect("visible");
        assert_eq!(rect.size, Vector2::new(100.0, 50.0));
        assert_eq!(rect.top_left, Vector2::new(450.0, 475.0));
        assert_eq!(
            placement.screen_to_canvas(camera, Vector2::new(500.0, 500.0)),
            Some(Vector2::new(50.0, 25.0))
        );
        let corners = placement.world_corners(camera).expect("quad");
        // 100 px at 50 px/stud is 2 studs wide; 50 px is 1 stud high.
        assert!((corners[0] - Vector3::new(-1.0, 0.5, 0.0)).magnitude() < 1e-5);
        assert!((corners[2] - Vector3::new(1.0, -0.5, 0.0)).magnitude() < 1e-5);
    }

    #[test]
    fn world_layers_receive_pointer_hits() {
        use crate::enums::{GuiKind, SurfaceGuiSizingMode};
        use crate::layout::GuiLayout;
        use crate::node::{BillboardGui, Gui, Layer, Node, NodeId, ObjectNode, SurfaceGui};
        use crate::rich_text::TextStyle;
        use crate::text::FontMetrics;

        #[derive(Debug)]
        struct Mono;
        impl FontMetrics for Mono {
            fn advance(&self, cluster: &str, style: &TextStyle) -> f32 {
                let size = style.size.unwrap_or(8.0);
                cluster.chars().count() as f32 * size * 0.5
            }
        }

        fn frame(id: u64) -> Node {
            let mut node = ObjectNode::new(NodeId(id), GuiKind::Frame);
            node.size = UDim2::from_scale(1.0, 1.0);
            Node::Object(node)
        }

        // SurfaceGui on the front face of a 10x4x2 part at the origin. The
        // camera is outside the front face (which points along -Z) and looks
        // at its centre.
        let mut gui = Gui::new();
        let mut surface = SurfaceGui::new(NodeId(1));
        surface.face = NormalId::Front;
        surface.part_size = Vector3::new(10.0, 4.0, 2.0);
        surface.sizing_mode = SurfaceGuiSizingMode::PixelsPerStud;
        surface.pixels_per_stud = 50.0;
        surface.children.push(frame(2));
        gui.layers.push(Layer::Surface(surface));

        // BillboardGui over the same world point, active, with a full-size
        // child.
        let mut billboard = BillboardGui::new(NodeId(3));
        billboard.size = UDim2::from_offset(100.0, 100.0);
        billboard.pixels_per_stud = 50.0;
        billboard.active = true;
        billboard.children.push(frame(4));
        gui.layers.push(Layer::Billboard(billboard));

        let viewport = crate::node::Viewport::new(
            Vector2::new(1000.0, 1000.0),
            crate::node::Insets::default(),
        );
        let layout: GuiLayout = gui.layout(&viewport, &Mono);
        let camera = WorldCamera::perspective(
            CFrame::look_at(Vector3::new(0.0, 0.0, -10.0), Vector3::ZERO),
            Vector2::new(1000.0, 1000.0),
            1.0,
            1.0,
        );
        let hits = layout.hit_ids_with_world(camera, Vector2::new(500.0, 500.0));
        assert!(
            hits.contains(&NodeId(2)),
            "surface frame was not hit: {hits:?}"
        );
        // The billboard is active and its anchor projects to the same pixel.
        assert!(
            hits.contains(&NodeId(4)),
            "billboard frame was not hit: {hits:?}"
        );
        // Screen-space hit testing never reports world-layer objects.
        assert!(layout.hit_ids(Vector2::new(500.0, 500.0)).is_empty());

        // An inactive billboard is not hit, and a pointer outside the
        // projected billboard rectangle misses it.
        let mut inactive = gui.clone();
        if let Layer::Billboard(billboard) = &mut inactive.layers[1] {
            billboard.active = false;
        }
        let layout = inactive.layout(&viewport, &Mono);
        let hits = layout.hit_ids_with_world(camera, Vector2::new(500.0, 500.0));
        assert!(
            !hits.contains(&NodeId(4)),
            "inactive billboard was hit: {hits:?}"
        );
        let hits = layout.hit_ids_with_world(camera, Vector2::new(10.0, 10.0));
        assert!(
            !hits.contains(&NodeId(4)),
            "off-rect billboard was hit: {hits:?}"
        );
    }

    #[test]
    fn billboard_distance_limits_and_max_distance_gate_visibility() {
        let mut placement = billboard(UDim2::from_offset(10.0, 10.0));
        let camera = camera();
        assert!((placement.distance_to(camera) - 10.0).abs() < 1e-5);
        placement.distance_step = 8.0;
        assert!((placement.current_distance(camera) - 8.0).abs() < 1e-5);
        placement.distance_step = 0.0;
        placement.distance_lower_limit = 20.0;
        placement.distance_upper_limit = 15.0;
        assert!((placement.current_distance(camera) - 15.0).abs() < 1e-5);
        placement.max_distance = 5.0;
        assert!(!placement.is_visible(camera));
        placement.max_distance = 0.0;
        assert!(placement.is_visible(camera));
    }
}
