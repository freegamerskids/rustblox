//! The reference sky-face tint gradient.
//!
//! The reference's `SkyVS`/`AdvSkyVS` multiply each skybox face by a
//! vertical two-colour gradient before the fragment shader gamma-2 decodes
//! it:
//!
//! ```text
//! vertex = face * mix(bottom, top, clamp(world_y / 1700, 0, 1))
//! ```
//!
//! The two colours are sampled from two time-of-day colour sequences, the
//! upper sequence driving the top of the sky and the lower sequence the
//! bottom. `docs/spec/render.md` §2.11 records the recovered keyframes and
//! their evidence; this module is their CPU evaluation. The pinned client
//! scales the sequence's night-ambient keyframes by its sky brightness
//! parameter, so each keyframe is stored as a fixed base plus a coefficient
//! multiplied by `Lighting.Brightness`.

use rbx_math::Color3;

use crate::finite_or;

/// One keyframe of a sky tint sequence.
#[derive(Debug, Clone, Copy)]
struct Key {
    /// Clock time in hours.
    hour: f32,
    /// The part that does not depend on brightness.
    base: [f32; 3],
    /// The part multiplied by `Lighting.Brightness` (the night ambient).
    night: [f32; 3],
}

impl Key {
    /// The colour at a brightness scale.
    fn colour(self, brightness: f32) -> [f32; 3] {
        [
            self.base[0] + self.night[0] * brightness,
            self.base[1] + self.night[1] * brightness,
            self.base[2] + self.night[2] * brightness,
        ]
    }
}

const fn key(hour: f32, base: [f32; 3], night: [f32; 3]) -> Key {
    Key { hour, base, night }
}

/// The upper sequence: it tints the top of the sky.
const TOP: &[Key] = &[
    key(0.0, [0.0; 3], [0.2, 0.2, 0.2]),
    key(4.0, [0.0; 3], [0.1, 0.1, 0.1]),
    key(5.0, [0.07, 0.07, 0.1], [0.1, 0.1, 0.1]),
    key(5.5, [0.2, 0.15, 0.01], [0.1, 0.1, 0.1]),
    key(6.0, [0.2, 0.15, 0.01], [0.1, 0.1, 0.1]),
    key(6.5, [1.0, 1.0, 1.0], [0.0; 3]),
    key(17.5, [1.0, 1.0, 0.4], [0.0, 0.0, 0.1]),
    key(18.0, [0.2, 0.05, 0.0], [0.1, 0.1, 0.1]),
    key(18.333_33, [0.0; 3], [0.1, 0.1, 0.1]),
    key(24.0, [0.0; 3], [0.2, 0.2, 0.2]),
];

/// The lower sequence: it tints the bottom of the sky.
const BOTTOM: &[Key] = &[
    key(0.0, [0.0; 3], [0.1, 0.1, 0.1]),
    key(3.0, [0.0; 3], [0.2, 0.2, 0.2]),
    key(4.0, [0.2, 0.15, 0.28], [0.0; 3]),
    key(5.5, [0.4, 0.3, 0.3], [0.0; 3]),
    key(6.0, [0.3, 0.2, 0.3], [0.0; 3]),
    key(6.5, [1.0, 1.0, 1.0], [0.0; 3]),
    key(17.5, [1.0, 1.0, 1.0], [0.0; 3]),
    key(18.0, [0.4, 0.3, 0.2], [0.0; 3]),
    key(18.333_33, [0.3, 0.2, 0.3], [0.0; 3]),
    key(20.0, [0.3, 0.2, 0.3], [0.0; 3]),
    key(21.0, [0.0; 3], [0.2, 0.2, 0.2]),
    key(24.0, [0.0; 3], [0.1, 0.1, 0.1]),
];

/// The top and bottom sky tint colours at one clock time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyTint {
    /// The colour at the zenith (`clamp(y, 0, 1) == 1`).
    pub top: Color3,
    /// The colour at or below the horizon (`clamp(y, 0, 1) == 0`).
    pub bottom: Color3,
}

