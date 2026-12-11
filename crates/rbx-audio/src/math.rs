//! Gain, decibel, Doppler and distance math shared by both audio systems.

use rbx_math::Vector3;

/// Converts a decibel value to a linear amplitude multiplier.
///
/// `a = 10^(dB / 20)`.
#[must_use]
pub fn db_to_amplitude(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Converts a linear amplitude multiplier to decibels.
///
/// `dB = 20 * log10(a)`. A zero or negative amplitude is reported as
/// [`f32::NEG_INFINITY`], the mathematical limit.
#[must_use]
pub fn amplitude_to_db(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        f32::NEG_INFINITY
    } else {
        20.0 * amplitude.log10()
    }
}

/// The speed of sound in metres per second chosen by the spec.
pub const SPEED_OF_SOUND_METRES_PER_SECOND: f32 = 343.0;

/// The minimum and maximum Doppler pitch multipliers.
pub const DOPPLER_MIN: f32 = 1.0 / 16.0;
/// The maximum Doppler pitch multiplier.
pub const DOPPLER_MAX: f32 = 16.0;

/// Computes the Doppler pitch multiplier for a moving emitter and listener.
///
/// `speed_of_sound` is in studs per second, `doppler_scale` is the
/// `SoundService.DopplerScale` exaggeration, and `towards_listener` /
/// `towards_source` are the velocity components along the listener-to-source
/// axis in studs per second.
///
/// The multiplier is `(c + s * towards_source) / (c - s * towards_listener)`,
/// with the denominator floored at `c / 16` and the result clamped to
/// `[1/16, 16]` so that supersonic motion stays finite.
#[must_use]
pub fn doppler_factor(
    speed_of_sound: f32,
    doppler_scale: f32,
    towards_source: f32,
    towards_listener: f32,
) -> f32 {
    if speed_of_sound <= 0.0
        || !speed_of_sound.is_finite()
        || !doppler_scale.is_finite()
        || !towards_source.is_finite()
        || !towards_listener.is_finite()
    {
        return 1.0;
    }
    let numerator = speed_of_sound + doppler_scale * towards_source;
    let denominator =
        (speed_of_sound - doppler_scale * towards_listener).max(speed_of_sound / 16.0);
    (numerator / denominator).clamp(DOPPLER_MIN, DOPPLER_MAX)
}

/// Computes the Doppler pitch multiplier from positions and velocities.
///
/// `listener_position` and `emitter_position` are world positions;
/// `listener_velocity` and `emitter_velocity` are in studs per second.
/// `distance_factor` is `SoundService.DistanceFactor`, the number of studs
/// treated as one metre, and `doppler_scale` is `SoundService.DopplerScale`.
///
/// Returns 1 when the two positions coincide (the direction is undefined) or
/// when any argument is not finite.
#[must_use]
pub fn doppler_from_motion(
    listener_position: Vector3,
    listener_velocity: Vector3,
    emitter_position: Vector3,
    emitter_velocity: Vector3,
    distance_factor: f32,
    doppler_scale: f32,
) -> f32 {
    let offset = emitter_position - listener_position;
    let distance = offset.magnitude();
    if distance <= 0.0 || !distance.is_finite() {
        return 1.0;
    }
    let towards_source = offset.dot(listener_velocity) / distance;
    let towards_listener = -offset.dot(emitter_velocity) / distance;
    doppler_factor(
        SPEED_OF_SOUND_METRES_PER_SECOND * distance_factor,
        doppler_scale,
        towards_source,
        towards_listener,
    )
}

/// The cosine of the angle between `forward` and the direction to `target`.
///
/// Returns 1 (zero angle) when either vector is zero or the target coincides
/// with the origin, and clamps the quotient to `[-1, 1]` so floating-point
/// error cannot make [`f32::acos`] NaN.
#[must_use]
pub fn direction_cosine(forward: Vector3, target: Vector3) -> f32 {
    let forward_length = forward.magnitude();
    let target_length = target.magnitude();
    if forward_length == 0.0 || target_length == 0.0 {
        return 1.0;
    }
    (forward.dot(target) / (forward_length * target_length)).clamp(-1.0, 1.0)
}

/// The angle in degrees between `forward` and the direction to `target`.
///
/// The result lies in `0..=180`; a zero direction is angle 0.
#[must_use]
pub fn angle_degrees(forward: Vector3, target: Vector3) -> f32 {
    direction_cosine(forward, target).acos().to_degrees()
}

/// Euclidean distance between two points.
#[must_use]
pub fn distance(a: Vector3, b: Vector3) -> f32 {
    (b - a).magnitude()
}

/// Constant-power stereo pan gains for a source at `offset`.
///
/// `listener_right` is the listener's right axis and `offset` is the vector
/// from the listener to the source. The lateral component of the source's
/// direction on that axis selects a position on a quarter-circle, so the two
/// gains satisfy `left^2 + right^2 == 1`; a source on the listener's right
/// favours the right channel, one on the left favours the left channel, and a
/// source straight ahead, straight behind, or coincident with the listener is
/// centred. Non-finite or zero inputs return the centre gains.
#[must_use]
pub fn pan_gains(listener_right: Vector3, offset: Vector3) -> (f32, f32) {
    let right_length = listener_right.magnitude();
    let offset_length = offset.magnitude();
    let centre = std::f32::consts::FRAC_PI_4.cos();
    if right_length == 0.0
        || offset_length == 0.0
        || !right_length.is_finite()
        || !offset_length.is_finite()
    {
        return (centre, centre);
    }
    let lateral = (offset.dot(listener_right) / (offset_length * right_length)).clamp(-1.0, 1.0);
    let angle = (lateral + 1.0) * std::f32::consts::FRAC_PI_4;
    (angle.cos(), angle.sin())
}

