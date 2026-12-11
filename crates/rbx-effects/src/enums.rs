//! Enumerations used by the effect simulation.
//!
//! The names and meanings follow the reflection database; this crate keeps
//! its own copies so that it stays dom-independent.

pub use rbx_math::NormalId;

/// The shape sampled by a `ParticleEmitter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleEmitterShape {
    /// Sample the parent's box.
    #[default]
    Box,
    /// Sample the ellipsoid inscribed in the parent's box.
    Sphere,
    /// Sample the cylinder inscribed in the parent's box.
    Cylinder,
    /// Sample the thin disc across the parent's emission axis.
    Disc,
}

/// Whether a shape is sampled through its interior or on its boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleEmitterShapeStyle {
    /// Sample the interior.
    #[default]
    Volume,
    /// Sample the boundary.
    Surface,
}

/// Which way a shape's emission normal points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleEmitterShapeInOut {
    /// Outward from the shape.
    #[default]
    Outward,
    /// Reversed.
    Inward,
    /// Chosen per particle.
    InAndOut,
}

/// How a particle quad faces the camera or its velocity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleOrientation {
    /// Face the camera's image plane.
    #[default]
    FacingCamera,
    /// Face the camera while keeping world up upright.
    FacingCameraWorldUp,
    /// The particle's local up follows its velocity.
    VelocityParallel,
    /// The particle's front follows its velocity.
    VelocityPerpendicular,
}

/// The grid used by a particle flipbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleFlipbookLayout {
    /// The whole texture is one frame.
    #[default]
    None,
    /// Two columns and two rows.
    Grid2x2,
    /// Four columns and four rows.
    Grid4x4,
    /// Eight columns and eight rows.
    Grid8x8,
    /// `FlipbookSizeX` by `FlipbookSizeY` frames.
    Custom,
}

impl ParticleFlipbookLayout {
    /// The grid dimensions; `None` is one frame.
    ///
    /// Custom sizes are clamped to `1..=64`.
    pub fn grid(self, size_x: i32, size_y: i32) -> (u32, u32) {
        match self {
            Self::None => (1, 1),
            Self::Grid2x2 => (2, 2),
            Self::Grid4x4 => (4, 4),
            Self::Grid8x8 => (8, 8),
            Self::Custom => {
                let columns = size_x.clamp(1, 64) as u32;
                let rows = size_y.clamp(1, 64) as u32;
                (columns, rows)
            }
        }
    }
}

/// How a flipbook advances through its frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleFlipbookMode {
    /// Advance and wrap.
    #[default]
    Loop,
    /// Play once and stop on the last frame.
    OneShot,
    /// Advance to the end and back.
    PingPong,
    /// Choose a different frame periodically.
    Random,
}

/// How a beam or trail samples its texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextureMode {
    /// Stretch one copy across the whole span.
    #[default]
    Stretch,
    /// Repeat in world units.
    Wrap,
    /// Keep a recorded position fixed in world units.
    Static,
}

/// The crater behaviour of an explosion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExplosionType {
    /// Leave terrain untouched.
    NoCraters,
    /// Remove non-water voxels inside the blast radius.
    #[default]
    Craters,
}

/// Which peer an effects store belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    /// Visual effects are advanced and produced.
    #[default]
    Client,
    /// No visual effects exist; only blast simulation runs.
    Server,
}

/// The legacy procedural effect class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyKind {
    /// `Fire`.
    Fire,
    /// `Smoke`.
    Smoke,
    /// `Sparkles`.
    Sparkles,
}

/// The direction axis selected by `EmissionDirection`.
///
/// The mapping is `Right=+X`, `Top=+Y`, `Back=+Z`, `Left=-X`,
/// `Bottom=-Y`, `Front=-Z`.
pub fn axis_direction(normal: NormalId) -> (usize, f32) {
    match normal {
        NormalId::Right => (0, 1.0),
        NormalId::Left => (0, -1.0),
        NormalId::Top => (1, 1.0),
        NormalId::Bottom => (1, -1.0),
        NormalId::Back => (2, 1.0),
        NormalId::Front => (2, -1.0),
    }
}

/// Returns the two component indices perpendicular to `index`, in cyclic
/// order.
pub(crate) fn perpendicular_axes(index: usize) -> (usize, usize) {
    match index {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    }
}
