//! Local light sources: range falloff, spot cones and area emitters.
//!
//! `docs/spec/rendering.md` §3.9 defines both attenuation models, the spot
//! cone feather and the `SurfaceLight` area approximation. Lights are plain
//! descriptions; the integration supplies the parent transform, the part size
//! for a surface light and the quality level used to pick the sample count.

use rbx_math::{CFrame, Color3, NormalId, Vector3};

use crate::decal::{face_basis, face_normal_direction};
use crate::lighting::LightAttenuationMode;
use crate::{RenderId, color_scale, finite_clamp, finite_or};

/// The kind of a local light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalLightKind {
    /// `PointLight`: emits in every direction.
    Point,
    /// `SpotLight`: a cone around the parent face axis.
    Spot,
    /// `SurfaceLight` parented to a part: an area emitter over one face.
    SurfacePart,
    /// `SurfaceLight` parented to an attachment: exactly a spot light.
    SurfaceAttachment,
}

impl LocalLightKind {
    /// Maps the light class name if the integration uses one.
    pub fn from_class_name(name: &str) -> Option<Self> {
        match name {
            "PointLight" => Some(Self::Point),
            "SpotLight" => Some(Self::Spot),
            "SurfaceLight" => Some(Self::SurfacePart),
            _ => None,
        }
    }
}

/// The part-local direction of a `NormalId` face.
pub const fn face_direction(face: NormalId) -> Vector3 {
    face_normal_direction(face)
}

/// Clamps a light range into `[0, 120]` studs.
pub fn clamp_light_range(range: f32) -> f32 {
    finite_clamp(range, 0.0, 120.0, 0.0)
}

/// Clamps a light angle into `[0, 180]` degrees.
pub fn clamp_light_angle(angle: f32) -> f32 {
    finite_clamp(angle, 0.0, 180.0, 0.0)
}

/// The number of `SurfaceLight` area samples at a quality level.
///
/// Three-by-three samples at level 8 and above, one at the face centre below.
pub fn surface_light_sample_count(quality_level: u8) -> usize {
    if quality_level >= 8 { 9 } else { 1 }
}

/// The spec's range falloff `w(d)`.
///
/// `Range` is clamped to `[0, 120]`. Both models reach zero at `d = Range`,
/// return `1` at `d = 0` and are clamped to `[0, 1]`.
pub fn falloff(mode: LightAttenuationMode, range: f32, distance: f32) -> f32 {
    let range = clamp_light_range(range);
    if range <= 0.0 {
        return 0.0;
    }
    let distance = finite_or(distance, f32::INFINITY).max(0.0);
    if distance >= range {
        return 0.0;
    }
    let ratio = distance / range;
    match mode {
        LightAttenuationMode::Legacy => {
            let value = 1.0 - ratio * ratio;
            (value * value).clamp(0.0, 1.0)
        }
        LightAttenuationMode::Realistic => {
            if distance <= 0.0 {
                return 1.0;
            }
            let value = 1.0 - ratio.powi(4);
            (value * value / (distance * distance).max(1.0)).clamp(0.0, 1.0)
        }
    }
}

/// The spot cone factor for an angle from the light axis.
///
/// `angle_degrees` is the full apex angle, `theta_radians` the angle between
/// the receiver direction and the axis. The 5-degree feather and the
/// `Angle = 0` → 1-degree pencil are both canonical rustblox choices.
pub fn spot_cone(angle_degrees: f32, theta_radians: f32) -> f32 {
    let angle = clamp_light_angle(angle_degrees).max(1.0);
    let alpha = (angle * 0.5).to_radians();
    let beta = (alpha - 5.0_f32.to_radians()).max(0.0);
    let cos_alpha = alpha.cos();
    let cos_beta = beta.cos();
    let cos_theta = finite_or(theta_radians, std::f32::consts::FRAC_PI_2).cos();
    let denominator = cos_beta - cos_alpha;
    if denominator <= f32::EPSILON {
        return if cos_theta >= cos_alpha { 1.0 } else { 0.0 };
    }
    let t = ((cos_theta - cos_alpha) / denominator).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One light's contribution at a receiver point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LightContribution {
    /// Unit direction from the emitter (or nearest surface point) to the
    /// receiver.
    pub direction: Vector3,
    /// Radiance after colour, brightness, falloff and cone.
    pub radiance: Color3,
}

