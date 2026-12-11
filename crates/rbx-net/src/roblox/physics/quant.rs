//! Quantisation of the physics channel's CFrame, velocity and motor payloads.
//!
//! The property CFrame codec of section 9.3 must not be reused here: `0x85`
//! uses a per-component position scale, a quaternion rotation, a compact
//! velocity triple and a 10-bit motor rotation. The decoders follow
//! `docs/spec/net-application-roblox.md` section 12.3.
//!
//! # Published masks
//!
//! The section 12.3 formula writes the two rotation components in `v2` with
//! `0x1FFFF` (17-bit) masks while the same word carries the two-bit mode at
//! bits 30-31. Those fields overlap, so a literal reading cannot round-trip an
//! arbitrary rotation and cannot decode the section's own T12 vector (mode 3,
//! `v2 = 0xC0000000`, described as three zero components). This module uses
//! the non-overlapping reading that reproduces T12: `c0` is the 16-bit word
//! `v1`, and `c1`/`c2` are 15-bit fields at bits 15-29 and 0-14 of `v2`. The
//! three-field largest-position branch has the same overlap; it is read as
//! 21 bits in `v1` and 10 more bits in `v2`. Both choices are
//! `[INFERENCE]` and isolated here so a capture can replace them.

use rbx_math::{CFrame, Vector3};
use rbx_raknet::wire::{Reader, Writer};

use super::PhysicsError;

/// The reciprocal position scales documented for the three branches.
const POSITION_UNITS_11: f64 = 1024.0;
/// 1 / 65,536.
const POSITION_UNITS_17: f64 = 65_536.0;
/// 1 / 2,097,152.
const POSITION_UNITS_22: f64 = 2_097_152.0;
/// The rotation component scale, `16383 * sqrt(2)`.
const ROTATION_SCALE: f64 = 16_383.0 * std::f64::consts::SQRT_2;
/// The motor rotation component scale, `511 * sqrt(2)`.
const MOTOR_SCALE: f64 = 511.0 * std::f64::consts::SQRT_2;
/// Velocity units per scaled unit.
const VELOCITY_UNITS: f64 = 2048.0;

/// One motor transform: an optional position and an optional orientation.
///
/// Motors model moving parts such as wheels. A server that does not simulate
/// them sends no motor records.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motor {
    /// The quantised motor position, when the position bit is set.
    pub position: Option<Vector3>,
    /// The quantised motor orientation, when the rotation bit is set.
    ///
    /// Only the rotation is transmitted. The position comes from
    /// [`Motor::position`].
    pub rotation: Option<CFrame>,
}

impl Motor {
    /// A motor with neither field present; it transmits one flags byte only.
    pub const EMPTY: Self = Self {
        position: None,
        rotation: None,
    };
}

/// The largest position error the channel can produce for `position`.
///
/// This is half the selected branch's quantum. It is useful to size a test
/// tolerance or an interpolation snap.
pub fn position_error_bound(position: Vector3) -> f32 {
    let max_abs = component_max(position);
    match choose_position_exponent(max_abs) {
        Some(exp) => {
            let (_, units) = position_branch(exp);
            0.5 * 2f64.powi(i32::from(exp)) as f32 / units as f32
        }
        None => f32::INFINITY,
    }
}

/// The largest velocity error the channel can produce for `velocity`.
pub fn velocity_error_bound(velocity: Vector3) -> f32 {
    let max_abs = component_max(velocity);
    match choose_velocity_exponent(max_abs) {
        Some(exp) => 0.5 * 2f64.powi(i32::from(exp)) as f32 / VELOCITY_UNITS as f32,
        None => f32::INFINITY,
    }
}

