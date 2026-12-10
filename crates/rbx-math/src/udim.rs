use std::ops::{Add, Sub};

/// A one-dimensional UI measurement: a relative scale plus an absolute pixel
/// offset.
///
/// The resolved pixel value of a UDim is
/// `scale * reference_measurement + offset`. The engine stores the offset as
/// an integer, so constructing a UDim from a fractional offset truncates it
/// toward zero.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UDim {
    /// Fraction of the reference measurement.
    pub scale: f32,
    /// Absolute offset in logical pixels.
    pub offset: i32,
}

impl UDim {
    /// Builds a UDim from a scale and an offset.
    ///
    /// The offset is converted to an integer by truncating toward zero;
    /// values beyond the `i32` range saturate and NaN becomes zero.
    pub fn new(scale: f32, offset: f32) -> Self {
        Self {
            scale,
            offset: offset_from_f32(offset),
        }
    }

    /// Linearly interpolates the scale and the offset toward `goal`.
    ///
    /// The offset is interpolated as a float and then truncated toward zero
    /// to its stored integer form. `alpha` is not clamped.
    pub fn lerp(self, goal: Self, alpha: f32) -> Self {
        Self {
            scale: self.scale + (goal.scale - self.scale) * alpha,
            offset: offset_from_f32(
                self.offset as f32 + (goal.offset as f32 - self.offset as f32) * alpha,
            ),
        }
    }
}

impl Add for UDim {
    type Output = Self;

    /// Adds the scales and the integer offsets. Offset overflow wraps.
    fn add(self, rhs: Self) -> Self {
        Self {
            scale: self.scale + rhs.scale,
            offset: self.offset.wrapping_add(rhs.offset),
        }
    }
}

impl Sub for UDim {
    type Output = Self;

    /// Subtracts the scales and the integer offsets. Offset overflow wraps.
    fn sub(self, rhs: Self) -> Self {
        Self {
            scale: self.scale - rhs.scale,
            offset: self.offset.wrapping_sub(rhs.offset),
        }
    }
}

/// A two-dimensional UI measurement made of one [`UDim`] per axis.
///
/// `x` is the horizontal (width) axis and `y` is the vertical (height) axis.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UDim2 {
    /// Horizontal axis.
    pub x: UDim,
    /// Vertical axis.
    pub y: UDim,
}

impl UDim2 {
    /// Builds a UDim2 from four components: X scale, X offset, Y scale and
    /// Y offset.
    ///
    /// Both offsets are converted to integers by truncating toward zero.
    pub fn new(x_scale: f32, x_offset: f32, y_scale: f32, y_offset: f32) -> Self {
        Self {
            x: UDim::new(x_scale, x_offset),
            y: UDim::new(y_scale, y_offset),
        }
    }

    /// Builds a UDim2 from one UDim per axis.
    pub const fn from_udims(x: UDim, y: UDim) -> Self {
        Self { x, y }
    }

    /// Builds a UDim2 with the given scales and zero offsets.
    pub fn from_scale(x_scale: f32, y_scale: f32) -> Self {
        Self::new(x_scale, 0.0, y_scale, 0.0)
    }

    /// Builds a UDim2 with the given offsets and zero scales.
    pub fn from_offset(x_offset: f32, y_offset: f32) -> Self {
        Self::new(0.0, x_offset, 0.0, y_offset)
    }

    /// The horizontal axis, equivalent to the `Width` property.
    pub const fn width(self) -> UDim {
        self.x
    }

    /// The vertical axis, equivalent to the `Height` property.
    pub const fn height(self) -> UDim {
        self.y
    }

    /// Linearly interpolates each axis independently toward `goal`.
    ///
    /// Scales and offsets blend the same way, so halfway between
    /// `(0, 100)` and `(1, 0)` is `(0.5, 50)`. Offset interpolation truncates
    /// toward zero like construction does. `alpha` is not clamped.
    pub fn lerp(self, goal: Self, alpha: f32) -> Self {
        Self {
            x: self.x.lerp(goal.x, alpha),
            y: self.y.lerp(goal.y, alpha),
        }
    }
}

impl Add for UDim2 {
    type Output = Self;

    /// Adds corresponding axes. Offset overflow wraps per axis.
    fn add(self, rhs: Self) -> Self {
        Self {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
        }
    }
}

impl Sub for UDim2 {
    type Output = Self;