impl LightContribution {
    /// A contribution with zero radiance.
    pub const ZERO: Self = Self {
        direction: Vector3::ZERO,
        radiance: Color3::new(0.0, 0.0, 0.0),
    };
}

fn direction_or_axis(point: Vector3, origin: Vector3, axis: Vector3) -> Vector3 {
    let offset = point - origin;
    let length = offset.magnitude();
    if length > 1e-6 { offset / length } else { axis }
}

/// A `PointLight`, `SpotLight` or `SurfaceLight` as seen by the renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalLight {
    /// Stable instance id.
    pub id: RenderId,
    /// Light kind.
    pub kind: LocalLightKind,
    /// Whether the light contributes.
    pub enabled: bool,
    /// Radiance multiplier.
    pub brightness: f32,
    /// Linear light colour.
    pub color: Color3,
    /// Whether a local shadow map is requested on a capable tier.
    pub shadows: bool,
    /// Range in studs, clamped to `[0, 120]` for drawing.
    pub range: f32,
    /// Cone apex angle in degrees for spot and surface lights.
    pub angle: f32,
    /// Face that selects the emission axis.
    pub face: NormalId,
    /// Parent part `CFrame`, or the attachment's world `CFrame`.
    pub cframe: CFrame,
    /// Parent part size in studs; used only by a part-parented surface light.
    pub parent_size: Vector3,
}

impl Default for LocalLight {
    fn default() -> Self {
        Self {
            id: RenderId::default(),
            kind: LocalLightKind::Point,
            enabled: true,
            brightness: 1.0,
            color: Color3::new(1.0, 1.0, 1.0),
            shadows: false,
            range: 8.0,
            angle: 90.0,
            face: NormalId::Front,
            cframe: CFrame::IDENTITY,
            parent_size: Vector3::ZERO,
        }
    }
}

impl LocalLight {
    /// The light position in world space.
    pub fn position(self) -> Vector3 {
        self.cframe.position()
    }

    /// The world-space emission axis selected by `face`.
    pub fn axis(self) -> Vector3 {
        self.cframe
            .vector_to_world_space(face_direction(self.face))
            .unit()
    }

    /// The clamped range.
    pub fn range_value(self) -> f32 {
        clamp_light_range(self.range)
    }

    /// The clamped cone angle.
    pub fn angle_value(self) -> f32 {
        clamp_light_angle(self.angle)
    }

    /// The clamped brightness.
    pub fn brightness_value(self) -> f32 {
        finite_clamp(self.brightness, 0.0, 1000.0, 0.0)
    }

    /// The light's radiance at `point`, including falloff and cone.
    ///
    /// `quality_level` is the resolved render quality, used only to choose
    /// the `SurfaceLight` sample count.
    pub fn contribution(
        self,
        mode: LightAttenuationMode,
        point: Vector3,
        quality_level: u8,
    ) -> LightContribution {
        let brightness = self.brightness_value();
        if !self.enabled || brightness <= 0.0 || self.range_value() <= 0.0 {
            return LightContribution::ZERO;
        }
        match self.kind {
            LocalLightKind::Point => {
                let origin = self.position();
                let direction = direction_or_axis(point, origin, self.axis());
                let distance = (point - origin).magnitude();
                let radiance = color_scale(
                    self.color,
                    brightness * falloff(mode, self.range_value(), distance),
                );
                LightContribution {
                    direction,
                    radiance,
                }
            }
            LocalLightKind::Spot | LocalLightKind::SurfaceAttachment => {
                let origin = self.position();
                let axis = self.axis();
                let direction = direction_or_axis(point, origin, axis);
                let distance = (point - origin).magnitude();
                let theta = axis.angle(direction);
                let factor = falloff(mode, self.range_value(), distance)
                    * spot_cone(self.angle_value(), theta);
                LightContribution {
                    direction,
                    radiance: color_scale(self.color, brightness * factor),
                }
            }
            LocalLightKind::SurfacePart => {
                self.surface_contribution(mode, point, quality_level, brightness)
            }
        }
    }