/// Writes one physics position: flags byte, then branch-dependent words.
///
/// # Errors
///
/// Returns [`PhysicsError::NonFinite`] for a NaN or infinite component and
/// [`PhysicsError::OutOfRange`] when the position exceeds the largest branch.
pub fn encode_position(position: Vector3, writer: &mut Writer) -> Result<(), PhysicsError> {
    check_finite3(position, "position")?;
    let max_abs = component_max(position);
    let exp =
        choose_position_exponent(max_abs).ok_or(PhysicsError::OutOfRange { field: "position" })?;
    let (bits, units) = position_branch(exp);
    let x = quantise(position.x, exp, bits, units, "position")?;
    let y = quantise(position.y, exp, bits, units, "position")?;
    let z = quantise(position.z, exp, bits, units, "position")?;
    let flags = (exp << 3) | (u8::from(x < 0) << 2) | (u8::from(y < 0) << 1) | u8::from(z < 0);
    writer.u8(flags);
    match bits {
        11 => {
            let words =
                ((x as u32) & 0x3FF) << 20 | ((y as u32) & 0x3FF) << 10 | ((z as u32) & 0x3FF);
            writer.u32_be(words);
        }
        17 => {
            writer.u16_be(x as u16);
            writer.u16_be(y as u16);
            writer.u16_be(z as u16);
        }
        _ => {
            // The largest branch stores x's 21 magnitude bits in v1 bits
            // 11-31, y's low 11 bits in v1 bits 0-10 and its high 10 bits in
            // v2 bits 21-30, and z's 21 magnitude bits in v2 bits 0-20.
            let ux = (x as u32) & 0x1F_FFFF;
            let uy = (y as u32) & 0x1F_FFFF;
            let uz = (z as u32) & 0x1F_FFFF;
            let v1 = (ux << 11) | (uy & 0x7FF);
            let v2 = ((uy >> 11) & 0x3FF) << 21 | uz;
            writer.u32_be(v1);
            writer.u32_be(v2);
        }
    }
    Ok(())
}

/// Reads one physics position.
///
/// # Errors
///
/// Returns [`PhysicsError::Truncated`] when a required word is absent.
pub fn decode_position(reader: &mut Reader<'_>) -> Result<Vector3, PhysicsError> {
    let flags = reader.u8()?;
    let exp = flags >> 3;
    let (bits, units) = position_branch(exp);
    let sign_x = i64::from((flags >> 2) & 1);
    let sign_y = i64::from((flags >> 1) & 1);
    let sign_z = i64::from(flags & 1);
    let (x, y, z) = match bits {
        11 => {
            let packed = reader.u32_be()?;
            (
                sign_extend((sign_x << 10) | i64::from((packed >> 20) & 0x3FF), 11),
                sign_extend((sign_y << 10) | i64::from((packed >> 10) & 0x3FF), 11),
                sign_extend((sign_z << 10) | i64::from(packed & 0x3FF), 11),
            )
        }
        17 => (
            sign_extend((sign_x << 16) | i64::from(reader.u16_be()?), 17),
            sign_extend((sign_y << 16) | i64::from(reader.u16_be()?), 17),
            sign_extend((sign_z << 16) | i64::from(reader.u16_be()?), 17),
        ),
        _ => {
            let v1 = reader.u32_be()?;
            let v2 = reader.u32_be()?;
            let magnitude_x = i64::from((v1 >> 11) & 0x1F_FFFF);
            let magnitude_y = i64::from(v1 & 0x7FF) | (i64::from((v2 >> 21) & 0x3FF) << 11);
            let magnitude_z = i64::from(v2 & 0x1F_FFFF);
            (
                sign_extend((sign_x << 21) | magnitude_x, 22),
                sign_extend((sign_y << 21) | magnitude_y, 22),
                sign_extend((sign_z << 21) | magnitude_z, 22),
            )
        }
    };
    let scale = 2f64.powi(i32::from(exp)) / units;
    Ok(Vector3::new(
        (x as f64 * scale) as f32,
        (y as f64 * scale) as f32,
        (z as f64 * scale) as f32,
    ))
}

