//! Global lighting: sun and moon direction, ambient, fog, atmosphere and the
//! quality-resolved lighting state copied into a render snapshot.
//!
//! The sun-path model and the numeric radiance, fog and atmosphere formulas
//! are the canonical rustblox choices in `docs/spec/rendering.md` §3.8.

use rbx_math::{Color3, Vector3};

use crate::quality::{LightingStyle, QualityLevel, ResolvedQuality, Technology};
use crate::{color_add, color_scale, finite_clamp, finite_or, smoothstep};

/// The solar declination fixed by the canonical sun-path model.
pub const SOLAR_DECLINATION_DEGREES: f32 = 23.5;

/// The lowest elevation the sun or moon is drawn at, in `y`, about -6°.
const HORIZON_VISIBILITY: f32 = -0.104_5;

/// The ceiling on combined ambient and sky irradiance.
///
/// The reference shading passes clamp the ambient sum with a runtime
/// `LightConfig0.w` maximum before multiplying by the albedo. rustblox uses a
/// fixed `1.0` so an authored `Ambient` and `OutdoorAmbient` cannot add up to
/// an over-bright surface.
pub const AMBIENT_MAXIMUM: f32 = 1.0;

/// How a local light's radiance falls off with distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LightAttenuationMode {
    /// `(1 - (d/Range)^2)^2`, the gameplay-friendly smooth falloff.
    #[default]
    Legacy,
    /// `(1 - (d/Range)^4)^2 / max(d^2, 1)`, sharply inverse-square near the
    /// light.
    Realistic,
}

impl LightAttenuationMode {
    /// Maps the reflection enum value (`0`, `1`) to an attenuation mode.
    pub const fn from_enum_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Legacy),
            1 => Some(Self::Realistic),
            _ => None,
        }
    }

    /// The reflection enum value.
    pub const fn enum_value(self) -> u8 {
        match self {
            Self::Legacy => 0,
            Self::Realistic => 1,
        }
    }
}

/// The canonical sun direction for a time of day and `GeographicLatitude`.
///
/// The model is a 24-hour circle tilted by `latitude - 23.5°`:
/// `t = ClockTime mod 24`, `theta = 2π(t - 12)/24` and
/// `normalize(-sin(theta), cos(theta) cos(phi), cos(theta) sin(phi))`.
pub fn sun_direction(clock_time: f32, geographic_latitude: f32) -> Vector3 {
    let time = if clock_time.is_finite() {
        clock_time.rem_euclid(24.0)
    } else {
        14.0
    };
    let latitude = finite_clamp(geographic_latitude, -90.0, 90.0, 41.7333);
    let theta = (f64::from(time) - 12.0) / 24.0 * std::f64::consts::TAU;
    let phi = (f64::from(latitude) - f64::from(SOLAR_DECLINATION_DEGREES)).to_radians();
    let x = -theta.sin();
    let y = theta.cos() * phi.cos();
    let z = theta.cos() * phi.sin();
    let length = (x * x + y * y + z * z).sqrt();
    Vector3::new(
        (x / length) as f32,
        (y / length) as f32,
        (z / length) as f32,
    )
}

/// The moon direction, the negation of [`sun_direction`].
pub fn moon_direction(clock_time: f32, geographic_latitude: f32) -> Vector3 {
    -sun_direction(clock_time, geographic_latitude)
}

/// The sun and moon state for one lighting configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Celestial {
    /// Unit direction from the world toward the sun.
    pub sun_direction: Vector3,
    /// Unit direction from the world toward the moon.
    pub moon_direction: Vector3,
    /// The sun's warm-to-white colour.
    pub sun_color: Color3,
    /// The sun's radiance after brightness and horizon visibility.
    pub sun_radiance: Color3,
    /// The moon's radiance after brightness and horizon visibility.
    pub moon_radiance: Color3,
    /// Visibility of the sun in `[0, 1]`.
    pub sun_visibility: f32,
    /// Visibility of the moon in `[0, 1]`.
    pub moon_visibility: f32,
    /// The moon phase; always `0.75` in this version.
    pub moon_phase: f32,
}

