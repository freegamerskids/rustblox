//! `UIGradient` parameterisation and sequence sampling.

use rbx_math::{Color3, ColorSequence, NumberSequence, Vector2};

use crate::enums::{GradientType, TileMode};
use crate::node::Gradient;

/// The paint parameters of a `UIGradient`, without the node identity.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientPaint {
    /// Colour ramp.
    pub color: ColorSequence,
    /// Transparency ramp.
    pub transparency: NumberSequence,
    /// Gradient shape.
    pub kind: GradientType,
    /// Clockwise rotation in degrees.
    pub rotation: f32,
    /// Centre translation as a fraction of the parent's size.
    pub offset: Vector2,
    /// Extent multiplier.
    pub scale: f32,
    /// Out-of-range parameter treatment.
    pub tile_mode: TileMode,
}

impl From<&Gradient> for GradientPaint {
    fn from(gradient: &Gradient) -> Self {
        Self {
            color: gradient.color.clone(),
            transparency: gradient.transparency.clone(),
            kind: gradient.kind,
            rotation: gradient.rotation,
            offset: gradient.offset,
            scale: gradient.scale,
            tile_mode: gradient.tile_mode,
        }
    }
}

impl GradientPaint {
    /// The gradient parameter at `point` in a parent rectangle of `size`.
    ///
    /// `point` is relative to the parent's top-left. The result is resolved
    /// by [`TileMode`].
    pub fn parameter(&self, point: Vector2, size: Vector2) -> f32 {
        self.tile(self.raw_parameter(point, size))
    }

    /// The un-tiled gradient parameter at `point`.
    pub fn raw_parameter(&self, point: Vector2, size: Vector2) -> f32 {
        let scale = self.scale.max(0.001);
        let centre = size * 0.5;
        let delta = point - centre;
        let offset = Vector2::new(self.offset.x * size.x, self.offset.y * size.y);
        let theta = self.rotation.to_radians();
        match self.kind {
            GradientType::Linear => {
                let direction = Vector2::new(theta.cos(), theta.sin());
                let span = (size.x * theta.cos()).abs() + (size.y * theta.sin()).abs();
                if span <= 0.0 {
                    return 0.5;
                }
                0.5 + (delta - offset).dot(direction) / (scale * span)
            }
            GradientType::Radial => {
                let denominator = scale * (size.x + size.y) * 0.25;
                if denominator <= 0.0 {
                    0.0
                } else {
                    (delta - offset).magnitude() / denominator
                }
            }
            GradientType::Elliptical => {
                let half = Vector2::new(size.x * 0.5, size.y * 0.5);
                if half.x <= 0.0 || half.y <= 0.0 {
                    return 0.0;
                }
                let normalised =
                    Vector2::new((delta.x - offset.x) / half.x, (delta.y - offset.y) / half.y);
                let (sin, cos) = theta.sin_cos();
                let rotated = Vector2::new(
                    normalised.x * cos + normalised.y * sin,
                    -normalised.x * sin + normalised.y * cos,
                );
                rotated.magnitude() / scale
            }
            GradientType::Conical => {
                if delta.magnitude() <= 0.0 {
                    return 0.0;
                }
                let mut angle = delta.y.atan2(delta.x).to_degrees() - self.rotation;
                angle = angle.rem_euclid(360.0);
                let sweep = (scale * 360.0).clamp(0.001, 360.0);
                (angle / sweep).clamp(0.0, 1.0)
            }
        }
    }

    /// Resolves a raw parameter by the gradient's tile mode.
    pub fn tile(&self, value: f32) -> f32 {
        match self.tile_mode {
            TileMode::Clamp => value.clamp(0.0, 1.0),
            TileMode::Repeat => value.rem_euclid(1.0),
            TileMode::Mirror => {
                let wrapped = value.rem_euclid(2.0);
                if wrapped > 1.0 {
                    2.0 - wrapped
                } else {
                    wrapped
                }
            }
        }
    }

    /// Samples the colour ramp at `u`.
    pub fn sample_color(&self, u: f32) -> Color3 {
        sample_color(&self.color, u)
    }

    /// Samples the transparency ramp at `u`.
    pub fn sample_transparency(&self, u: f32) -> f32 {
        sample_number(&self.transparency, u)
    }
}