/// Writes one physics rotation: `u16 v1`, then `u32 v2`.
///
/// The quaternion component with the largest magnitude is the omitted one;
/// its index is the two-bit mode. Removing the largest leaves the other two
/// components at or below `1/sqrt(2)`, which is exactly the 15-bit range.
///
/// # Errors
///
/// Returns [`PhysicsError::NonFinite`] for a non-finite rotation and
/// [`PhysicsError::InvalidField`] for a degenerate matrix.
pub fn encode_rotation(cframe: CFrame, writer: &mut Writer) -> Result<(), PhysicsError> {
    let quaternion = quaternion_from_cframe(cframe)?;
    let (mode, components) = split_quaternion(quaternion);
    let c0 = quantise(components[0], 0, 16, ROTATION_SCALE, "rotation")?;
    let c1 = quantise(components[1], 0, 15, ROTATION_SCALE, "rotation")?;
    let c2 = quantise(components[2], 0, 15, ROTATION_SCALE, "rotation")?;
    writer.u16_be(c0 as u16);
    let v2 = ((c2 as u32) & 0x7FFF) | (((c1 as u32) & 0x7FFF) << 15) | (u32::from(mode) << 30);
    writer.u32_be(v2);
    Ok(())
}

/// Reads one physics rotation and returns a rotation-only CFrame.
///
/// # Errors
///
/// Returns [`PhysicsError::Truncated`] when the six rotation bytes are absent.
pub fn decode_rotation(reader: &mut Reader<'_>) -> Result<CFrame, PhysicsError> {
    let v1 = reader.u16_be()?;
    let v2 = reader.u32_be()?;
    let mode = (v2 >> 30) as u8;
    let c0 = sign_extend(i64::from(v1), 16) as f64 / ROTATION_SCALE;
    let c1 = sign_extend(i64::from((v2 >> 15) & 0x7FFF), 15) as f64 / ROTATION_SCALE;
    let c2 = sign_extend(i64::from(v2 & 0x7FFF), 15) as f64 / ROTATION_SCALE;
    Ok(rotation_from_components(mode, c0, c1, c2))
}

/// Writes one motor record.
///
/// # Errors
///
/// Returns [`PhysicsError::NonFinite`] for a non-finite transform and
/// [`PhysicsError::OutOfRange`] when a position does not fit.
pub fn encode_motor(motor: &Motor, writer: &mut Writer) -> Result<(), PhysicsError> {
    let mut flags = 0u8;
    if motor.position.is_some() {
        flags |= 0x01;
    }
    if motor.rotation.is_some() {
        flags |= 0x02;
    }
    writer.u8(flags);
    if let Some(position) = motor.position {
        encode_position(position, writer)?;
    }
    if let Some(rotation) = motor.rotation {
        let quaternion = quaternion_from_cframe(rotation)?;
        let (mode, components) = split_quaternion(quaternion);
        let c0 = quantise(components[0], 0, 10, MOTOR_SCALE, "motor rotation")?;
        let c1 = quantise(components[1], 0, 10, MOTOR_SCALE, "motor rotation")?;
        let c2 = quantise(components[2], 0, 10, MOTOR_SCALE, "motor rotation")?;
        let value = ((c0 as u32) & 0x3FF)
            | (((c1 as u32) & 0x3FF) << 10)
            | (((c2 as u32) & 0x3FF) << 20)
            | (u32::from(mode) << 30);
        writer.u32_be(value);
    }
    Ok(())
}

/// Reads one motor record.
///
/// Bits other than 0 and 1 are ignored.
///
/// # Errors
///
/// Returns [`PhysicsError::InvalidField`] for a malformed position or a
/// truncated record.
pub fn decode_motor(reader: &mut Reader<'_>) -> Result<Motor, PhysicsError> {
    let flags = reader.u8()?;
    let position = if flags & 0x01 != 0 {
        Some(decode_position(reader)?)
    } else {
        None
    };
    let rotation = if flags & 0x02 != 0 {
        let value = reader.u32_be()?;
        let mode = (value >> 30) as u8;
        let c0 = sign_extend(i64::from(value & 0x3FF), 10) as f64 / MOTOR_SCALE;
        let c1 = sign_extend(i64::from((value >> 10) & 0x3FF), 10) as f64 / MOTOR_SCALE;
        let c2 = sign_extend(i64::from((value >> 20) & 0x3FF), 10) as f64 / MOTOR_SCALE;
        Some(rotation_from_components(mode, c0, c1, c2))
    } else {
        None
    };
    Ok(Motor { position, rotation })
}