/// Distance from a point to a solid block's surface.
///
/// `local_point` is the point in the block's local frame and `half_size` the
/// block's half-extents. A point inside the block has distance 0.
#[must_use]
pub fn block_surface_distance(local_point: Vector3, half_size: Vector3) -> f32 {
    let outside = Vector3::new(
        (local_point.x.abs() - half_size.x).max(0.0),
        (local_point.y.abs() - half_size.y).max(0.0),
        (local_point.z.abs() - half_size.z).max(0.0),
    );
    outside.magnitude()
}

/// Distance from a point to a solid sphere's surface, using the smallest
/// half-extent as the radius even when the part is not cubic.
#[must_use]
pub fn ball_surface_distance(local_point: Vector3, half_size: Vector3) -> f32 {
    let radius = half_size.x.min(half_size.y).min(half_size.z);
    (local_point.magnitude() - radius).max(0.0)
}

/// Distance from a point to a solid cylinder's surface.
///
/// The cylinder's axis is the local X axis and `half_size` holds its
/// half-length along X and, in Y and Z, the radius (the smallest of the two is
/// used).
#[must_use]
pub fn cylinder_surface_distance(local_point: Vector3, half_size: Vector3) -> f32 {
    let radius = half_size.y.min(half_size.z);
    let radial = (local_point.y.powi(2) + local_point.z.powi(2)).sqrt();
    let radial_out = (radial - radius).max(0.0);
    let axial_out = (local_point.x.abs() - half_size.x).max(0.0);
    (radial_out.powi(2) + axial_out.powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    #[test]
    fn db_round_trip() {
        approx(db_to_amplitude(0.0), 1.0);
        approx(db_to_amplitude(6.0), 1.995_262);
        approx(db_to_amplitude(-6.0), 0.501_187);
        approx(amplitude_to_db(1.0), 0.0);
        approx(amplitude_to_db(0.5), -6.020_6);
    }

    #[test]
    fn pan_gains_favour_the_matching_side() {
        let right_axis = Vector3::X_AXIS;
        let (left, right) = pan_gains(right_axis, Vector3::new(5.0, 0.0, 0.0));
        assert!(left < 1e-6 && (right - 1.0).abs() < 1e-6);
        let (left, right) = pan_gains(right_axis, Vector3::new(-5.0, 0.0, 0.0));
        assert!((left - 1.0).abs() < 1e-6 && right < 1e-6);
        let (left, right) = pan_gains(right_axis, Vector3::new(0.0, 0.0, -5.0));
        approx(left, right);
        approx(left * left + right * right, 1.0);
        let (left, right) = pan_gains(right_axis, Vector3::ZERO);
        approx(left, std::f32::consts::FRAC_PI_4.cos());
        approx(right, std::f32::consts::FRAC_PI_4.cos());
    }

    #[test]
    fn surface_distances() {
        let half = Vector3::new(1.0, 2.0, 3.0);
        // Inside a block, the distance is 0.
        approx(
            block_surface_distance(Vector3::new(0.5, -1.0, 2.0), half),
            0.0,
        );
        // One stud beyond the X face.
        approx(
            block_surface_distance(Vector3::new(2.0, 0.0, 0.0), half),
            1.0,
        );
        // A sphere with radius 1: 2 studs from the centre is 1 from the surface.
        approx(
            ball_surface_distance(Vector3::new(2.0, 0.0, 0.0), half),
            1.0,
        );
        // A cylinder along X with radius 1 and half-length 2.
        approx(
            cylinder_surface_distance(Vector3::new(0.0, 2.0, 0.0), Vector3::new(2.0, 1.0, 1.0)),
            1.0,
        );
    }

    #[test]
    fn doppler_vectors() {
        let c = SPEED_OF_SOUND_METRES_PER_SECOND;
        // Source moving away from the listener: towards_listener = -34.3.
        approx(doppler_factor(c, 1.0, 0.0, -34.3), 0.909_091);
        // Source moving toward the listener.
        approx(doppler_factor(c, 1.0, 0.0, 34.3), 1.111_111);
        // Listener moving toward the source.
        approx(doppler_factor(c, 1.0, 34.3, 0.0), 1.1);
        // Listener moving away from the source.
        approx(doppler_factor(c, 1.0, -34.3, 0.0), 0.9);
        // DopplerScale = 2 steepens the source-toward case.
        approx(doppler_factor(c, 2.0, 0.0, 34.3), 1.25);
        // Supersonic motion is clamped, never NaN or negative.
        let extreme = doppler_factor(c, 1.0, 0.0, c);
        assert_eq!(extreme, DOPPLER_MAX);
    }
}
