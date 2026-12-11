//! Camera-agnostic particle instances and their per-particle layer values.
//!
//! The simulation never builds a camera-facing basis for a particle. It
//! reports the world position, the world-space quad extents, the rendered
//! rotation, the colour/transparency samples and the orientation mode; the
//! renderer applies the camera and the scene light.

use rbx_math::{Color3, Vector2, Vector3};

use crate::enums::ParticleOrientation;
use crate::texture::UvRect;

/// A flipbook frame selection.
///
/// When `blend` is zero the renderer draws `frame`; otherwise it crossfades
/// from `frame` to `next_frame` by `blend`. The UV rectangles are relative to
/// the whole atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlipbookSample {
    /// The current frame index.
    pub frame: u32,
    /// The frame being blended toward.
    pub next_frame: u32,
    /// Blend fraction in `0..=1`.
    pub blend: f32,
    /// The current frame's UV rectangle.
    pub uv: UvRect,
    /// The next frame's UV rectangle.
    pub next_uv: UvRect,
}

impl FlipbookSample {
    /// The whole texture as one static frame.
    pub const FULL: Self = Self {
        frame: 0,
        next_frame: 0,
        blend: 0.0,
        uv: UvRect::FULL,
        next_uv: UvRect::FULL,
    };
}

impl Default for FlipbookSample {
    fn default() -> Self {
        Self::FULL
    }
}

/// Per-particle detail, warp and erosion values.
///
/// `detail_rotation` and `warp_rotation` already include the per-particle
/// angular speed multiplied by age. `detail_scroll` and `warp_scroll` are the
/// integrals of the scroll-speed sequences from birth to the sampled age.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleLayers {
    /// Base-texture erosion in `0..=1`.
    pub alpha_erosion: f32,
    /// Detail UV scale.
    pub detail_size: f32,
    /// Detail aspect value.
    pub detail_squash: f32,
    /// Detail rotation in degrees at the sampled age.
    pub detail_rotation: f32,
    /// Integrated detail scroll in UV units.
    pub detail_scroll: Vector2,
    /// Detail warp strength.
    pub detail_warp_strength: f32,
    /// Warp-field UV scale.
    pub warp_size: f32,
    /// Warp-field aspect value.
    pub warp_squash: f32,
    /// Warp-field rotation in degrees at the sampled age.
    pub warp_rotation: f32,
    /// Integrated warp-field scroll in UV units.
    pub warp_scroll: Vector2,
    /// Base-texture warp strength.
    pub base_warp_strength: f32,
}

impl Default for ParticleLayers {
    fn default() -> Self {
        Self {
            alpha_erosion: 0.0,
            detail_size: 1.0,
            detail_squash: 0.0,
            detail_rotation: 0.0,
            detail_scroll: Vector2::new(0.0, 0.0),
            detail_warp_strength: 1.0,
            warp_size: 1.0,
            warp_squash: 0.0,
            warp_rotation: 0.0,
            warp_scroll: Vector2::new(0.0, 0.0),
            base_warp_strength: 1.0,
        }
    }
}

/// One camera-agnostic particle quad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleInstance {
    /// World-space centre.
    pub position: Vector3,
    /// World-space quad extents; X is the local width, Y the local height.
    pub size: Vector2,
    /// Rendered rotation in degrees, clockwise from the particle's front.
    pub rotation: f32,
    /// Sampled `ColorSequence` RGB multiplier.
    pub color: Color3,
    /// Effective alpha transparency after the sequence envelope and the local
    /// transparency modifier.
    pub transparency: f32,
    /// Flipbook frame selection.
    pub frame: FlipbookSample,
    /// Billboard orientation mode.
    pub orientation: ParticleOrientation,
    /// World-space velocity used by the velocity orientations.
    pub velocity: Vector3,
    /// Age in seconds.
    pub age: f32,
    /// Sampled lifetime in seconds.
    pub lifetime: f32,
    /// `age / lifetime` in `0..=1`.
    pub age_fraction: f32,
    /// Additive blend amount in `0..=1`.
    pub light_emission: f32,
    /// Scene-light influence in `0..=1`.
    pub light_influence: f32,
    /// Brightness multiplier before light influence.
    pub brightness: f32,
    /// Camera-space depth bias in studs.
    pub z_offset: f32,
    /// Detail, warp and erosion samples.
    pub layers: ParticleLayers,
}