/// Writes one physics velocity triple.
///
/// A zero vector writes just the zero flags byte. Otherwise the exponent is
/// in the high nibble, the four high bits of the Z component in the low
/// nibble, and the three signed 12-bit components in the following word.
///
/// # Errors
///
/// Returns [`PhysicsError::NonFinite`] for a non-finite component and
/// [`PhysicsError::OutOfRange`] when the velocity exceeds the exponent range.
pub fn encode_velocity(velocity: Vector3, writer: &mut Writer) -> Result<(), PhysicsError> {
    check_finite3(velocity, "velocity")?;
    if velocity.x == 0.0 && velocity.y == 0.0 && velocity.z == 0.0 {
        writer.u8(0);
        return Ok(());
    }
    let max_abs = component_max(velocity);
    let exp =
        choose_velocity_exponent(max_abs).ok_or(PhysicsError::OutOfRange { field: "velocity" })?;
    let x = quantise(velocity.x, exp, 12, VELOCITY_UNITS, "velocity")?;
    let y = quantise(velocity.y, exp, 12, VELOCITY_UNITS, "velocity")?;
    let z = quantise(velocity.z, exp, 12, VELOCITY_UNITS, "velocity")?;
    let flags = ((exp + 1) << 4) | ((((z as u32) >> 8) & 0x0F) as u8);
    let packed = ((x as u32) & 0xFFF) << 20 | ((y as u32) & 0xFFF) << 8 | ((z as u32) & 0xFF);
    writer.u8(flags);
    writer.u32_be(packed);
    Ok(())
}

/// Reads one physics velocity triple.
///
/// # Errors
///
/// Returns [`PhysicsError::InvalidField`] when a non-zero flags byte has a
/// zero exponent, and [`PhysicsError::Truncated`] when the word is absent.
pub fn decode_velocity(reader: &mut Reader<'_>) -> Result<Vector3, PhysicsError> {
    let flags = reader.u8()?;
    if flags == 0 {
        return Ok(Vector3::ZERO);
    }
    let exponential = flags >> 4;
    if exponential == 0 {
        return Err(PhysicsError::InvalidField("velocity exponent"));
    }
    let exp = exponential - 1;
    let packed = reader.u32_be()?;
    let x = sign_extend(i64::from(packed >> 20), 12);
    let y = sign_extend(i64::from((packed >> 8) & 0xFFF), 12);
    let z = sign_extend(
        i64::from(((flags & 0x0F) as u32) << 8 | (packed & 0xFF)),
        12,
    );
    let scale = 2f64.powi(i32::from(exp)) / VELOCITY_UNITS;
    Ok(Vector3::new(
        (x as f64 * scale) as f32,
        (y as f64 * scale) as f32,
        (z as f64 * scale) as f32,
    ))
}

fn position_branch(exp: u8) -> (u32, f64) {
    match exp {
        0..=4 => (11, POSITION_UNITS_11),
        5..=10 => (17, POSITION_UNITS_17),
        _ => (22, POSITION_UNITS_22),
    }
}

fn choose_position_exponent(max_abs: f64) -> Option<u8> {
    for exp in 0u8..=31 {
        let (bits, units) = position_branch(exp);
        let positive_max = ((1u64 << (bits - 1)) - 1) as f64 / units * 2f64.powi(i32::from(exp));
        if max_abs <= positive_max {
            return Some(exp);
        }
    }
    None
}

fn choose_velocity_exponent(max_abs: f64) -> Option<u8> {
    for exp in 0u8..=14 {
        let positive_max = 2047.0 / VELOCITY_UNITS * 2f64.powi(i32::from(exp));
        if max_abs <= positive_max {
            return Some(exp);
        }
    }
    None
}

fn quantise(
    value: f32,
    exp: u8,
    bits: u32,
    units: f64,
    field: &'static str,
) -> Result<i64, PhysicsError> {
    if !value.is_finite() {
        return Err(PhysicsError::NonFinite { field });
    }
    let scaled = f64::from(value) * units / 2f64.powi(i32::from(exp));
    let rounded = scaled.round();
    if !rounded.is_finite() {
        return Err(PhysicsError::NonFinite { field });
    }
    let min = -(1i64 << (bits - 1));
    let max = (1i64 << (bits - 1)) - 1;
    Ok(rounded.clamp(min as f64, max as f64) as i64)
}

