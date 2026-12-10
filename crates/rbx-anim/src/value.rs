//! Property values, the tweenable subset and their interpolation rules.
//!
//! [`PropertyValue`] models every value kind a script-visible property can
//! hold, including the non-tweenable ones. [`TweenValue`] is the tweenable
//! subset from `docs/spec/tween-animation.md` section 6.3; converting a
//! [`PropertyValue`] into a [`TweenValue`] rejects everything else with
//! [`TweenError::UnsupportedType`].

use rbx_math::{
    BrickColor, CFrame, Color3, ColorSequence, NumberRange, NumberSequence, Ray, Rect, UDim, UDim2,
    Vector2, Vector2int16, Vector3, Vector3int16,
};

use crate::error::TweenError;

/// The value type of a property or goal value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PropertyKind {
    /// A float-backed number property.
    Number,
    /// A boolean property.
    Boolean,
    /// A two-component float vector.
    Vector2,
    /// A three-component float vector.
    Vector3,
    /// A two-component signed-16-bit vector.
    Vector2int16,
    /// A coordinate frame.
    CFrame,
    /// An RGB color.
    Color3,
    /// A one-axis UI measurement.
    UDim,
    /// A two-axis UI measurement.
    UDim2,
    /// A rectangle.
    Rect,
    /// An enumeration item.
    EnumItem,
    /// A signed 32-bit integer property.
    Int32,
    /// A string property.
    String,
    /// A brick color.
    BrickColor,
    /// A number sequence.
    NumberSequence,
    /// A color sequence.
    ColorSequence,
    /// A number range.
    NumberRange,
    /// A three-component signed-16-bit vector.
    Vector3int16,
    /// A ray.
    Ray,
    /// A content id.
    ContentId,
    /// A reference to another instance.
    InstanceRef,
}

impl PropertyKind {
    /// Whether a property of this kind can be tweened.
    pub const fn is_tweenable(self) -> bool {
        matches!(
            self,
            Self::Number
                | Self::Boolean
                | Self::Vector2
                | Self::Vector3
                | Self::Vector2int16
                | Self::CFrame
                | Self::Color3
                | Self::UDim
                | Self::UDim2
                | Self::Rect
                | Self::EnumItem
        )
    }
}

/// An enumeration item: the enumeration's name and the item's numeric value.
///
/// The crate is independent of the reflection database, so an enum item is
/// represented by the facts the tween logic needs: two items belong to the
/// same enumeration when their names match, and the numeric value is the
/// discrete goal.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnumItem {
    /// The enumeration name, for example `"Material"`.
    pub enumeration: String,
    /// The item's numeric value.
    pub value: i32,
}

impl EnumItem {
    /// Builds an enumeration item.
    pub fn new(enumeration: impl Into<String>, value: i32) -> Self {
        Self {
            enumeration: enumeration.into(),
            value,
        }
    }

    /// Whether two items belong to the same enumeration.
    pub fn same_enumeration(&self, other: &Self) -> bool {
        self.enumeration == other.enumeration
    }
}

/// A value stored by a script-visible property.
///
/// This covers the tweenable kinds and the non-tweenable ones, so `Create`
/// can reject a goal whose *type* is valid for the property but not tweenable.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    /// A float-backed number.
    Number(f32),
    /// A boolean.
    Boolean(bool),
    /// A two-component float vector.
    Vector2(Vector2),
    /// A three-component float vector.
    Vector3(Vector3),
    /// A two-component signed-16-bit vector.
    Vector2int16(Vector2int16),
    /// A coordinate frame.
    CFrame(CFrame),
    /// An RGB color.
    Color3(Color3),
    /// A one-axis UI measurement.
    UDim(UDim),
    /// A two-axis UI measurement.
    UDim2(UDim2),
    /// A rectangle.
    Rect(Rect),
    /// An enumeration item.
    EnumItem(EnumItem),
    /// A signed 32-bit integer.
    Int32(i32),
    /// A string.
    String(String),
    /// A brick color.
    BrickColor(BrickColor),
    /// A number sequence.
    NumberSequence(NumberSequence),
    /// A color sequence.
    ColorSequence(ColorSequence),
    /// A number range.
    NumberRange(NumberRange),
    /// A three-component signed-16-bit vector.
    Vector3int16(Vector3int16),
    /// A ray.
    Ray(Ray),
    /// A content id.
    ContentId(String),
    /// A reference to another instance, by id.
    InstanceRef(u64),
}

