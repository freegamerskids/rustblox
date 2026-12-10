use crate::{Vector3, Vector3int16};

/// A half-line from `origin` along `direction`; `direction` is not normalized.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ray {
    /// Start point.
    pub origin: Vector3,
    /// Direction and length.
    pub direction: Vector3,
}

impl Ray {
    /// Builds a ray from its origin and direction.
    pub const fn new(origin: Vector3, direction: Vector3) -> Self {
        Self { origin, direction }
    }
}

/// An axis-aligned box given by its minimum and maximum corners.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Region3 {
    /// Minimum corner.
    pub min: Vector3,
    /// Maximum corner.
    pub max: Vector3,
}

impl Region3 {
    /// Builds a region from its corners, stored as given.
    pub const fn new(min: Vector3, max: Vector3) -> Self {
        Self { min, max }
    }
}

/// An axis-aligned integer box given by its minimum and maximum corners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Region3int16 {
    /// Minimum corner.
    pub min: Vector3int16,
    /// Maximum corner.
    pub max: Vector3int16,
}

impl Region3int16 {
    /// Builds a region from its corners, stored as given.
    pub const fn new(min: Vector3int16, max: Vector3int16) -> Self {
        Self { min, max }
    }
}

/// A set of the six faces of a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Faces {
    /// +X face.
    pub right: bool,
    /// +Y face.
    pub top: bool,
    /// +Z face.
    pub back: bool,
    /// -X face.
    pub left: bool,
    /// -Y face.
    pub bottom: bool,
    /// -Z face.
    pub front: bool,
}

/// A set of the three coordinate axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Axes {
    /// X axis.
    pub x: bool,
    /// Y axis.
    pub y: bool,
    /// Z axis.
    pub z: bool,
}

/// A palette colour identified by its numeric BrickColor code.
///
/// The palette (names and RGB values) is not yet implemented; only the code is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BrickColor {
    /// Palette code, e.g. 194 for "Medium stone grey".
    pub number: u16,
}

impl BrickColor {
    /// Wraps a palette code without validating it against the palette.
    pub const fn from_number(number: u16) -> Self {
        Self { number }
    }
}