    fn surface_contribution(
        self,
        mode: LightAttenuationMode,
        point: Vector3,
        quality_level: u8,
        brightness: f32,
    ) -> LightContribution {
        let basis = face_basis(self.face, self.parent_size);
        let fractions: &[f32] = if surface_light_sample_count(quality_level) >= 9 {
            &[0.25, 0.5, 0.75]
        } else {
            &[0.5]
        };
        let normal = self.axis();
        let mut total = 0.0_f32;
        let mut count = 0_usize;
        for &u in fractions {
            for &v in fractions {
                let local = basis.corner
                    + basis.u_axis * (basis.u_size * u)
                    + basis.v_axis * (basis.v_size * v);
                let origin = self.cframe * local;
                let direction = direction_or_axis(point, origin, normal);
                let distance = (point - origin).magnitude();
                let theta = normal.angle(direction);
                total += falloff(mode, self.range_value(), distance)
                    * spot_cone(self.angle_value(), theta);
                count += 1;
            }
        }
        if count == 0 {
            return LightContribution::ZERO;
        }
        // The reported direction comes from the closest point on the face, so
        // the receiver's diffuse term sees a stable emitter location.
        let local_point = self.cframe.point_to_object_space(point);
        let coordinates = crate::decal::face_coordinates(basis, local_point);
        let u = (coordinates.x / basis.u_size.max(0.001)).clamp(0.0, 1.0);
        let v = (coordinates.y / basis.v_size.max(0.001)).clamp(0.0, 1.0);
        let closest =
            basis.corner + basis.u_axis * (basis.u_size * u) + basis.v_axis * (basis.v_size * v);
        let origin = self.cframe * closest;
        LightContribution {
            direction: direction_or_axis(point, origin, normal),
            radiance: color_scale(self.color, brightness * total / count as f32),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LocalLight, LocalLightKind, falloff, spot_cone};
    use crate::lighting::LightAttenuationMode;

    #[test]
    fn legacy_falloff_endpoints() {
        assert_eq!(falloff(LightAttenuationMode::Legacy, 16.0, 0.0), 1.0);
        assert_eq!(falloff(LightAttenuationMode::Legacy, 16.0, 16.0), 0.0);
        assert_eq!(falloff(LightAttenuationMode::Legacy, 0.0, 0.0), 0.0);
        assert_eq!(falloff(LightAttenuationMode::Legacy, 200.0, 120.0), 0.0);
    }

    #[test]
    fn zero_angle_spot_is_a_one_degree_pencil() {
        assert_eq!(spot_cone(0.0, 0.0), 1.0);
        assert_eq!(spot_cone(0.0, 2.0_f32.to_radians()), 0.0);
    }

    #[test]
    fn surface_light_sample_count_depends_on_quality() {
        assert_eq!(super::surface_light_sample_count(7), 1);
        assert_eq!(super::surface_light_sample_count(8), 9);
    }

    #[test]
    fn contribution_zero_when_disabled() {
        let mut light = LocalLight {
            kind: LocalLightKind::Point,
            ..LocalLight::default()
        };
        light.enabled = false;
        let contribution = light.contribution(
            LightAttenuationMode::Legacy,
            rbx_math::Vector3::new(1.0, 0.0, 0.0),
            10,
        );
        assert_eq!(contribution.radiance, zero());
    }

    fn zero() -> rbx_math::Color3 {
        rbx_math::Color3::new(0.0, 0.0, 0.0)
    }
}
