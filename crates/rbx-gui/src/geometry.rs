//! Rotated rectangles, rounded corners, clip regions and stroke bands.

use rbx_math::{Rect, Vector2};

/// The four content insets produced by a `UIPadding`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edges {
    /// Distance from the left edge to the content rectangle.
    pub left: f32,
    /// Distance from the right edge to the content rectangle.
    pub right: f32,
    /// Distance from the top edge to the content rectangle.
    pub top: f32,
    /// Distance from the bottom edge to the content rectangle.
    pub bottom: f32,
}

impl Edges {
    /// Builds the four insets.
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The horizontal inset sum, `left + right`.
    pub fn horizontal(self) -> f32 {
        self.left + self.right
    }

    /// The vertical inset sum, `top + bottom`.
    pub fn vertical(self) -> f32 {
        self.top + self.bottom
    }

    /// The content rectangle inside `rect`, with negative inset sums clamped
    /// so that the content size never becomes negative.
    pub fn content_rect(self, rect: Rect) -> Rect {
        let origin = rect.min() + Vector2::new(self.left, self.top);
        let size = Vector2::new(
            (rect.width() - self.horizontal()).max(0.0),
            (rect.height() - self.vertical()).max(0.0),
        );
        Rect::new(origin, origin + size)
    }
}

/// A rectangle rotated clockwise about its centre by an angle in degrees.
///
/// The unrotated rectangle is `[center - half_size, center + half_size]`.
/// Rotations are applied in screen space, where Y points down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotatedRect {
    /// The centre of the rectangle.
    pub center: Vector2,
    /// Half the unrotated width and height.
    pub half_size: Vector2,
    /// Clockwise rotation in degrees.
    pub rotation: f32,
}

impl RotatedRect {
    /// Builds a rotated rectangle from an axis-aligned rectangle and a
    /// clockwise rotation in degrees.
    pub fn new(rect: Rect, rotation: f32) -> Self {
        Self {
            center: (rect.min() + rect.max()) * 0.5,
            half_size: Vector2::new(rect.width() * 0.5, rect.height() * 0.5),
            rotation,
        }
    }

    /// Builds an axis-aligned rotated rectangle.
    pub fn axis_aligned(rect: Rect) -> Self {
        Self::new(rect, 0.0)
    }

    /// The unrotated rectangle.
    pub fn rect(self) -> Rect {
        Rect::new(self.center - self.half_size, self.center + self.half_size)
    }

    /// The unrotated size.
    pub fn size(self) -> Vector2 {
        self.half_size * 2.0
    }

    /// The four rendered corners, clockwise from the top-left.
    pub fn corners(self) -> [Vector2; 4] {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let hx = self.half_size.x;
        let hy = self.half_size.y;
        [
            self.center + Vector2::new(-hx * cos + hy * sin, -hx * sin - hy * cos),
            self.center + Vector2::new(hx * cos + hy * sin, hx * sin - hy * cos),
            self.center + Vector2::new(hx * cos - hy * sin, hx * sin + hy * cos),
            self.center + Vector2::new(-hx * cos - hy * sin, -hx * sin + hy * cos),
        ]
    }

    /// Maps a point in layer space into the rectangle's unrotated local
    /// space, with the origin at the rectangle's top-left.
    pub fn to_local(self, point: Vector2) -> Vector2 {
        let delta = point - self.center;
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let local = Vector2::new(
            delta.x * cos + delta.y * sin,
            -delta.x * sin + delta.y * cos,
        );
        local + self.half_size
    }

    /// Maps a rectangle in this rectangle's local space (origin top-left)
    /// into layer space, preserving the rotation.
    pub fn map_local(self, local: Rect) -> RotatedRect {
        let local_centre = (local.min() + local.max()) * 0.5;
        let offset = local_centre - self.half_size;
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        RotatedRect {
            center: self.center
                + Vector2::new(
                    offset.x * cos - offset.y * sin,
                    offset.x * sin + offset.y * cos,
                ),
            half_size: Vector2::new(local.width() * 0.5, local.height() * 0.5),
            rotation: self.rotation,
        }
    }

    /// Whether the point lies inside the rotated rectangle.
    pub fn contains(self, point: Vector2) -> bool {
        let local = self.to_local(point);
        let size = self.size();
        local.x >= 0.0 && local.y >= 0.0 && local.x <= size.x && local.y <= size.y
    }

    /// The axis-aligned bounding box of the rendered rectangle.
    pub fn aabb(self) -> Rect {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let half_x = self.half_size.x * cos.abs() + self.half_size.y * sin.abs();
        let half_y = self.half_size.x * sin.abs() + self.half_size.y * cos.abs();
        Rect::new(
            self.center - Vector2::new(half_x, half_y),
            self.center + Vector2::new(half_x, half_y),
        )
    }
}

