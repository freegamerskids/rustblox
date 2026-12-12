//! Lighting technology tiers, lighting style and quality caps.
//!
//! `docs/spec/rendering.md` §3.8.4 maps the persisted `Technology` tier and
//! the client quality level to shadow resolution, local-light counts and the
//! post effects a host is required to run.

/// The persisted lighting technology tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Technology {
    /// No dynamic shadows, ambient occlusion, specular or reflections.
    Legacy,
    /// Voxel shadows and ambient occlusion; limited specular.
    Voxel,
    /// The removed legacy look; the default for an unset place.
    #[default]
    Compatibility,
    /// Shadow maps with per-pixel diffuse and a sun/moon highlight.
    ShadowMap,
    /// The full model, including local-light shadow maps and PBR.
    Future,
    /// Alias for the highest tier the quality level allows.
    Unified,
}

impl Technology {
    /// Maps the reflection enum value (`0`..=`5`) to a tier.
    pub const fn from_enum_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Legacy),
            1 => Some(Self::Voxel),
            2 => Some(Self::Compatibility),
            3 => Some(Self::ShadowMap),
            4 => Some(Self::Future),
            5 => Some(Self::Unified),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u8 {
        match self {
            Self::Legacy => 0,
            Self::Voxel => 1,
            Self::Compatibility => 2,
            Self::ShadowMap => 3,
            Self::Future => 4,
            Self::Unified => 5,
        }
    }

    /// A capability rank used to apply the quality cap.
    const fn capability_rank(self) -> u8 {
        match self {
            Self::Legacy | Self::Compatibility => 0,
            Self::Voxel => 1,
            Self::ShadowMap => 2,
            Self::Future | Self::Unified => 3,
        }
    }
}

/// The current artistic-intent selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LightingStyle {
    /// Use the tier as written.
    #[default]
    Realistic,
    /// Flat retro look; disables PBR specular and environment reflections.
    Soft,
}

impl LightingStyle {
    /// Maps the reflection enum value (`0`, `1`) to a style.
    pub const fn from_enum_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Realistic),
            1 => Some(Self::Soft),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u8 {
        match self {
            Self::Realistic => 0,
            Self::Soft => 1,
        }
    }
}

/// The render quality level, `1..=21`, with `Automatic = 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct QualityLevel(pub u8);

impl QualityLevel {
    /// The `Automatic` value, which resolves to level `10`.
    pub const AUTOMATIC: Self = Self(0);

    /// Resolves `Automatic` to `10` and clamps other levels into `1..=21`.
    pub const fn resolve(self) -> u8 {
        match self.0 {
            0 => 10,
            1..=21 => self.0,
            _ => 21,
        }
    }
}

/// Which post effects the quality level requires a host to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PostEffectSupport {
    /// `ColorCorrectionEffect` is available.
    pub color_correction: bool,
    /// `BlurEffect` is available.
    pub blur: bool,
    /// `BloomEffect` is available.
    pub bloom: bool,
    /// `DepthOfFieldEffect` is available.
    pub depth_of_field: bool,
    /// `SunRaysEffect` is available.
    pub sun_rays: bool,
}

impl PostEffectSupport {
    /// Whether the support set includes `kind`.
    pub const fn allows(self, kind: super::post::PostEffectKind) -> bool {
        match kind {
            super::post::PostEffectKind::ColorCorrection
            | super::post::PostEffectKind::ColorGrading => self.color_correction,
            super::post::PostEffectKind::Blur => self.blur,
            super::post::PostEffectKind::Bloom => self.bloom,
            super::post::PostEffectKind::DepthOfField => self.depth_of_field,
            super::post::PostEffectKind::SunRays => self.sun_rays,
        }
    }
}

/// Screen-space ambient-occlusion parameters for one frame.
///
/// The reference chain (`SSAOFS` and friends) runs a fixed eight-direction,
/// sixteen-tap kernel. The fields here are the public knob a host uses to
/// scale or disable that chain, and the quality table below fills them in.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AmbientOcclusion {
    /// Whether the renderer runs the depth prepass and the SSAO chain.
    pub enabled: bool,
    /// Kernel unit radius in studs. The reference projects a radius of
    /// `2 / depth` in normalised units, about 2.8 studs at a 70° field of
    /// view; rustblox exposes the world radius directly.
    pub radius_studs: f32,
    /// Number of sample directions around each pixel, clamped to `1..=8`.
    /// The reference chain uses eight; each direction contributes two
    /// opposite taps at one of the ring fractions `0.1..0.8`.
    pub directions: u32,
}

impl AmbientOcclusion {
    /// The reference chain's direction count.
    pub const DIRECTIONS: u32 = 8;
    /// The default kernel radius in studs.
    pub const RADIUS_STUDS: f32 = 2.0;
    /// Settings used when screen-space ambient occlusion is unavailable.
    pub const DISABLED: Self = Self {
        enabled: false,
        radius_studs: Self::RADIUS_STUDS,
        directions: Self::DIRECTIONS,
    };

    /// A clamped copy: the radius stays positive and the direction count in
    /// `1..=8`.
    pub fn clamped(self) -> Self {
        let radius = if self.radius_studs.is_finite() {
            self.radius_studs.clamp(0.05, 64.0)
        } else {
            Self::RADIUS_STUDS
        };
        Self {
            enabled: self.enabled,
            radius_studs: radius,
            directions: self.directions.clamp(1, 8),
        }
    }
}