fn sign_extend(value: i64, bits: u32) -> i64 {
    let shift = 64 - bits;
    (value << shift) >> shift
}

fn component_max(value: Vector3) -> f64 {
    f64::from(value.x.abs())
        .max(f64::from(value.y.abs()))
        .max(f64::from(value.z.abs()))
}

fn check_finite3(value: Vector3, field: &'static str) -> Result<(), PhysicsError> {
    if value.x.is_finite() && value.y.is_finite() && value.z.is_finite() {
        Ok(())
    } else {
        Err(PhysicsError::NonFinite { field })
    }
}

fn quaternion_from_cframe(cframe: CFrame) -> Result<[f64; 4], PhysicsError> {
    let matrix = cframe.rotation().get_components();
    let rotation = [
        matrix[3], matrix[4], matrix[5], matrix[6], matrix[7], matrix[8], matrix[9], matrix[10],
        matrix[11],
    ];
    if rotation.iter().any(|value| !value.is_finite()) {
        return Err(PhysicsError::NonFinite { field: "rotation" });
    }
    let orthonormal = cframe.rotation().orthonormalize().get_components();
    let m = &orthonormal[3..12];
    if m.iter().any(|value| !value.is_finite()) {
        return Err(PhysicsError::InvalidField("rotation matrix"));
    }
    let trace = f64::from(m[0]) + f64::from(m[4]) + f64::from(m[8]);
    let (x, y, z, w) = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        (
            (f64::from(m[7]) - f64::from(m[5])) / s,
            (f64::from(m[2]) - f64::from(m[6])) / s,
            (f64::from(m[3]) - f64::from(m[1])) / s,
            0.25 * s,
        )
    } else if m[0] > m[4] && m[0] > m[8] {
        let s = (1.0 + f64::from(m[0]) - f64::from(m[4]) - f64::from(m[8])).sqrt() * 2.0;
        (
            0.25 * s,
            (f64::from(m[1]) + f64::from(m[3])) / s,
            (f64::from(m[2]) + f64::from(m[6])) / s,
            (f64::from(m[7]) - f64::from(m[5])) / s,
        )
    } else if m[4] > m[8] {
        let s = (1.0 + f64::from(m[4]) - f64::from(m[0]) - f64::from(m[8])).sqrt() * 2.0;
        (
            (f64::from(m[1]) + f64::from(m[3])) / s,
            0.25 * s,
            (f64::from(m[5]) + f64::from(m[7])) / s,
            (f64::from(m[2]) - f64::from(m[6])) / s,
        )
    } else {
        let s = (1.0 + f64::from(m[8]) - f64::from(m[0]) - f64::from(m[4])).sqrt() * 2.0;
        (
            (f64::from(m[2]) + f64::from(m[6])) / s,
            (f64::from(m[5]) + f64::from(m[7])) / s,
            0.25 * s,
            (f64::from(m[3]) - f64::from(m[1])) / s,
        )
    };
    let length = (x * x + y * y + z * z + w * w).sqrt();
    if !length.is_finite() || length < 1e-9 {
        return Err(PhysicsError::InvalidField("rotation matrix"));
    }
    Ok([x / length, y / length, z / length, w / length])
}

fn split_quaternion(quaternion: [f64; 4]) -> (u8, [f32; 3]) {
    let mut omit = 0usize;
    for index in 1..4 {
        if quaternion[index].abs() > quaternion[omit].abs() {
            omit = index;
        }
    }
    let mut components = [0.0f32; 3];
    let mut output = 0usize;
    for (index, component) in quaternion.iter().enumerate() {
        if index == omit {
            continue;
        }
        components[output] = *component as f32;
        output += 1;
    }
    (omit as u8, components)
}

