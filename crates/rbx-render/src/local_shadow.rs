//! Local-light shadow maps: budget, light selection and shared constants.
//!
//! `docs/spec/rendering.md` §3.9.6 and `docs/spec/render.md` §2.7 describe the
//! model. A `PointLight` or `SpotLight` with `Shadows = true` casts into its
//! own EVSM map on a `Future`-capable tier: six cube faces for a point light
//! and one perspective map for a spot light. The maps live in one texture
//! array (six layers per slot) and the lighting shaders reconstruct
//! visibility with the Chebyshev bound of `ShadowEvsmHBlurDFS` /
//! `ShadowEvsmVBlurLFS`.
//!
//! Only the nearest [`MAX_LOCAL_SHADOW_LIGHTS`] shadow-casting lights get a
//! slot. `LocalShadowBudget` carries the per-frame bound and the map size the
//! quality level allows.

use rbx_math::Vector3;

use crate::local_light::{LocalLight, LocalLightKind};
use crate::quality::ResolvedQuality;

/// The maximum number of local lights that may cast a shadow map in one
/// frame. Lights are ordered by distance to the camera focus and the nearest
/// ones win; the rest keep their unshadowed contribution.
pub const MAX_LOCAL_SHADOW_LIGHTS: usize = 2;

/// The number of cube faces a point light renders. A spot light renders one.
pub const LOCAL_SHADOW_FACES: usize = 6;

/// The texture-array stride between two local shadow slots.
pub const LOCAL_SHADOW_LAYERS_PER_SLOT: usize = LOCAL_SHADOW_FACES;

/// The largest texture-array layer index a frame can use.
pub const LOCAL_SHADOW_LAYERS: usize = MAX_LOCAL_SHADOW_LIGHTS * LOCAL_SHADOW_LAYERS_PER_SLOT;

/// The local shadow map resolution below quality level 18.
pub const LOCAL_SHADOW_MAP_SIZE_LOW: u32 = 256;
/// The local shadow map resolution at quality level 18 and above.
pub const LOCAL_SHADOW_MAP_SIZE_HIGH: u32 = 512;

/// The largest separable blur radius, in texels, that the local shadow pass
/// applies. `Lighting.ShadowSoftness` scales the radius up to this cap.
pub const LOCAL_SHADOW_MAX_BLUR_RADIUS: u32 = 4;

/// The positive EVSM exponent, applied to the depth remapped to `[-1, 1]`.
///
/// The moment is `exp2(7 * (2 * depth - 1))`, so the largest moment is `128`
/// and its square `16384`, inside the `Rg16Float` range. In natural-exponential
/// terms this is `exp(4.85 * d)`, the same family as the reference's
/// `exp(evsmPosExp * d)` warp (`ShadowEvsmHBlurDFS_*`).
pub const LOCAL_EVSM_POSITIVE_EXPONENT: f32 = 7.0;

/// The receiver-relative variance floor of the local EVSM bound.
///
/// `render.md` §2.7 records the reference form: the floor is
/// `(evsmPosExp * bias * receiverMoment)^2`. The value is rustblox's choice
/// inside that family; it trades acne against contact hardening.
pub const LOCAL_SHADOW_VARIANCE_BIAS: f32 = 0.006;

/// The normal offset, in studs, applied to a local shadow receiver.
///
/// It is small enough that a contact shadow stays attached to its caster
/// (peter-panning stays under a tenth of a stud) while removing the
/// self-shadowing acne a pure depth bias leaves on curved and normal-mapped
/// surfaces.
pub const LOCAL_SHADOW_NORMAL_BIAS: f32 = 0.02;

/// The depth bias subtracted from a receiver's NDC depth before the EVSM
/// moment is evaluated, in the `[0, 1]` shadow-map depth range.
pub const LOCAL_SHADOW_DEPTH_BIAS: f32 = 0.0015;

/// The near plane of a local shadow projection, in studs.
pub const LOCAL_SHADOW_NEAR: f32 = 0.05;

/// The largest spot half-angle a shadow map covers.
///
/// A spot's `Angle` is clamped to `[0, 180]` for lighting; a projection that
/// wide would waste most of its texels. Beyond this cap the cone's outer
/// feather is outside the map, where the shader treats the receiver as lit.
pub const LOCAL_SPOT_MAX_HALF_ANGLE_DEGREES: f32 = 70.0;

