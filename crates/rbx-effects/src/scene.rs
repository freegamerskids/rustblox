//! Camera and per-step scene inputs shared by beams and trails.

use rbx_math::Vector3;

use crate::texture::TextureSet;

/// The camera basis used by `FaceCamera` ribbons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Eye position in world space.
    pub position: Vector3,
    /// Camera right vector; normalised when used.
    pub right: Vector3,
    /// Camera up vector; normalised when used.
    pub up: Vector3,
}

impl Camera {
    /// A camera at `position` with the given basis vectors.
    pub const fn new(position: Vector3, right: Vector3, up: Vector3) -> Self {
        Self {
            position,
            right,
            up,
        }
    }

    /// The normalised right vector, or `+X` when degenerate.
    pub fn right_unit(self) -> Vector3 {
        unit_or(self.right, Vector3::new(1.0, 0.0, 0.0))
    }

    /// The normalised up vector, or `+Y` when degenerate.
    pub fn up_unit(self) -> Vector3 {
        unit_or(self.up, Vector3::new(0.0, 1.0, 0.0))
    }
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: Vector3::new(0.0, 0.0, 0.0),
            right: Vector3::new(1.0, 0.0, 0.0),
            up: Vector3::new(0.0, 1.0, 0.0),
        }
    }
}

/// The inputs the visual effects phase needs from the host.
#[derive(Debug)]
pub struct SceneInput<'a> {
    /// Current camera.
    pub camera: Camera,
    /// `Workspace.GlobalWind`.
    pub global_wind: Vector3,
    /// Registered textures, including the five procedural defaults.
    pub textures: &'a TextureSet,
}

impl<'a> SceneInput<'a> {
    /// Builds a scene input.
    pub const fn new(camera: Camera, global_wind: Vector3, textures: &'a TextureSet) -> Self {
        Self {
            camera,
            global_wind,
            textures,
        }
    }
}

/// Normalises a vector, returning `fallback` when it is zero or non-finite.
pub(crate) fn unit_or(vector: Vector3, fallback: Vector3) -> Vector3 {
    let magnitude = vector.magnitude();
    if magnitude > 0.0 && magnitude.is_finite() {
        vector / magnitude
    } else {
        fallback
    }
}
