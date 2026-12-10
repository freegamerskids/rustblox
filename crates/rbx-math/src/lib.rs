//! Value types: Vector3, CFrame, Color3, UDim2 and friends. No dependencies on other workspace crates.

mod vector2;
mod vector3;
mod vector_int16;

pub use vector_int16::{Vector2int16, Vector3int16};
pub use vector2::Vector2;
pub use vector3::Vector3;