/// The cube-face directions in layer order: `+X, -X, +Y, -Y, +Z, -Z`.
///
/// The order matches `local_shadow_face` in `common.wgsl`; a point light
/// renders six faces and the shader selects one by the receiver direction.
pub const LOCAL_SHADOW_FACE_DIRECTIONS: [Vector3; LOCAL_SHADOW_FACES] = [
    Vector3::new(1.0, 0.0, 0.0),
    Vector3::new(-1.0, 0.0, 0.0),
    Vector3::new(0.0, 1.0, 0.0),
    Vector3::new(0.0, -1.0, 0.0),
    Vector3::new(0.0, 0.0, 1.0),
    Vector3::new(0.0, 0.0, -1.0),
];

/// The local shadow resources a quality level allows for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalShadowBudget {
    /// Number of lights that may own a slot, at most
    /// [`MAX_LOCAL_SHADOW_LIGHTS`].
    pub max_lights: usize,
    /// Width and height of each face in texels.
    pub map_size: u32,
    /// Separable blur radius in texels, in `1..=LOCAL_SHADOW_MAX_BLUR_RADIUS`.
    pub blur_radius: u32,
}

impl LocalShadowBudget {
    /// Resolves the budget for a tier and `ShadowSoftness`.
    ///
    /// Returns `None` when the tier does not support local-light shadows, so
    /// a frame with the feature off allocates and renders nothing.
    pub fn resolve(quality: &ResolvedQuality, shadow_softness: f32) -> Option<Self> {
        if !quality.local_light_shadows {
            return None;
        }
        let map_size = if quality.quality_level >= 18 {
            LOCAL_SHADOW_MAP_SIZE_HIGH
        } else {
            LOCAL_SHADOW_MAP_SIZE_LOW
        };
        let softness = if shadow_softness.is_finite() {
            shadow_softness.clamp(0.0, 1.0)
        } else {
            0.2
        };
        let radius = (1.0 + 7.0 * softness).round() as u32;
        Some(Self {
            max_lights: MAX_LOCAL_SHADOW_LIGHTS,
            map_size,
            blur_radius: radius.clamp(1, LOCAL_SHADOW_MAX_BLUR_RADIUS),
        })
    }
}

/// Whether one light can own a local shadow slot.
pub fn casts_local_shadow(light: &LocalLight) -> bool {
    light.enabled
        && light.shadows
        && light.brightness_value() > 0.0
        && light.range_value() > 0.0
        && matches!(light.kind, LocalLightKind::Point | LocalLightKind::Spot)
}

/// The number of faces a shadow slot renders for a light kind.
pub fn face_count(kind: LocalLightKind) -> usize {
    match kind {
        LocalLightKind::Point => LOCAL_SHADOW_FACES,
        LocalLightKind::Spot => 1,
        LocalLightKind::SurfacePart | LocalLightKind::SurfaceAttachment => 0,
    }
}