impl PropertyValue {
    /// The value's type.
    pub fn kind(&self) -> PropertyKind {
        match self {
            Self::Number(_) => PropertyKind::Number,
            Self::Boolean(_) => PropertyKind::Boolean,
            Self::Vector2(_) => PropertyKind::Vector2,
            Self::Vector3(_) => PropertyKind::Vector3,
            Self::Vector2int16(_) => PropertyKind::Vector2int16,
            Self::CFrame(_) => PropertyKind::CFrame,
            Self::Color3(_) => PropertyKind::Color3,
            Self::UDim(_) => PropertyKind::UDim,
            Self::UDim2(_) => PropertyKind::UDim2,
            Self::Rect(_) => PropertyKind::Rect,
            Self::EnumItem(_) => PropertyKind::EnumItem,
            Self::Int32(_) => PropertyKind::Int32,
            Self::String(_) => PropertyKind::String,
            Self::BrickColor(_) => PropertyKind::BrickColor,
            Self::NumberSequence(_) => PropertyKind::NumberSequence,
            Self::ColorSequence(_) => PropertyKind::ColorSequence,
            Self::NumberRange(_) => PropertyKind::NumberRange,
            Self::Vector3int16(_) => PropertyKind::Vector3int16,
            Self::Ray(_) => PropertyKind::Ray,
            Self::ContentId(_) => PropertyKind::ContentId,
            Self::InstanceRef(_) => PropertyKind::InstanceRef,
        }
    }

    /// Converts to the tweenable subset, rejecting every other type.
    ///
    /// # Errors
    ///
    /// Returns [`TweenError::UnsupportedType`] when the value's kind has no
    /// interpolation rule.
    pub fn into_tween_value(self) -> Result<TweenValue, TweenError> {
        Ok(match self {
            Self::Number(v) => TweenValue::Number(v),
            Self::Boolean(v) => TweenValue::Boolean(v),
            Self::Vector2(v) => TweenValue::Vector2(v),
            Self::Vector3(v) => TweenValue::Vector3(v),
            Self::Vector2int16(v) => TweenValue::Vector2int16(v),
            Self::CFrame(v) => TweenValue::CFrame(v),
            Self::Color3(v) => TweenValue::Color3(v),
            Self::UDim(v) => TweenValue::UDim(v),
            Self::UDim2(v) => TweenValue::UDim2(v),
            Self::Rect(v) => TweenValue::Rect(v),
            Self::EnumItem(v) => TweenValue::EnumItem(v),
            Self::Int32(_) => return Err(TweenError::UnsupportedType(PropertyKind::Int32)),
            Self::String(_) => return Err(TweenError::UnsupportedType(PropertyKind::String)),
            Self::BrickColor(_) => {
                return Err(TweenError::UnsupportedType(PropertyKind::BrickColor));
            }
            Self::NumberSequence(_) => {
                return Err(TweenError::UnsupportedType(PropertyKind::NumberSequence));
            }
            Self::ColorSequence(_) => {
                return Err(TweenError::UnsupportedType(PropertyKind::ColorSequence));
            }
            Self::NumberRange(_) => {
                return Err(TweenError::UnsupportedType(PropertyKind::NumberRange));
            }
            Self::Vector3int16(_) => {
                return Err(TweenError::UnsupportedType(PropertyKind::Vector3int16));
            }
            Self::Ray(_) => return Err(TweenError::UnsupportedType(PropertyKind::Ray)),
            Self::ContentId(_) => return Err(TweenError::UnsupportedType(PropertyKind::ContentId)),
            Self::InstanceRef(_) => {
                return Err(TweenError::UnsupportedType(PropertyKind::InstanceRef));
            }
        })
    }