fn sun_colour(direction_y: f32) -> Color3 {
    let warm = Color3::new(1.0, 0.60, 0.30);
    let white = Color3::new(1.0, 1.0, 1.0);
    warm.lerp(white, (direction_y / 0.25).clamp(0.0, 1.0))
}

/// Computes the canonical sun and moon radiance for a clock time and
/// latitude.
pub fn sun_moon(clock_time: f32, geographic_latitude: f32, brightness: f32) -> Celestial {
    let sun_direction = sun_direction(clock_time, geographic_latitude);
    let moon_direction = -sun_direction;
    let sun_visibility = smoothstep(HORIZON_VISIBILITY, 0.0, sun_direction.y);
    let moon_visibility = smoothstep(HORIZON_VISIBILITY, 0.0, moon_direction.y);
    let brightness = finite_or(brightness, 0.0).max(0.0);
    let sun_color = sun_colour(sun_direction.y);
    let sun_radiance = color_scale(sun_color, brightness * sun_visibility);
    let moon_radiance = color_scale(
        Color3::new(0.55, 0.65, 1.00),
        brightness * 0.3 * moon_visibility,
    );
    Celestial {
        sun_direction,
        moon_direction,
        sun_color,
        sun_radiance,
        moon_radiance,
        sun_visibility,
        moon_visibility,
        moon_phase: 0.75,
    }
}

/// Fog parameters.
///
/// `FogStart` and `FogEnd` define the span; between them the factor follows
/// the reference display shader's exponential curve rather than a straight
/// line. See [`Fog::factor`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fog {
    /// The fog colour distant surfaces fade to.
    pub color: Color3,
    /// Distance where fog begins, in studs.
    pub start: f32,
    /// Distance where fog reaches full strength, in studs.
    pub end: f32,
}

impl Default for Fog {
    fn default() -> Self {
        Self {
            color: Color3::new(0.75, 0.75, 0.75),
            start: 0.0,
            end: 100_000.0,
        }
    }
}

impl Fog {
    /// The parameters with the spec's clamps applied: `start` in
    /// `[0, 100000]` and `end` in `[start, 100000]`.
    pub fn normalized(self) -> Self {
        let start = finite_or(self.start, 0.0).clamp(0.0, 100_000.0);
        let end = finite_or(self.end, 100_000.0).clamp(start, 100_000.0);
        Self {
            color: self.color,
            start,
            end,
        }
    }

    /// Coefficients `(scale, start)` of the exponential fog visibility curve.
    ///
    /// The curve is `clamp(exp2(scale * d + start) - tail, 0, 1) / (1 - tail)`
    /// with `tail = 2^-4`, so it is exactly one at `FogStart` and exactly zero
    /// at `FogEnd`. The backend uploads these terms instead of the two
    /// distances, mirroring the reference shader's `FogParams` packing.
    pub fn exponential_terms(self) -> (f32, f32) {
        let normalized = self.normalized();
        let span = normalized.end - normalized.start;
        if span <= 0.0 {
            return (0.0, 0.0);
        }
        // 4 = -log2(1/16), which places the tail exactly at FogEnd.
        let scale = -4.0 / span;
        (scale, -scale * normalized.start)
    }

    /// The fog amount at a Euclidean camera distance, in `[0, 1]`.
    ///
    /// The reference lighting pass computes a *visibility*
    /// `clamp(exp2(scale * distance + start) - 2^-4, 0, 1)` and mixes towards
    /// the fog colour by `1 - visibility`. The normalisation keeps visibility
    /// at one up to `FogStart` instead of leaving the curve's tail there.
    pub fn factor(self, distance: f32) -> f32 {
        let normalized = self.normalized();
        let distance = finite_or(distance, 0.0).max(0.0);
        if normalized.end <= normalized.start {
            return if distance < normalized.start {
                0.0
            } else {
                1.0
            };
        }
        let (scale, start) = self.exponential_terms();
        let tail = 0.0625_f32;
        let raw = (scale * distance + start).exp2() - tail;
        let visibility = (raw / (1.0 - tail)).clamp(0.0, 1.0);
        1.0 - visibility
    }

