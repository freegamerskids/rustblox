//! Value types: Vector3, CFrame, Color3, UDim2 and friends. No dependencies on other workspace crates.

mod brick_color;
mod cframe;
mod color3;
mod geometry;
mod ranges;
mod rect;
mod udim;
mod vector2;
mod vector3;
mod vector_int16;

pub use brick_color::BrickColor;
pub use cframe::CFrame;
pub use color3::{Color3, HexColorError};
pub use geometry::{Axes, Axis, Faces, NormalId, Ray, Region3, Region3int16};
pub use ranges::{
    ColorSequence, ColorSequenceKeypoint, NumberRange, NumberRangeError, NumberSequence,
    NumberSequenceKeypoint, SequenceError,
};
pub use rect::Rect;
pub use udim::{UDim, UDim2};
pub use vector_int16::{Vector2int16, Vector3int16};
pub use vector2::Vector2;
pub use vector3::Vector3;