    /// Subtracts corresponding axes. Offset overflow wraps per axis.
    fn sub(self, rhs: Self) -> Self {
        Self {
            x: self.x - rhs.x,
            y: self.y - rhs.y,
        }
    }
}

/// Converts a numeric offset to its stored integer form.
///
/// Rust's float-to-integer cast truncates toward zero, saturates at the `i32`
/// bounds and maps NaN to zero, which is the conversion this crate documents.
fn offset_from_f32(offset: f32) -> i32 {
    offset as i32
}

#[cfg(test)]
mod tests {
    use super::{UDim, UDim2};

    const EPSILON: f32 = 1e-6;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= EPSILON,
            "expected {expected}, got {actual}"
        );
    }

    fn assert_udim(actual: UDim, expected: UDim) {
        assert_close(actual.scale, expected.scale);
        assert_eq!(actual.offset, expected.offset);
    }

    fn assert_udim2(actual: UDim2, expected: UDim2) {
        assert_udim(actual.x, expected.x);
        assert_udim(actual.y, expected.y);
    }

    #[test]
    fn udim_new_stores_scale_and_integer_offset() {
        let value = UDim::new(0.5, 10.0);
        assert_eq!(value.scale, 0.5);
        assert_eq!(value.offset, 10);
    }

    #[test]
    fn udim_offset_truncates_toward_zero() {
        assert_eq!(UDim::new(0.0, 10.7).offset, 10);
        assert_eq!(UDim::new(0.0, -10.7).offset, -10);
    }

    #[test]
    fn udim_arithmetic_is_componentwise() {
        let left = UDim::new(0.25, 40.0);
        let right = UDim::new(0.5, -10.0);
        assert_udim(left + right, UDim::new(0.75, 30.0));
        assert_udim(left - right, UDim::new(-0.25, 50.0));
    }

    #[test]
    fn udim_lerp_interpolates_both_components() {
        let start = UDim::new(0.5, 10.0);
        let goal = UDim::new(1.0, 20.0);
        assert_udim(start.lerp(goal, 0.0), start);
        assert_udim(start.lerp(goal, 1.0), goal);
        assert_udim(start.lerp(goal, 0.5), UDim::new(0.75, 15.0));
    }

    #[test]
    fn udim_lerp_truncates_fractional_offsets() {
        assert_eq!(UDim::new(0.0, 0.0).lerp(UDim::new(0.0, 3.0), 0.5).offset, 1);
    }

    #[test]
    fn udim2_default_is_zero() {
        assert_eq!(UDim2::default(), UDim2::new(0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn udim2_new_and_axes() {
        let value = UDim2::new(0.5, 10.0, 0.25, 20.0);
        assert_udim(value.x, UDim::new(0.5, 10.0));
        assert_udim(value.y, UDim::new(0.25, 20.0));
        assert_eq!(value.width(), value.x);
        assert_eq!(value.height(), value.y);
    }

    #[test]
    fn udim2_from_udims_matches_four_numbers() {
        assert_eq!(
            UDim2::from_udims(UDim::new(0.5, 10.0), UDim::new(1.0, 0.0)),
            UDim2::new(0.5, 10.0, 1.0, 0.0)
        );
    }

    #[test]
    fn udim2_from_scale_and_offset() {
        assert_eq!(UDim2::from_scale(0.5, 1.0), UDim2::new(0.5, 0.0, 1.0, 0.0));
        assert_eq!(
            UDim2::from_offset(100.0, 40.0),
            UDim2::new(0.0, 100.0, 0.0, 40.0)
        );
    }

    #[test]
    fn udim2_lerp_blends_scale_and_offset() {
        let small = UDim2::from_offset(100.0, 50.0);
        let large = UDim2::from_scale(1.0, 1.0);
        assert_udim2(small.lerp(large, 0.0), small);
        assert_udim2(small.lerp(large, 0.5), UDim2::new(0.5, 50.0, 0.5, 25.0));
        assert_udim2(small.lerp(large, 1.0), large);
    }

    #[test]
    fn udim2_arithmetic_is_componentwise() {
        let left = UDim2::new(0.5, 10.0, 0.25, 20.0);
        let right = UDim2::new(0.25, -4.0, 1.0, 5.0);
        assert_udim2(left + right, UDim2::new(0.75, 6.0, 1.25, 25.0));
        assert_udim2(left - right, UDim2::new(0.25, 14.0, -0.75, 15.0));
    }
}