    /// Blends a linear-radiance colour toward the fog colour.
    pub fn composite(self, color: Color3, distance: f32) -> Color3 {
        color.lerp(self.color, self.factor(distance))
    }
}

/// Atmospheric scattering parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Atmosphere {
    /// Base haze and horizon colour.
    pub color: Color3,
    /// Colour away from the sun.
    pub decay: Color3,
    /// Extinction per 1000 studs, clamped to `[0, 1]`.
    pub density: f32,
    /// Horizon silhouette control, clamped to `[-1, 1]`.
    pub offset: f32,
    /// Sun halo strength, clamped to `[0, 1]`.
    pub glare: f32,
    /// Extra sky and horizon veil, clamped to `[0, 1]`.
    pub haze: f32,
    /// Distance where the atmosphere begins, clamped to `[0, 100000]`.
    pub start_distance: f32,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Self {
            color: Color3::new(0.7843, 0.6667, 0.4235),
            decay: Color3::new(0.3608, 0.2353, 0.0549),
            density: 0.395,
            offset: 0.0,
            glare: 0.0,
            haze: 0.0,
            start_distance: 0.0,
        }
    }
}

impl Atmosphere {
    /// `Density`, clamped to `[0, 1]`.
    pub fn density_clamped(self) -> f32 {
        finite_clamp(self.density, 0.0, 1.0, 0.395)
    }

    /// `Offset`, clamped to `[-1, 1]`.
    pub fn offset_clamped(self) -> f32 {
        finite_clamp(self.offset, -1.0, 1.0, 0.0)
    }

    /// `Glare`, clamped to `[0, 1]`.
    pub fn glare_clamped(self) -> f32 {
        finite_clamp(self.glare, 0.0, 1.0, 0.0)
    }

    /// `Haze`, clamped to `[0, 1]`.
    pub fn haze_clamped(self) -> f32 {
        finite_clamp(self.haze, 0.0, 1.0, 0.0)
    }

    /// `StartDistance`, clamped to `[0, 100000]`.
    pub fn start_distance_clamped(self) -> f32 {
        finite_clamp(self.start_distance, 0.0, 100_000.0, 0.0)
    }

    fn extinction(self, distance: f32) -> f32 {
        let x = (finite_or(distance, 0.0) - self.start_distance_clamped()).max(0.0);
        self.density_clamped() * x / 1000.0
    }

    /// The scatter factor at a Euclidean camera distance.
    pub fn scatter(self, distance: f32) -> f32 {
        let tau = self.extinction(distance);
        ((1.0 - (-tau).exp()) * (1.0 - self.offset_clamped())).clamp(0.0, 1.0)
    }

    /// The atmospheric transmittance `exp(-tau)`.
    pub fn transmittance(self, distance: f32) -> f32 {
        (-self.extinction(distance)).exp()
    }

    /// The atmosphere colour for a camera-to-fragment direction and sun
    /// direction, before the composite blend.
    pub fn colour(self, to_fragment: Vector3, sun_direction: Vector3, distance: f32) -> Color3 {
        let direction = normalized_or_zero(to_fragment);
        let sun = normalized_or_zero(sun_direction);
        let cos_sun = direction.dot(sun);
        let away = 0.5 * (1.0 - cos_sun.max(0.0));
        let decay_mix = away * (self.haze_clamped() + self.glare_clamped()).clamp(0.0, 1.0);
        let mut color = self.color.lerp(self.decay, decay_mix);
        let x = (finite_or(distance, 0.0) - self.start_distance_clamped()).max(0.0);
        let haze = 1.0 - (-self.haze_clamped() * x / 1000.0).exp();
        color = color.lerp(self.color, haze);
        color
    }