fn rotation_from_components(mode: u8, c0: f64, c1: f64, c2: f64) -> CFrame {
    let missing = (1.0 - c0 * c0 - c1 * c1 - c2 * c2).max(0.0).sqrt();
    let mut quaternion = [0.0f32; 4];
    let mut input = [c0 as f32, c1 as f32, c2 as f32].into_iter();
    for (index, slot) in quaternion.iter_mut().enumerate() {
        if index == usize::from(mode) {
            *slot = missing as f32;
        } else {
            *slot = input.next().unwrap_or(0.0);
        }
    }
    CFrame::from_quaternion(
        0.0,
        0.0,
        0.0,
        quaternion[0],
        quaternion[1],
        quaternion[2],
        quaternion[3],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_branches_round_trip() {
        for position in [
            Vector3::ZERO,
            Vector3::new(1.25, -2.5, 3.75),
            Vector3::new(15.0, -16.5, 0.25),
            Vector3::new(100.0, -200.0, 300.0),
            Vector3::new(1500.0, -2000.0, 1200.0),
        ] {
            let mut writer = Writer::new();
            encode_position(position, &mut writer).expect("encode");
            let bytes = writer.into_inner();
            let mut reader = Reader::new(&bytes);
            let decoded = decode_position(&mut reader).expect("decode");
            let tolerance = position_error_bound(position).max(1e-4);
            assert!(
                (decoded.x - position.x).abs() <= tolerance
                    && (decoded.y - position.y).abs() <= tolerance
                    && (decoded.z - position.z).abs() <= tolerance,
                "{position:?} -> {decoded:?} (tolerance {tolerance})"
            );
        }
    }

    #[test]
    fn velocity_triples_round_trip() {
        for velocity in [
            Vector3::ZERO,
            Vector3::new(0.5, -1.0, 2.0),
            Vector3::new(-15.0, 16.0, 0.125),
            Vector3::new(1000.0, -2000.0, 3000.0),
        ] {
            let mut writer = Writer::new();
            encode_velocity(velocity, &mut writer).expect("encode");
            let bytes = writer.into_inner();
            let mut reader = Reader::new(&bytes);
            let decoded = decode_velocity(&mut reader).expect("decode");
            let tolerance = velocity_error_bound(velocity).max(1e-4);
            assert!(
                (decoded.x - velocity.x).abs() <= tolerance
                    && (decoded.y - velocity.y).abs() <= tolerance
                    && (decoded.z - velocity.z).abs() <= tolerance,
                "{velocity:?} -> {decoded:?} (tolerance {tolerance})"
            );
        }
    }

    #[test]
    fn rotations_round_trip() {
        let rotations = [
            CFrame::IDENTITY,
            CFrame::from_axis_angle(Vector3::new(0.0, 1.0, 0.0), 0.5),
            CFrame::from_axis_angle(Vector3::new(1.0, 0.0, 0.0), -1.25),
            CFrame::from_euler_angles_xyz(0.3, 0.7, -0.2),
        ];
        for rotation in rotations {
            let mut writer = Writer::new();
            encode_rotation(rotation, &mut writer).expect("encode");
            let bytes = writer.into_inner();
            let mut reader = Reader::new(&bytes);
            let decoded = decode_rotation(&mut reader).expect("decode");
            let left = rotation.get_components();
            let right = decoded.get_components();
            for index in 3..12 {
                assert!(
                    (left[index] - right[index]).abs() < 2e-3,
                    "rotation component {index}: {} vs {}",
                    left[index],
                    right[index]
                );
            }
        }
    }

    #[test]
    fn t12_rotation_is_identity() {
        let bytes = [0x00, 0x00, 0xC0, 0x00, 0x00, 0x00];
        let mut reader = Reader::new(&bytes);
        let rotation = decode_rotation(&mut reader).expect("decode");
        let components = rotation.get_components();
        for index in [4, 5, 6, 8, 9, 10] {
            assert!(components[index].abs() < 1e-6, "off-diagonal {index}");
        }
        for index in [3, 7, 11] {
            assert!((components[index] - 1.0).abs() < 1e-6, "diagonal {index}");
        }
    }

    #[test]
    fn non_finite_values_are_rejected() {
        let mut writer = Writer::new();
        assert!(matches!(
            encode_position(Vector3::new(f32::NAN, 0.0, 0.0), &mut writer),
            Err(PhysicsError::NonFinite { .. })
        ));
        assert!(matches!(
            encode_velocity(Vector3::new(0.0, f32::INFINITY, 0.0), &mut writer),
            Err(PhysicsError::NonFinite { .. })
        ));
    }
}