/// A clip region: the intersection of every shape in [`ClipRegion::shapes`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClipRegion {
    /// Shapes the point must be inside. An empty list clips nothing.
    pub shapes: Vec<RotatedRect>,
}

impl ClipRegion {
    /// Whether the point survives every shape in the region.
    pub fn contains(&self, point: Vector2) -> bool {
        self.shapes.iter().all(|shape| shape.contains(point))
    }

    /// Whether the region has no shapes and therefore does not clip.
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }
}

/// The four resolved corner radii of a rounded rectangle.
///
/// Radii are in logical pixels and already clamped to half the shorter side.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CornerRadii {
    /// Top-left radius.
    pub top_left: f32,
    /// Top-right radius.
    pub top_right: f32,
    /// Bottom-right radius.
    pub bottom_right: f32,
    /// Bottom-left radius.
    pub bottom_left: f32,
}

impl CornerRadii {
    /// Builds corner radii, clamping each to half the shorter side.
    pub fn new(
        top_left: f32,
        top_right: f32,
        bottom_right: f32,
        bottom_left: f32,
        size: Vector2,
    ) -> Self {
        let limit = size.x.min(size.y) * 0.5;
        Self {
            top_left: top_left.clamp(0.0, limit),
            top_right: top_right.clamp(0.0, limit),
            bottom_right: bottom_right.clamp(0.0, limit),
            bottom_left: bottom_left.clamp(0.0, limit),
        }
    }

    /// Builds a uniform radius from a scale and an offset, resolved against
    /// the shorter side of `size`.
    pub fn uniform(scale: f32, offset: f32, size: Vector2) -> Self {
        let radius = scale * size.x.min(size.y) + offset;
        Self::new(radius, radius, radius, radius, size)
    }

    /// Whether every radius is zero.
    pub fn is_zero(self) -> bool {
        self.top_left == 0.0
            && self.top_right == 0.0
            && self.bottom_right == 0.0
            && self.bottom_left == 0.0
    }

    /// Whether a point in the rectangle's local space (origin top-left) is
    /// inside the rounded shape.
    pub fn contains(self, point: Vector2, size: Vector2) -> bool {
        if point.x < 0.0 || point.y < 0.0 || point.x > size.x || point.y > size.y {
            return false;
        }
        let mut corners = [
            (Vector2::ZERO, self.top_left),
            (Vector2::new(size.x, 0.0), self.top_right),
            (Vector2::new(size.x, size.y), self.bottom_right),
            (Vector2::new(0.0, size.y), self.bottom_left),
        ];
        for (corner, radius) in &mut corners {
            if *radius <= 0.0 {
                continue;
            }
            let inside_x = if corner.x == 0.0 {
                point.x < *radius
            } else {
                point.x > size.x - *radius
            };
            let inside_y = if corner.y == 0.0 {
                point.y < *radius
            } else {
                point.y > size.y - *radius
            };
            if inside_x && inside_y {
                let centre = Vector2::new(
                    if corner.x == 0.0 {
                        *radius
                    } else {
                        size.x - *radius
                    },
                    if corner.y == 0.0 {
                        *radius
                    } else {
                        size.y - *radius
                    },
                );
                if (point - centre).magnitude() > *radius {
                    return false;
                }
            }
        }
        true
    }
}

/// The geometry of a `UIStroke` band.
///
/// `band_outer` is the outer edge of the band and `band_inner` the inner
/// edge; the band is painted between them. `silhouette` is the axis-aligned
/// bounding box of the rendered outline and never affects layout or hit
/// testing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeGeometry {
    /// The outer edge of the painted band.
    pub band_outer: RotatedRect,
    /// The inner edge of the painted band.
    pub band_inner: RotatedRect,
    /// The axis-aligned bounds of the rendered outline.
    pub silhouette: Rect,
}