    /// Composites atmosphere scattering onto a shaded linear-radiance colour.
    pub fn composite(
        self,
        shaded: Color3,
        fragment: Vector3,
        camera_position: Vector3,
        sun_direction: Vector3,
        sun_color: Color3,
    ) -> Color3 {
        let offset = fragment - camera_position;
        let distance = offset.magnitude();
        let scatter = self.scatter(distance);
        let tint = self.colour(offset, sun_direction, distance);
        let blended = shaded.lerp(tint, scatter);
        let cos_sun = normalized_or_zero(offset)
            .dot(normalized_or_zero(sun_direction))
            .max(0.0);
        let glare = self.glare_clamped() * cos_sun.powf(8.0) * scatter;
        color_add(blended, color_scale(sun_color, glare * 0.25))
    }
}

fn normalized_or_zero(vector: Vector3) -> Vector3 {
    let length = vector.magnitude();
    if length > 1e-6 {
        vector / length
    } else {
        Vector3::ZERO
    }
}

fn component_max(a: Color3, b: Color3) -> Color3 {
    Color3::new(a.r.max(b.r), a.g.max(b.g), a.b.max(b.b))
}

fn add_scalar(color: Color3, amount: f32) -> Color3 {
    Color3::new(color.r + amount, color.g + amount, color.b + amount)
}

/// The `Lighting` service state used by the renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lighting {
    /// Ambient colour in areas occluded from the sky.
    pub ambient: Color3,
    /// Ambient colour in areas open to the sky.
    pub outdoor_ambient: Color3,
    /// Scales the sun and moon radiance.
    pub brightness: f32,
    /// Time of day in hours, in `[0, 24)`.
    pub clock_time: f32,
    /// `GeographicLatitude` in degrees.
    pub geographic_latitude: f32,
    /// Whether sun/moon shadows and the indoor/outdoor ambient split run.
    pub global_shadows: bool,
    /// Shadow blur in `[0, 1]`.
    pub shadow_softness: f32,
    /// Tint added to upward-facing surfaces.
    pub color_shift_top: Color3,
    /// Tint added to downward-facing surfaces.
    pub color_shift_bottom: Color3,
    /// Exposure compensation in `[-5, 5]`.
    pub exposure_compensation: f32,
    /// Sky-derived diffuse ambient scale, `Future`/`Unified` only.
    pub environment_diffuse_scale: f32,
    /// Sky-derived specular scale, `Future`/`Unified` only.
    pub environment_specular_scale: f32,
    /// Scale on ambient occlusion in `[0, 1]`.
    pub ambient_occlusion_intensity: f32,
    /// Persisted lighting tier.
    pub technology: Technology,
    /// Artistic-intent selector.
    pub lighting_style: LightingStyle,
    /// Whether lighting quality is prioritised when the level falls.
    pub prioritize_lighting_quality: bool,
    /// Linear fog.
    pub fog: Fog,
    /// Optional `Atmosphere` that replaces the fog.
    pub atmosphere: Option<Atmosphere>,
    /// Local-light attenuation mode.
    pub light_attenuation: LightAttenuationMode,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            ambient: Color3::new(0.0, 0.0, 0.0),
            outdoor_ambient: Color3::new(0.5, 0.5, 0.5),
            brightness: 1.0,
            clock_time: 14.0,
            geographic_latitude: 41.7333,
            global_shadows: true,
            shadow_softness: 0.2,
            color_shift_top: Color3::new(0.0, 0.0, 0.0),
            color_shift_bottom: Color3::new(0.0, 0.0, 0.0),
            exposure_compensation: 0.0,
            environment_diffuse_scale: 0.0,
            environment_specular_scale: 0.0,
            ambient_occlusion_intensity: 1.0,
            technology: Technology::Compatibility,
            lighting_style: LightingStyle::Realistic,
            prioritize_lighting_quality: true,
            fog: Fog::default(),
            atmosphere: None,
            light_attenuation: LightAttenuationMode::Legacy,
        }
    }
}

