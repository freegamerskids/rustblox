use crate::Vector2;

/// An axis-aligned rectangle on a 2D plane.
///
/// The rectangle is stored as a component-wise minimum corner and maximum
/// corner. Construction normalizes the inputs, so `min` is always less than
/// or equal to `max` on both axes and the width and height are never
/// negative.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    min: Vector2,
    max: Vector2,
}

impl Rect {
    /// Builds a rectangle from two corners.
    ///
    /// The corners may be given in any order; the component-wise minimum
    /// becomes [`Rect::min`] and the component-wise maximum becomes
    /// [`Rect::max`].
    pub fn new(min: Vector2, max: Vector2) -> Self {
        Self {
            min: Vector2::new(min.x.min(max.x), min.y.min(max.y)),
            max: Vector2::new(min.x.max(max.x), min.y.max(max.y)),
        }
    }

    /// Builds a rectangle from four coordinates.
    ///
    /// `(min_x, min_y)` and `(max_x, max_y)` name the corners, but like
    /// [`Rect::new`] the stored corners are normalized, so the arguments may
    /// be given in either order.
    pub fn from_corners(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Self {
        Self::new(Vector2::new(min_x, min_y), Vector2::new(max_x, max_y))
    }

    /// The top-left corner: the component-wise minimum of the input corners.
    pub const fn min(self) -> Vector2 {
        self.min
    }

    /// The bottom-right corner: the component-wise maximum of the input
    /// corners.
    pub const fn max(self) -> Vector2 {
        self.max
    }

    /// The horizontal span, `max.x - min.x`.
    pub fn width(self) -> f32 {
        self.max.x - self.min.x
    }

    /// The vertical span, `max.y - min.y`.
    pub fn height(self) -> f32 {
        self.max.y - self.min.y
    }
}

#[cfg(test)]
mod tests {
    use super::Rect;
    use crate::Vector2;

    #[test]
    fn default_rect_is_zero() {
        let rect = Rect::default();
        assert_eq!(rect.min(), Vector2::ZERO);
        assert_eq!(rect.max(), Vector2::ZERO);
        assert_eq!(rect.width(), 0.0);
        assert_eq!(rect.height(), 0.0);
    }

    #[test]
    fn corners_width_and_height() {
        let rect = Rect::new(Vector2::new(10.0, 20.0), Vector2::new(110.0, 70.0));
        assert_eq!(rect.min(), Vector2::new(10.0, 20.0));
        assert_eq!(rect.max(), Vector2::new(110.0, 70.0));
        assert_eq!(rect.width(), 100.0);
        assert_eq!(rect.height(), 50.0);
    }

    #[test]
    fn construction_normalizes_corner_order() {
        let forward = Rect::new(Vector2::new(10.0, 20.0), Vector2::new(110.0, 70.0));
        let reversed = Rect::new(Vector2::new(110.0, 70.0), Vector2::new(10.0, 20.0));
        assert_eq!(forward, reversed);
        assert_eq!(reversed.min(), Vector2::new(10.0, 20.0));
        assert_eq!(reversed.max(), Vector2::new(110.0, 70.0));
    }

    #[test]
    fn axes_are_normalized_independently() {
        let rect = Rect::new(Vector2::new(110.0, 20.0), Vector2::new(10.0, 70.0));
        assert_eq!(rect.min(), Vector2::new(10.0, 20.0));
        assert_eq!(rect.max(), Vector2::new(110.0, 70.0));
    }

    #[test]
    fn from_corners_matches_vector_constructor() {
        assert_eq!(
            Rect::from_corners(10.0, 20.0, 110.0, 70.0),
            Rect::new(Vector2::new(10.0, 20.0), Vector2::new(110.0, 70.0))
        );
        assert_eq!(
            Rect::from_corners(110.0, 70.0, 10.0, 20.0),
            Rect::from_corners(10.0, 20.0, 110.0, 70.0)
        );
    }
}