    /// Converts to the tweenable subset by cloning.
    ///
    /// # Errors
    ///
    /// Returns [`TweenError::UnsupportedType`] when the value's kind has no
    /// interpolation rule.
    pub fn to_tween_value(&self) -> Result<TweenValue, TweenError> {
        self.clone().into_tween_value()
    }
}

/// A tweenable property value.
#[derive(Debug, Clone, PartialEq)]
pub enum TweenValue {
    /// A float-backed number.
    Number(f32),
    /// A boolean, interpolated discretely.
    Boolean(bool),
    /// A two-component float vector.
    Vector2(Vector2),
    /// A three-component float vector.
    Vector3(Vector3),
    /// A two-component signed-16-bit vector.
    Vector2int16(Vector2int16),
    /// A coordinate frame.
    CFrame(CFrame),
    /// An RGB color.
    Color3(Color3),
    /// A one-axis UI measurement.
    UDim(UDim),
    /// A two-axis UI measurement.
    UDim2(UDim2),
    /// A rectangle.
    Rect(Rect),
    /// An enumeration item, interpolated discretely.
    EnumItem(EnumItem),
}

impl TweenValue {
    /// The value's type. It is always a tweenable kind.
    pub fn kind(&self) -> PropertyKind {
        match self {
            Self::Number(_) => PropertyKind::Number,
            Self::Boolean(_) => PropertyKind::Boolean,
            Self::Vector2(_) => PropertyKind::Vector2,
            Self::Vector3(_) => PropertyKind::Vector3,
            Self::Vector2int16(_) => PropertyKind::Vector2int16,
            Self::CFrame(_) => PropertyKind::CFrame,
            Self::Color3(_) => PropertyKind::Color3,
            Self::UDim(_) => PropertyKind::UDim,
            Self::UDim2(_) => PropertyKind::UDim2,
            Self::Rect(_) => PropertyKind::Rect,
            Self::EnumItem(_) => PropertyKind::EnumItem,
        }
    }