/// The resolved lighting tier and resource caps for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedQuality {
    /// The resolved quality level, in `1..=21`.
    pub quality_level: u8,
    /// The tier after applying the quality cap.
    pub tier: Technology,
    /// Maximum number of local lights that may be active.
    pub max_local_lights: u32,
    /// Sun shadow map resolution in pixels, or `0` when there is none.
    pub sun_shadow_map_size: u32,
    /// Whether the tier supports PBR specular highlights.
    pub specular: bool,
    /// Whether the tier supports sky-derived environment reflections.
    pub environment_reflections: bool,
    /// Whether the tier supports local-light shadow maps.
    pub local_light_shadows: bool,
    /// Post effects the host must run at this level.
    pub post_effects: PostEffectSupport,
    /// Screen-space ambient-occlusion parameters.
    pub ambient_occlusion: AmbientOcclusion,
}

/// Resolves the place tier and the quality level into the frame's caps.
///
/// The tier and effect caps in the quality table are maxima; a lower place
/// tier wins. `Unified` is expanded to `Future` at quality 14 or above and to
/// `ShadowMap` otherwise before the cap is applied.
pub fn resolve(quality: QualityLevel, place_tier: Technology) -> ResolvedQuality {
    let level = quality.resolve();
    let (cap, max_local_lights, sun_shadow_map_size, post_effects) = match level {
        1..=3 => (
            Technology::Legacy,
            0,
            0,
            PostEffectSupport {
                color_correction: true,
                ..PostEffectSupport::default()
            },
        ),
        4..=7 => (
            Technology::Voxel,
            4,
            512,
            PostEffectSupport {
                color_correction: true,
                blur: true,
                bloom: true,
                ..PostEffectSupport::default()
            },
        ),
        8..=13 => (
            Technology::ShadowMap,
            16,
            1024,
            PostEffectSupport {
                color_correction: true,
                blur: true,
                bloom: true,
                depth_of_field: true,
                ..PostEffectSupport::default()
            },
        ),
        _ => (
            Technology::Future,
            32,
            2048,
            PostEffectSupport {
                color_correction: true,
                blur: true,
                bloom: true,
                depth_of_field: true,
                sun_rays: true,
            },
        ),
    };
    let expanded = match place_tier {
        Technology::Unified if level >= 14 => Technology::Future,
        Technology::Unified => Technology::ShadowMap,
        other => other,
    };
    let tier = if expanded == Technology::Compatibility {
        Technology::Compatibility
    } else if expanded.capability_rank() <= cap.capability_rank() {
        expanded
    } else {
        cap
    };
    let specular = !matches!(tier, Technology::Legacy | Technology::Compatibility);
    let environment_reflections = matches!(tier, Technology::Future);
    let local_light_shadows = matches!(tier, Technology::Future) && level >= 14;
    // §3.8.4: screen-space ambient occlusion belongs to the Future tier only;
    // Legacy, Voxel, Compatibility and ShadowMap resolve it off.
    let ambient_occlusion = AmbientOcclusion {
        enabled: matches!(tier, Technology::Future),
        ..AmbientOcclusion::DISABLED
    };
    ResolvedQuality {
        quality_level: level,
        tier,
        max_local_lights,
        sun_shadow_map_size,
        specular,
        environment_reflections,
        local_light_shadows,
        post_effects,
        ambient_occlusion,
    }
}

#[cfg(test)]
mod tests {
    use super::{LightingStyle, QualityLevel, Technology, resolve};

    #[test]
    fn automatic_resolves_to_ten() {
        assert_eq!(QualityLevel::AUTOMATIC.resolve(), 10);
        assert_eq!(QualityLevel(22).resolve(), 21);
        assert_eq!(QualityLevel(7).resolve(), 7);
    }

    #[test]
    fn lower_place_tier_wins() {
        let resolved = resolve(QualityLevel(21), Technology::Legacy);
        assert_eq!(resolved.tier, Technology::Legacy);
        assert!(!resolved.specular);
        let resolved = resolve(QualityLevel(2), Technology::Future);
        assert_eq!(resolved.tier, Technology::Legacy);
        assert_eq!(resolved.max_local_lights, 0);
    }

    #[test]
    fn ambient_occlusion_belongs_to_the_future_tier() {
        assert!(
            !resolve(QualityLevel(21), Technology::Compatibility)
                .ambient_occlusion
                .enabled
        );
        assert!(
            !resolve(QualityLevel(10), Technology::Future)
                .ambient_occlusion
                .enabled
        );
        let resolved = resolve(QualityLevel(21), Technology::Future);
        assert!(resolved.ambient_occlusion.enabled);
        assert_eq!(
            resolved.ambient_occlusion.directions,
            super::AmbientOcclusion::DIRECTIONS
        );
        assert_eq!(
            resolved.ambient_occlusion.radius_studs,
            super::AmbientOcclusion::RADIUS_STUDS
        );
        let clamped = super::AmbientOcclusion {
            enabled: true,
            radius_studs: f32::NAN,
            directions: 99,
        }
        .clamped();
        assert_eq!(clamped.directions, 8);
        assert_eq!(clamped.radius_studs, super::AmbientOcclusion::RADIUS_STUDS);
    }

    #[test]
    fn unified_expands_by_quality() {
        assert_eq!(
            resolve(QualityLevel(21), Technology::Unified).tier,
            Technology::Future
        );
        assert_eq!(
            resolve(QualityLevel(10), Technology::Unified).tier,
            Technology::ShadowMap
        );
    }

    #[test]
    fn lighting_style_values_round_trip() {
        for value in 0_u8..=1 {
            assert_eq!(
                LightingStyle::from_enum_value(value).unwrap().enum_value(),
                value
            );
        }
    }
}