impl StrokeGeometry {
    /// Builds the bands for a rectangle of `size` centred on `centre` with a
    /// rotation, a thickness, a border position and a border offset.
    pub fn new(
        centre: Vector2,
        size: Vector2,
        rotation: f32,
        thickness: f32,
        position: crate::enums::BorderStrokePosition,
        border_offset: f32,
    ) -> Self {
        let thickness = thickness.max(0.0);
        let (outer_grow, inner_shrink) = match position {
            crate::enums::BorderStrokePosition::Outer => (thickness, 0.0),
            crate::enums::BorderStrokePosition::Inner => (0.0, thickness),
            crate::enums::BorderStrokePosition::Center => (thickness * 0.5, thickness * 0.5),
        };
        let half = size * 0.5;
        let outer_rect = Rect::new(
            centre - half - Vector2::new(outer_grow, outer_grow),
            centre + half + Vector2::new(outer_grow, outer_grow),
        );
        let inner_rect = Rect::new(
            centre - half + Vector2::new(inner_shrink, inner_shrink),
            centre + half - Vector2::new(inner_shrink, inner_shrink),
        );
        let offset = Vector2::new(border_offset, border_offset);
        let outer = RotatedRect::new(
            Rect::new(outer_rect.min() + offset, outer_rect.max() + offset),
            rotation,
        );
        let inner = RotatedRect::new(
            Rect::new(inner_rect.min() + offset, inner_rect.max() + offset),
            rotation,
        );
        Self {
            band_outer: outer,
            band_inner: inner,
            silhouette: outer.aabb(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClipRegion, CornerRadii, Edges, RotatedRect, StrokeGeometry};
    use crate::enums::BorderStrokePosition;
    use rbx_math::{Rect, Vector2};

    fn close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 1e-3,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn rotated_rect_aabb_matches_rotation_formula() {
        let rect = RotatedRect::new(Rect::from_corners(600.0, 300.0, 800.0, 400.0), 45.0);
        let bounds = rect.aabb();
        close(bounds.min().x, 593.934);
        close(bounds.min().y, 243.934);
        close(bounds.max().x, 806.066);
        close(bounds.max().y, 456.066);
    }

    #[test]
    fn rotated_hit_test_is_centre_based() {
        let rect = RotatedRect::new(Rect::from_corners(0.0, 0.0, 100.0, 50.0), 90.0);
        assert!(rect.contains(Vector2::new(50.0, 25.0)));
        assert!(!rect.contains(Vector2::new(5.0, 5.0)));
        assert!(rect.contains(Vector2::new(70.0, -20.0)));
    }

    #[test]
    fn corner_radii_clamp_to_half_the_shorter_side() {
        let radii = CornerRadii::uniform(0.25, 0.0, Vector2::new(100.0, 200.0));
        assert_eq!(radii.top_left, 25.0);
        let radii = CornerRadii::uniform(0.0, 60.0, Vector2::new(100.0, 200.0));
        assert_eq!(radii.top_left, 50.0);
        assert!(radii.contains(Vector2::new(50.0, 100.0), Vector2::new(100.0, 200.0)));
        assert!(!radii.contains(Vector2::new(1.0, 1.0), Vector2::new(100.0, 200.0)));
        assert!(radii.contains(Vector2::new(50.0, 1.0), Vector2::new(100.0, 200.0)));
    }

    #[test]
    fn edges_clamp_negative_content() {
        let rect = Rect::from_corners(0.0, 0.0, 100.0, 50.0);
        let content = Edges::new(10.0, 5.0, 20.0, 15.0).content_rect(rect);
        assert_eq!(content.min(), Vector2::new(10.0, 5.0));
        assert_eq!(content.max(), Vector2::new(80.0, 35.0));
        let empty = Edges::new(60.0, 0.0, 60.0, 0.0).content_rect(rect);
        assert_eq!(empty.width(), 0.0);
    }

    #[test]
    fn clip_region_intersects_shapes() {
        let clip = ClipRegion {
            shapes: vec![
                RotatedRect::axis_aligned(Rect::from_corners(0.0, 0.0, 100.0, 100.0)),
                RotatedRect::axis_aligned(Rect::from_corners(50.0, 0.0, 200.0, 100.0)),
            ],
        };
        assert!(clip.contains(Vector2::new(75.0, 50.0)));
        assert!(!clip.contains(Vector2::new(25.0, 50.0)));
    }

    #[test]
    fn stroke_positions_grow_and_shrink() {
        let centre = Vector2::new(50.0, 25.0);
        let size = Vector2::new(100.0, 50.0);
        let outer = StrokeGeometry::new(centre, size, 0.0, 4.0, BorderStrokePosition::Outer, 0.0);
        assert_eq!(outer.silhouette.width(), 108.0);
        assert_eq!(outer.silhouette.height(), 58.0);
        let inner = StrokeGeometry::new(centre, size, 0.0, 4.0, BorderStrokePosition::Inner, 0.0);
        assert_eq!(inner.silhouette.width(), 100.0);
        assert_eq!(inner.band_inner.size(), Vector2::new(92.0, 42.0));
        let center = StrokeGeometry::new(centre, size, 0.0, 4.0, BorderStrokePosition::Center, 0.0);
        assert_eq!(center.silhouette.width(), 104.0);
        assert_eq!(center.silhouette.height(), 54.0);
    }
}