    /// Interpolates toward `goal` for one leg.
    ///
    /// `alpha` is the leg progress in `[0, 1]`; the discrete kinds (`boolean`
    /// and `EnumItem`) use it directly and change at `alpha == 1`.
    /// `eased` is the shared eased alpha `E(alpha)` used by every continuous
    /// kind. The two values must have the same kind; enumeration items must
    /// also belong to the same enumeration.
    ///
    /// # Errors
    ///
    /// Returns [`TweenError::TypeMismatch`] when the kinds differ or when two
    /// enumeration items belong to different enumerations.
    pub fn lerp(&self, goal: &Self, alpha: f32, eased: f32) -> Result<Self, TweenError> {
        if self.kind() != goal.kind() {
            return Err(TweenError::TypeMismatch {
                expected: self.kind(),
                given: goal.kind(),
            });
        }
        let discrete = alpha >= 1.0;
        Ok(match (self, goal) {
            (Self::Number(s), Self::Number(g)) => Self::Number(s + (g - s) * eased),
            (Self::Boolean(s), Self::Boolean(g)) => Self::Boolean(if discrete { *g } else { *s }),
            (Self::Vector2(s), Self::Vector2(g)) => Self::Vector2(s.lerp(*g, eased)),
            (Self::Vector3(s), Self::Vector3(g)) => Self::Vector3(s.lerp(*g, eased)),
            (Self::Vector2int16(s), Self::Vector2int16(g)) => Self::Vector2int16(
                Vector2int16::new(lerp_i16(s.x, g.x, eased), lerp_i16(s.y, g.y, eased)),
            ),
            (Self::CFrame(s), Self::CFrame(g)) => Self::CFrame(s.lerp(*g, eased)),
            (Self::Color3(s), Self::Color3(g)) => Self::Color3(Color3::new(
                s.r + (g.r - s.r) * eased,
                s.g + (g.g - s.g) * eased,
                s.b + (g.b - s.b) * eased,
            )),
            (Self::UDim(s), Self::UDim(g)) => Self::UDim(lerp_udim(*s, *g, eased)),
            (Self::UDim2(s), Self::UDim2(g)) => Self::UDim2(UDim2::from_udims(
                lerp_udim(s.x, g.x, eased),
                lerp_udim(s.y, g.y, eased),
            )),
            (Self::Rect(s), Self::Rect(g)) => Self::Rect(Rect::new(
                s.min().lerp(g.min(), eased),
                s.max().lerp(g.max(), eased),
            )),
            (Self::EnumItem(s), Self::EnumItem(g)) => {
                if !s.same_enumeration(g) {
                    return Err(TweenError::TypeMismatch {
                        expected: self.kind(),
                        given: goal.kind(),
                    });
                }
                Self::EnumItem(if discrete { g.clone() } else { s.clone() })
            }
            // The kind check above proves the pairs are exhaustive; this arm
            // keeps the function total without a panic.
            _ => {
                return Err(TweenError::TypeMismatch {
                    expected: self.kind(),
                    given: goal.kind(),
                });
            }
        })
    }
}

/// Interpolates a `UDim` scale and its truncating integer offset.
fn lerp_udim(start: UDim, goal: UDim, eased: f32) -> UDim {
    UDim {
        scale: start.scale + (goal.scale - start.scale) * eased,
        offset: trunc_i32(
            f64::from(start.offset)
                + (f64::from(goal.offset) - f64::from(start.offset)) * f64::from(eased),
        ),
    }
}

/// Truncates toward zero with saturation, like the `UDim` constructor.
fn trunc_i32(value: f64) -> i32 {
    if value.is_nan() {
        0
    } else {
        value.trunc() as i32
    }
}

/// Interpolates a signed 16-bit component in `f64`, then floors and wraps.
fn lerp_i16(start: i16, goal: i16, eased: f32) -> i16 {
    let value = f64::from(start) + (f64::from(goal) - f64::from(start)) * f64::from(eased);
    if value.is_finite() {
        value.floor().rem_euclid(65536.0) as i64 as i16
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_tweenable_values_are_rejected() {
        for value in [
            PropertyValue::Int32(10),
            PropertyValue::String("x".into()),
            PropertyValue::Vector3int16(Vector3int16::new(1, 2, 3)),
            PropertyValue::Ray(Ray::new(Vector3::ZERO, Vector3::X_AXIS)),
        ] {
            let kind = value.kind();
            assert_eq!(
                value.into_tween_value(),
                Err(TweenError::UnsupportedType(kind))
            );
        }
    }

    #[test]
    fn discrete_values_change_only_at_the_end() {
        let start = TweenValue::Boolean(false);
        let goal = TweenValue::Boolean(true);
        assert_eq!(
            start.lerp(&goal, 0.5, 0.99).unwrap(),
            TweenValue::Boolean(false)
        );
        assert_eq!(
            start.lerp(&goal, 1.0, 1.0).unwrap(),
            TweenValue::Boolean(true)
        );
    }

    #[test]
    fn int16_interpolation_floors_and_wraps() {
        let start = TweenValue::Vector2int16(Vector2int16::new(0, 0));
        let goal = TweenValue::Vector2int16(Vector2int16::new(100, 51));
        assert_eq!(
            start.lerp(&goal, 0.5, 0.5).unwrap(),
            TweenValue::Vector2int16(Vector2int16::new(50, 25))
        );
    }
}