/// Free helper: the ambient colour for one fragment.
pub fn ambient_colour(
    ambient: Color3,
    outdoor_ambient: Color3,
    global_shadows: bool,
    occlusion: f32,
) -> Color3 {
    if !global_shadows {
        return ambient;
    }
    let outdoor = component_max(outdoor_ambient, ambient);
    outdoor.lerp(ambient, finite_or(occlusion, 0.0).clamp(0.0, 1.0))
}

/// Free helper: the ambient irradiance before the albedo multiply.
///
/// The result is per-channel clamped at [`AMBIENT_MAXIMUM`], the ceiling the
/// reference shading passes apply before multiplying by the albedo. The sky
/// term from `EnvironmentDiffuseScale` is added by the GPU pass, which owns the
/// procedural sky; this helper covers the ambient colours only.
pub fn ambient_irradiance(
    ambient: Color3,
    outdoor_ambient: Color3,
    global_shadows: bool,
    occlusion: f32,
    ambient_occlusion_intensity: f32,
    ao: f32,
) -> Color3 {
    let scaled = color_scale(
        ambient_colour(ambient, outdoor_ambient, global_shadows, occlusion),
        finite_or(ambient_occlusion_intensity, 1.0).clamp(0.0, 1.0)
            * finite_or(ao, 1.0).clamp(0.0, 1.0),
    );
    Color3::new(
        scaled.r.min(AMBIENT_MAXIMUM),
        scaled.g.min(AMBIENT_MAXIMUM),
        scaled.b.min(AMBIENT_MAXIMUM),
    )
}

/// Free helper: the colour-shift term for a surface normal.
pub fn colour_shift(brightness: f32, top: Color3, bottom: Color3, normal: Vector3) -> Color3 {
    let brightness = finite_or(brightness, 0.0).max(0.0);
    let up = normal.y.max(0.0);
    let down = (-normal.y).max(0.0);
    color_scale(
        color_add(color_scale(top, up), color_scale(bottom, down)),
        brightness * 0.25,
    )
}

impl Lighting {
    /// The effective sun and moon state.
    pub fn celestial(self) -> Celestial {
        sun_moon(self.clock_time, self.geographic_latitude, self.brightness)
    }

    /// The ambient colour after the `Soft` style's `+0.10` and the
    /// GlobalShadows split.
    pub fn ambient_colour(self, occlusion: f32) -> Color3 {
        let boost = if self.lighting_style == LightingStyle::Soft {
            0.10
        } else {
            0.0
        };
        ambient_colour(
            add_scalar(self.ambient, boost),
            add_scalar(self.outdoor_ambient, boost),
            self.global_shadows,
            occlusion,
        )
    }

    /// The ambient irradiance before the albedo multiply.
    pub fn ambient_irradiance(self, occlusion: f32, ao: f32) -> Color3 {
        ambient_irradiance(
            self.ambient,
            self.outdoor_ambient,
            self.global_shadows,
            occlusion,
            self.ambient_occlusion_intensity,
            ao,
        )
    }

    /// The `ColorShift_Top`/`ColorShift_Bottom` term.
    pub fn color_shift(self, normal: Vector3) -> Color3 {
        colour_shift(
            self.brightness,
            self.color_shift_top,
            self.color_shift_bottom,
            normal,
        )
    }

    /// The exposure multiplier `2^ExposureCompensation`.
    pub fn exposure_scale(self) -> f32 {
        crate::post::exposure_scale(self.exposure_compensation)
    }

    /// The fog factor for a distance, using the atmosphere when present.
    pub fn fog_factor(self, distance: f32) -> f32 {
        match self.atmosphere {
            Some(atmosphere) => atmosphere.scatter(distance),
            None => self.fog.factor(distance),
        }
    }