/// Computes the width and height multipliers of the squash formula.
///
/// Positive values narrow horizontally and heighten vertically; negative
/// values widen and flatten. `q = 0` returns `(1, 1)`.
pub fn squash_scales(q: f32) -> (f32, f32) {
    if q >= 0.0 {
        (1.0 / (1.0 + q), 1.0 + q)
    } else {
        (1.0 - q, 1.0 / (1.0 - q))
    }
}

/// Combines a sampled transparency with `LocalTransparencyModifier`.
pub fn combine_transparency(transparency: f32, local_modifier: f32) -> f32 {
    let transparency = transparency.clamp(0.0, 1.0);
    let modifier = if local_modifier.is_nan() {
        0.0
    } else {
        local_modifier.clamp(0.0, 1.0)
    };
    1.0 - (1.0 - transparency) * (1.0 - modifier)
}

/// Applies the particle lighting and blend formula to one texture sample.
///
/// `light` is the scene irradiance normalised so a fully lit white surface is
/// `(1, 1, 1)`. The returned RGBA is the source colour for the blend; the
/// caller combines it with the destination using `light_emission` exactly as
/// the spec's `dst.rgb = rgb*alpha + dst.rgb*(1 - alpha*(1 - e))`.
pub fn shade_particle(
    color: Color3,
    texture: [f32; 4],
    light: Vector3,
    transparency: f32,
    light_influence: f32,
    brightness: f32,
) -> [f32; 4] {
    let influence = light_influence.clamp(0.0, 1.0);
    let brightness = brightness.clamp(0.0, 10_000.0);
    let bright = (1.0 + (brightness - 1.0) * (1.0 - influence)).max(0.0);
    let light = Vector3::new(
        1.0 + (light.x - 1.0) * influence,
        1.0 + (light.y - 1.0) * influence,
        1.0 + (light.z - 1.0) * influence,
    );
    let alpha = (1.0 - transparency.clamp(0.0, 1.0)) * texture[3];
    [
        color.r * texture[0] * light.x * bright,
        color.g * texture[1] * light.y * bright,
        color.b * texture[2] * light.z * bright,
        alpha.clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::{combine_transparency, shade_particle, squash_scales};
    use rbx_math::{Color3, Vector3};

    #[test]
    fn squash_is_the_identity_at_zero() {
        assert_eq!(squash_scales(0.0), (1.0, 1.0));
        let (width, height) = squash_scales(1.0);
        assert!((width - 0.5).abs() < 1e-6);
        assert!((height - 2.0).abs() < 1e-6);
        let (width, height) = squash_scales(-1.0);
        assert!((width - 2.0).abs() < 1e-6);
        assert!((height - 0.5).abs() < 1e-6);
    }

    #[test]
    fn transparency_combination_never_reduces() {
        assert!((combine_transparency(0.0, 0.5) - 0.5).abs() < 1e-6);
        assert!((combine_transparency(0.5, 0.5) - 0.75).abs() < 1e-6);
        assert_eq!(combine_transparency(0.0, 1.0), 1.0);
    }

    #[test]
    fn shading_ignores_brightness_at_full_influence() {
        let dark = shade_particle(
            Color3::new(1.0, 1.0, 1.0),
            [1.0, 1.0, 1.0, 1.0],
            Vector3::new(1.0, 1.0, 1.0),
            0.0,
            1.0,
            9.0,
        );
        assert!((dark[0] - 1.0).abs() < 1e-6);
        let lit = shade_particle(
            Color3::new(1.0, 1.0, 1.0),
            [1.0, 1.0, 1.0, 1.0],
            Vector3::new(0.5, 0.5, 0.5),
            0.0,
            0.0,
            1.0,
        );
        assert!((lit[0] - 1.0).abs() < 1e-6);
    }
}