/// Selects the nearest shadow-casting lights, in slot order.
///
/// `focus` is the camera's focus point, as for the sun shadow. Only
/// `PointLight` and `SpotLight` instances with `Shadows` set are eligible;
/// ties keep the snapshot order, and at most `budget.max_lights` indices are
/// returned.
pub fn select_lights(
    lights: &[LocalLight],
    focus: Vector3,
    budget: LocalShadowBudget,
) -> Vec<usize> {
    let cap = budget.max_lights.min(MAX_LOCAL_SHADOW_LIGHTS);
    let mut candidates: Vec<(f32, usize)> = lights
        .iter()
        .enumerate()
        .filter(|(_, light)| casts_local_shadow(light))
        .map(|(index, light)| {
            let offset = light.position() - focus;
            (offset.dot(offset), index)
        })
        .collect();
    candidates.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
    });
    candidates.truncate(cap);
    candidates.into_iter().map(|(_, index)| index).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        LOCAL_SHADOW_MAX_BLUR_RADIUS, LocalShadowBudget, MAX_LOCAL_SHADOW_LIGHTS,
        casts_local_shadow, face_count, select_lights,
    };
    use crate::local_light::{LocalLight, LocalLightKind};
    use crate::quality::{QualityLevel, Technology, resolve};
    use rbx_math::{CFrame, Color3, Vector3};

    fn budget() -> LocalShadowBudget {
        LocalShadowBudget {
            max_lights: MAX_LOCAL_SHADOW_LIGHTS,
            map_size: 256,
            blur_radius: 2,
        }
    }

    fn point(x: f32, shadows: bool) -> LocalLight {
        LocalLight {
            kind: LocalLightKind::Point,
            shadows,
            cframe: CFrame::new(x, 0.0, 0.0),
            range: 30.0,
            ..LocalLight::default()
        }
    }

    #[test]
    fn budget_is_none_outside_future_and_resolves_size_by_quality() {
        let shadow_map = resolve(QualityLevel(14), Technology::ShadowMap);
        assert_eq!(LocalShadowBudget::resolve(&shadow_map, 0.2), None);
        let low = resolve(QualityLevel(14), Technology::Future);
        let high = resolve(QualityLevel(18), Technology::Future);
        let low_budget = LocalShadowBudget::resolve(&low, 0.2).unwrap();
        let high_budget = LocalShadowBudget::resolve(&high, 0.2).unwrap();
        assert_eq!(low_budget.map_size, super::LOCAL_SHADOW_MAP_SIZE_LOW);
        assert_eq!(high_budget.map_size, super::LOCAL_SHADOW_MAP_SIZE_HIGH);
        assert_eq!(low_budget.max_lights, MAX_LOCAL_SHADOW_LIGHTS);
    }

    #[test]
    fn softness_scales_the_blur_radius_within_the_cap() {
        let quality = resolve(QualityLevel(21), Technology::Future);
        let radius = |softness| {
            LocalShadowBudget::resolve(&quality, softness)
                .unwrap()
                .blur_radius
        };
        assert_eq!(radius(0.0), 1);
        assert_eq!(radius(0.2), 2);
        assert_eq!(radius(1.0), LOCAL_SHADOW_MAX_BLUR_RADIUS);
        assert_eq!(radius(f32::NAN), 2);
    }

    #[test]
    fn only_enabled_point_and_spot_lights_with_shadows_are_eligible() {
        assert!(casts_local_shadow(&point(0.0, true)));
        let mut disabled = point(0.0, true);
        disabled.enabled = false;
        assert!(!casts_local_shadow(&disabled));
        let mut no_shadows = point(0.0, false);
        no_shadows.shadows = false;
        assert!(!casts_local_shadow(&no_shadows));
        let mut dark = point(0.0, true);
        dark.brightness = 0.0;
        assert!(!casts_local_shadow(&dark));
        let spot = LocalLight {
            kind: LocalLightKind::Spot,
            shadows: true,
            ..LocalLight::default()
        };
        assert!(casts_local_shadow(&spot));
        let surface = LocalLight {
            kind: LocalLightKind::SurfacePart,
            shadows: true,
            ..LocalLight::default()
        };
        assert!(!casts_local_shadow(&surface));
        assert_eq!(face_count(LocalLightKind::Point), 6);
        assert_eq!(face_count(LocalLightKind::Spot), 1);
        assert_eq!(face_count(LocalLightKind::SurfacePart), 0);
    }

    #[test]
    fn selection_keeps_the_nearest_lights_and_caps_the_count() {
        let lights = vec![
            point(20.0, true),
            point(5.0, true),
            point(10.0, false),
            point(-2.0, true),
            point(1.0, true),
        ];
        let selected = select_lights(&lights, Vector3::ZERO, budget());
        assert_eq!(selected, vec![4, 3]);
        let one = LocalShadowBudget {
            max_lights: 1,
            ..budget()
        };
        assert_eq!(select_lights(&lights, Vector3::ZERO, one), vec![4]);
    }

    #[test]
    fn selection_orders_by_the_focus_point_and_is_stable() {
        let lights = vec![
            LocalLight {
                kind: LocalLightKind::Point,
                shadows: true,
                cframe: CFrame::new(10.0, 0.0, 0.0),
                ..LocalLight::default()
            },
            LocalLight {
                kind: LocalLightKind::Point,
                shadows: true,
                cframe: CFrame::new(100.0, 0.0, 0.0),
                ..LocalLight::default()
            },
            LocalLight {
                kind: LocalLightKind::Point,
                shadows: true,
                cframe: CFrame::new(97.0, 0.0, 0.0),
                ..LocalLight::default()
            },
        ];
        let focus = Vector3::new(95.0, 0.0, 0.0);
        assert_eq!(
            select_lights(&lights, focus, budget()),
            vec![2, 1],
            "nearest to the focus wins"
        );
    }

    #[test]
    fn a_black_light_still_owns_a_slot_when_other_rules_hold() {
        let light = LocalLight {
            kind: LocalLightKind::Spot,
            shadows: true,
            color: Color3::new(0.0, 0.0, 0.0),
            ..LocalLight::default()
        };
        assert!(casts_local_shadow(&light));
    }
}