    /// Resolves the tier caps for this lighting state.
    pub fn resolved(self, quality: QualityLevel) -> ResolvedQuality {
        crate::quality::resolve(quality, self.technology)
    }

    /// Copies the property values that affect drawing into a snapshot.
    pub fn snapshot(self, quality: QualityLevel) -> LightingSnapshot {
        let resolved = self.resolved(quality);
        let celestial = self.celestial();
        let boost = if self.lighting_style == LightingStyle::Soft {
            0.10
        } else {
            0.0
        };
        let soft = self.lighting_style == LightingStyle::Soft;
        let specular = resolved.specular && !soft;
        let environment_reflections = resolved.environment_reflections && !soft;
        let shadow_filter_radius = if self.global_shadows
            && matches!(resolved.tier, Technology::ShadowMap | Technology::Future)
            && !(soft && !self.prioritize_lighting_quality)
        {
            1.0 + 7.0 * finite_clamp(self.shadow_softness, 0.0, 1.0, 0.2)
        } else {
            0.0
        };
        let environment_diffuse_scale = if resolved.environment_reflections {
            finite_or(self.environment_diffuse_scale, 0.0).max(0.0)
        } else {
            0.0
        };
        let environment_specular_scale = if resolved.environment_reflections {
            finite_or(self.environment_specular_scale, 0.0).max(0.0)
        } else {
            0.0
        };
        LightingSnapshot {
            ambient: add_scalar(self.ambient, boost),
            outdoor_ambient: add_scalar(self.outdoor_ambient, boost),
            brightness: self.brightness,
            clock_time: self.clock_time,
            geographic_latitude: self.geographic_latitude,
            global_shadows: self.global_shadows,
            shadow_softness: finite_clamp(self.shadow_softness, 0.0, 1.0, 0.2),
            shadow_filter_radius,
            color_shift_top: self.color_shift_top,
            color_shift_bottom: self.color_shift_bottom,
            exposure_compensation: finite_or(self.exposure_compensation, 0.0).clamp(-5.0, 5.0),
            environment_diffuse_scale,
            environment_specular_scale,
            ambient_occlusion_intensity: finite_clamp(
                self.ambient_occlusion_intensity,
                0.0,
                1.0,
                1.0,
            ),
            technology: resolved.tier,
            lighting_style: self.lighting_style,
            prioritize_lighting_quality: self.prioritize_lighting_quality,
            celestial,
            fog: self.fog,
            atmosphere: self.atmosphere,
            attenuation: self.light_attenuation,
            quality: resolved,
            specular,
            environment_reflections,
        }
    }
}

/// The immutable lighting values copied into a render snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightingSnapshot {
    /// Ambient colour after the `Soft` style adjustment.
    pub ambient: Color3,
    /// Outdoor ambient colour after the `Soft` style adjustment.
    pub outdoor_ambient: Color3,
    /// Sun/moon brightness scale.
    pub brightness: f32,
    /// Time of day in hours.
    pub clock_time: f32,
    /// Geographic latitude in degrees.
    pub geographic_latitude: f32,
    /// Whether the shadow pass and ambient split run.
    pub global_shadows: bool,
    /// Clamped shadow softness in `[0, 1]`.
    pub shadow_softness: f32,
    /// Shadow filter radius in texels, or `0` when shadows or blur are off.
    pub shadow_filter_radius: f32,
    /// Upward-facing tint.
    pub color_shift_top: Color3,
    /// Downward-facing tint.
    pub color_shift_bottom: Color3,
    /// Clamped exposure compensation.
    pub exposure_compensation: f32,
    /// Effective sky-diffuse scale, zero outside `Future`.
    pub environment_diffuse_scale: f32,
    /// Effective environment-specular scale, zero outside `Future`.
    pub environment_specular_scale: f32,
    /// Ambient-occlusion scale.
    pub ambient_occlusion_intensity: f32,
    /// Resolved lighting tier.
    pub technology: Technology,
    /// Artistic-intent selector.
    pub lighting_style: LightingStyle,
    /// Whether lighting quality is prioritised.
    pub prioritize_lighting_quality: bool,
    /// Sun and moon directions, colours and radiance.
    pub celestial: Celestial,
    /// Linear fog, ignored when `atmosphere` is present.
    pub fog: Fog,
    /// Atmosphere that replaces the fog.
    pub atmosphere: Option<Atmosphere>,
    /// Local-light attenuation mode.
    pub attenuation: LightAttenuationMode,
    /// The resolved quality caps for this frame.
    pub quality: ResolvedQuality,
    /// Whether PBR specular is enabled.
    pub specular: bool,
    /// Whether environment reflections are enabled.
    pub environment_reflections: bool,
}