fn sample_color(sequence: &ColorSequence, time: f32) -> Color3 {
    let keypoints = sequence.keypoints();
    if keypoints.is_empty() {
        return Color3::new(1.0, 1.0, 1.0);
    }
    let time = time.clamp(0.0, 1.0);
    if time <= keypoints[0].time() {
        return keypoints[0].value();
    }
    for pair in keypoints.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if time <= end.time() {
            let span = end.time() - start.time();
            let alpha = if span <= 0.0 {
                0.0
            } else {
                (time - start.time()) / span
            };
            return lerp_color(start.value(), end.value(), alpha);
        }
    }
    keypoints[keypoints.len() - 1].value()
}

fn sample_number(sequence: &NumberSequence, time: f32) -> f32 {
    let keypoints = sequence.keypoints();
    if keypoints.is_empty() {
        return 0.0;
    }
    let time = time.clamp(0.0, 1.0);
    if time <= keypoints[0].time() {
        return keypoints[0].value();
    }
    for pair in keypoints.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if time <= end.time() {
            let span = end.time() - start.time();
            let alpha = if span <= 0.0 {
                0.0
            } else {
                (time - start.time()) / span
            };
            return lerp(start.value(), end.value(), alpha);
        }
    }
    keypoints[keypoints.len() - 1].value()
}

fn lerp(start: f32, end: f32, alpha: f32) -> f32 {
    start + (end - start) * alpha
}

fn lerp_color(start: Color3, end: Color3, alpha: f32) -> Color3 {
    Color3::new(
        lerp(start.r, end.r, alpha),
        lerp(start.g, end.g, alpha),
        lerp(start.b, end.b, alpha),
    )
}

#[cfg(test)]
mod tests {
    use super::GradientPaint;
    use crate::enums::{GradientType, TileMode};
    use crate::node::{Gradient, NodeId};
    use rbx_math::{Color3, Vector2};

    fn linear() -> GradientPaint {
        GradientPaint::from(&Gradient::linear(
            NodeId(1),
            Color3::new(0.0, 0.0, 0.0),
            Color3::new(1.0, 1.0, 1.0),
        ))
    }

    fn close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 1e-4,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn linear_parameter_projects_onto_x() {
        let gradient = linear();
        let size = Vector2::new(200.0, 100.0);
        close(gradient.parameter(Vector2::new(0.0, 50.0), size), 0.0);
        close(gradient.parameter(Vector2::new(100.0, 50.0), size), 0.5);
        close(gradient.parameter(Vector2::new(200.0, 50.0), size), 1.0);
    }

    #[test]
    fn rotation_90_projects_onto_y() {
        let mut gradient = linear();
        gradient.rotation = 90.0;
        let size = Vector2::new(200.0, 100.0);
        close(gradient.parameter(Vector2::new(100.0, 0.0), size), 0.0);
        close(gradient.parameter(Vector2::new(100.0, 50.0), size), 0.5);
        close(gradient.parameter(Vector2::new(100.0, 100.0), size), 1.0);
    }

    #[test]
    fn offset_shifts_and_clamps() {
        let mut gradient = linear();
        gradient.offset = Vector2::new(0.25, 0.0);
        let size = Vector2::new(200.0, 100.0);
        close(gradient.parameter(Vector2::new(0.0, 50.0), size), 0.0);
        close(gradient.parameter(Vector2::new(150.0, 50.0), size), 0.5);
        close(gradient.parameter(Vector2::new(200.0, 50.0), size), 0.75);
    }

    #[test]
    fn tile_modes_resolve_out_of_range_values() {
        let mut gradient = linear();
        gradient.tile_mode = TileMode::Repeat;
        close(gradient.tile(1.25), 0.25);
        gradient.tile_mode = TileMode::Mirror;
        close(gradient.tile(1.25), 0.75);
        close(gradient.tile(0.75), 0.75);
        gradient.tile_mode = TileMode::Clamp;
        close(gradient.tile(-2.0), 0.0);
    }

    #[test]
    fn sampling_interpolates_the_ramp() {
        let gradient = linear();
        let middle = gradient.sample_color(0.5);
        close(middle.r, 0.5);
        close(middle.g, 0.5);
        close(middle.b, 0.5);
        close(gradient.sample_transparency(0.5), 0.0);
    }

    #[test]
    fn radial_and_elliptical_are_defined() {
        let mut gradient = linear();
        gradient.kind = GradientType::Radial;
        let size = Vector2::new(100.0, 100.0);
        close(gradient.parameter(Vector2::new(50.0, 50.0), size), 0.0);
        close(gradient.parameter(Vector2::new(100.0, 50.0), size), 1.0);
        gradient.kind = GradientType::Elliptical;
        close(gradient.parameter(Vector2::new(100.0, 50.0), size), 1.0);
    }
}
