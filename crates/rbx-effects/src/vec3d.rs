//! Private double-precision vector used for particle motion.
//!
//! The public types use `f32`; integrating a particle once per frame in
//! `f32` accumulates visible error over a lifetime, so the simulation keeps
//! positions and velocities in `f64` and converts only when it reports an
//! instance.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub};

use rbx_math::Vector3;

/// A three-component double-precision vector.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct DVec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl DVec3 {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    pub fn from_vector3(value: Vector3) -> Self {
        Self {
            x: f64::from(value.x),
            y: f64::from(value.y),
            z: f64::from(value.z),
        }
    }

    pub fn to_vector3(self) -> Vector3 {
        Vector3::new(self.x as f32, self.y as f32, self.z as f32)
    }
}

impl Add for DVec3 {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }
}

impl AddAssign for DVec3 {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sub for DVec3 {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }
}

impl Mul<f64> for DVec3 {
    type Output = Self;

    fn mul(self, scalar: f64) -> Self {
        Self::new(self.x * scalar, self.y * scalar, self.z * scalar)
    }
}

impl Div<f64> for DVec3 {
    type Output = Self;

    fn div(self, scalar: f64) -> Self {
        Self::new(self.x / scalar, self.y / scalar, self.z / scalar)
    }
}

impl Neg for DVec3 {
    type Output = Self;

    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

/// The constant-acceleration damped velocity update used by particles.
///
/// `drag` is the exponential half-life parameter; `wind` is the drag target.
/// The formula is exact for constant acceleration, wind and drag over `dt`.
pub(crate) fn integrate_kinematics(
    position: &mut DVec3,
    velocity: &mut DVec3,
    dt: f64,
    acceleration: DVec3,
    drag: f64,
    wind: DVec3,
) {
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    let k = drag * std::f64::consts::LN_2;
    if k.abs() < 1e-9 {
        let next_velocity = *velocity + acceleration * dt;
        *position = *position + *velocity * dt + acceleration * (0.5 * dt * dt);
        *velocity = next_velocity;
    } else {
        let decay = (-k * dt).exp();
        let relative = *velocity - wind;
        let next_velocity = wind + relative * decay + acceleration * ((1.0 - decay) / k);
        let next_position = *position
            + wind * dt
            + relative * ((1.0 - decay) / k)
            + acceleration * (dt - (1.0 - decay) / k) / k;
        *position = next_position;
        *velocity = next_velocity;
    }
}