impl LightingSnapshot {
    /// The ambient colour for an occlusion factor.
    pub fn ambient_colour(self, occlusion: f32) -> Color3 {
        ambient_colour(
            self.ambient,
            self.outdoor_ambient,
            self.global_shadows,
            occlusion,
        )
    }

    /// The ambient irradiance before the albedo multiply.
    pub fn ambient_irradiance(self, occlusion: f32, ao: f32) -> Color3 {
        ambient_irradiance(
            self.ambient,
            self.outdoor_ambient,
            self.global_shadows,
            occlusion,
            self.ambient_occlusion_intensity,
            ao,
        )
    }

    /// The colour-shift term for a surface normal.
    pub fn color_shift(self, normal: Vector3) -> Color3 {
        colour_shift(
            self.brightness,
            self.color_shift_top,
            self.color_shift_bottom,
            normal,
        )
    }

    /// The exposure multiplier.
    pub fn exposure_scale(self) -> f32 {
        crate::post::exposure_scale(self.exposure_compensation)
    }

    /// The fog factor, using the atmosphere when present.
    pub fn fog_factor(self, distance: f32) -> f32 {
        match self.atmosphere {
            Some(atmosphere) => atmosphere.scatter(distance),
            None => self.fog.factor(distance),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Atmosphere, Fog, LightAttenuationMode, Lighting, sun_direction, sun_moon};
    use rbx_math::Vector3;

    #[test]
    fn default_lighting_matches_spec() {
        let lighting = Lighting::default();
        assert_eq!(lighting.ambient, rbx_math::Color3::new(0.0, 0.0, 0.0));
        assert_eq!(
            lighting.outdoor_ambient,
            rbx_math::Color3::new(0.5, 0.5, 0.5)
        );
        assert_eq!(lighting.light_attenuation, LightAttenuationMode::Legacy);
        assert!(lighting.global_shadows);
        assert_eq!(lighting.shadow_softness, 0.2);
    }

    #[test]
    fn sun_at_noon_on_equator_is_overhead() {
        let direction = sun_direction(12.0, 23.5);
        assert!((direction - Vector3::Y_AXIS).magnitude() < 1e-6);
    }

    #[test]
    fn fog_step_when_end_not_after_start() {
        let fog = Fog {
            start: 500.0,
            end: 100.0,
            ..Fog::default()
        };
        assert_eq!(fog.factor(400.0), 0.0);
        assert_eq!(fog.factor(500.0), 1.0);
    }

    #[test]
    fn atmosphere_defaults_follow_tracker_values() {
        let atmosphere = Atmosphere::default();
        assert_eq!(atmosphere.density, 0.395);
        assert_eq!(atmosphere.haze, 0.0);
        assert_eq!(atmosphere.glare, 0.0);
    }

    #[test]
    fn moon_is_the_negation_of_the_sun() {
        let celestial = sun_moon(14.0, 41.7333, 1.0);
        assert!((celestial.moon_direction + celestial.sun_direction).magnitude() < 1e-6);
    }
}