/// Evaluates one sequence at a clock time, in hours.
fn sample(keys: &[Key], clock_time: f32, brightness: f32) -> [f32; 3] {
    let hour = finite_or(clock_time, 12.0).rem_euclid(24.0);
    let first = keys[0];
    if hour <= first.hour {
        return first.colour(brightness);
    }
    for pair in keys.windows(2) {
        let [left, right] = [pair[0], pair[1]];
        if hour <= right.hour {
            let span = right.hour - left.hour;
            let t = if span > 0.0 {
                ((hour - left.hour) / span).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let a = left.colour(brightness);
            let b = right.colour(brightness);
            return [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ];
        }
    }
    keys[keys.len() - 1].colour(brightness)
}

/// The reference sky tint at a clock time and brightness.
///
/// `clock_time` is in hours; values are wrapped to `[0, 24)`. `brightness` is
/// `Lighting.Brightness` and scales only the sequences' night-ambient
/// keyframes, as the pinned client's sky-colour compute does.
pub fn sky_tint(clock_time: f32, brightness: f32) -> SkyTint {
    let brightness = finite_or(brightness, 1.0).max(0.0);
    let top = sample(TOP, clock_time, brightness);
    let bottom = sample(BOTTOM, clock_time, brightness);
    SkyTint {
        top: Color3::new(top[0], top[1], top[2]),
        bottom: Color3::new(bottom[0], bottom[1], bottom[2]),
    }
}

/// The tint at one elevation: the `SkyVS` mix by `clamp(world_y / 1700)`.
///
/// A direction's `y` is the normalised world height on the reference's sky
/// dome, so the mix weight is `clamp(direction.y, 0, 1)`; everything at or
/// below the horizon takes the bottom colour.
pub fn tint_at(top: Color3, bottom: Color3, elevation: f32) -> Color3 {
    let t = finite_or(elevation, 0.0).clamp(0.0, 1.0);
    Color3::new(
        bottom.r + (top.r - bottom.r) * t,
        bottom.g + (top.g - bottom.g) * t,
        bottom.b + (top.b - bottom.b) * t,
    )
}

#[cfg(test)]
mod tests {
    use super::{sky_tint, tint_at};

    fn close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-5,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn keyframes_match_the_reference_sequences() {
        let morning = sky_tint(6.5, 1.0);
        close(morning.top.r, 1.0);
        close(morning.top.g, 1.0);
        close(morning.top.b, 1.0);
        close(morning.bottom.r, 1.0);
        close(morning.bottom.g, 1.0);
        close(morning.bottom.b, 1.0);

        // The upper sequence reaches (1, 1, 0.4) at 17:30 and stays white
        // in red and green across the day; the lower sequence is white from
        // 06:30 to 17:30.
        let afternoon = sky_tint(14.0, 1.0);
        close(afternoon.top.r, 1.0);
        close(afternoon.top.g, 1.0);
        close(afternoon.top.b, 1.0 - 0.5 * (14.0 - 6.5) / 11.0);
        close(afternoon.bottom.r, 1.0);

        let midnight = sky_tint(0.0, 1.0);
        close(midnight.top.r, 0.2);
        close(midnight.top.g, 0.2);
        close(midnight.top.b, 0.2);
        close(midnight.bottom.r, 0.1);
        close(midnight.bottom.g, 0.1);
        close(midnight.bottom.b, 0.1);
    }

    #[test]
    fn keyframes_combine_the_base_and_night_colours() {
        let pre_dawn = sky_tint(5.0, 1.0);
        close(pre_dawn.top.r, 0.17);
        close(pre_dawn.top.g, 0.17);
        close(pre_dawn.top.b, 0.2);

        let sunset = sky_tint(17.5, 1.0);
        close(sunset.top.r, 1.0);
        close(sunset.top.g, 1.0);
        close(sunset.top.b, 0.5);
        close(sunset.bottom.r, 1.0);
    }

    #[test]
    fn dawn_keyframes_interpolate_between_the_reference_values() {
        let dawn = sky_tint(5.5, 1.0);
        close(dawn.top.r, 0.3);
        close(dawn.top.g, 0.25);
        close(dawn.top.b, 0.11);
        close(dawn.bottom.r, 0.4);
        close(dawn.bottom.g, 0.3);
        close(dawn.bottom.b, 0.3);
    }

    #[test]
    fn tint_gradient_matches_the_mix_at_three_elevations() {
        let tint = sky_tint(5.5, 1.0);
        let horizon = tint_at(tint.top, tint.bottom, 0.0);
        close(horizon.r, 0.4);
        close(horizon.g, 0.3);
        close(horizon.b, 0.3);

        let mid = tint_at(tint.top, tint.bottom, 0.5);
        close(mid.r, 0.35);
        close(mid.g, 0.275);
        close(mid.b, 0.205);

        let zenith = tint_at(tint.top, tint.bottom, 1.0);
        close(zenith.r, 0.3);
        close(zenith.g, 0.25);
        close(zenith.b, 0.11);
    }

    #[test]
    fn brightness_scales_only_the_night_ambient() {
        let dim = sky_tint(0.0, 0.5);
        close(dim.top.r, 0.1);
        close(dim.bottom.r, 0.05);
        let morning = sky_tint(6.5, 0.5);
        close(morning.top.r, 1.0);
        close(morning.bottom.r, 1.0);
    }

    #[test]
    fn clock_time_wraps_and_is_finite() {
        let wrapped = sky_tint(26.0, 1.0);
        let midnight = sky_tint(2.0, 1.0);
        close(wrapped.top.r, midnight.top.r);
        let fallback = sky_tint(f32::NAN, 1.0);
        let noon = sky_tint(12.0, 1.0);
        close(fallback.top.r, noon.top.r);
        close(fallback.bottom.b, noon.bottom.b);
    }
}
