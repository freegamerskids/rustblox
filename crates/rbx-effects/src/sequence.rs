//! Sequence evaluation and per-particle envelope offsets.
//!
//! A `NumberSequence` sample is linear between keypoints after each keypoint
//! has its stored random offset applied. Offsets are drawn once per particle
//! in the fixed order of [`SequenceSlot`] and stored; a sequence property
//! change re-draws the offsets for every active particle.

use rbx_math::{Color3, ColorSequence, NumberSequence};

use crate::rng::SplitMix64;

/// The fixed order in which number sequences consume envelope draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceSlot {
    /// `Size`.
    Size,
    /// `Transparency`.
    Transparency,
    /// `Squash`.
    Squash,
    /// `AlphaErosion`.
    AlphaErosion,
    /// `DetailSize`.
    DetailSize,
    /// `DetailSquash`.
    DetailSquash,
    /// `DetailScrollSpeedX`.
    DetailScrollSpeedX,
    /// `DetailScrollSpeedY`.
    DetailScrollSpeedY,
    /// `WarpSize`.
    WarpSize,
    /// `WarpSquash`.
    WarpSquash,
    /// `WarpScrollSpeedX`.
    WarpScrollSpeedX,
    /// `WarpScrollSpeedY`.
    WarpScrollSpeedY,
    /// `BaseWarpStrength`.
    BaseWarpStrength,
    /// `DetailWarpStrength`.
    DetailWarpStrength,
}

impl SequenceSlot {
    /// Every slot in draw order.
    pub const ALL: [Self; 14] = [
        Self::Size,
        Self::Transparency,
        Self::Squash,
        Self::AlphaErosion,
        Self::DetailSize,
        Self::DetailSquash,
        Self::DetailScrollSpeedX,
        Self::DetailScrollSpeedY,
        Self::WarpSize,
        Self::WarpSquash,
        Self::WarpScrollSpeedX,
        Self::WarpScrollSpeedY,
        Self::BaseWarpStrength,
        Self::DetailWarpStrength,
    ];

    /// The zero-based slot index.
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Where each slot's offsets live inside a particle's flattened offset list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EnvelopeLayout {
    starts: [usize; 14],
    counts: [usize; 14],
    total: usize,
}

impl EnvelopeLayout {
    /// Builds a layout from the fourteen sequences in draw order.
    pub fn new(sequences: [&NumberSequence; 14]) -> Self {
        let mut starts = [0; 14];
        let mut counts = [0; 14];
        let mut total = 0;
        for (slot, sequence) in sequences.iter().enumerate() {
            starts[slot] = total;
            let count = sequence
                .keypoints()
                .iter()
                .filter(|keypoint| keypoint.envelope() > 0.0)
                .count();
            counts[slot] = count;
            total += count;
        }
        Self {
            starts,
            counts,
            total,
        }
    }

    /// The total number of stored offsets.
    pub const fn total(self) -> usize {
        self.total
    }

    /// The first offset index for a slot.
    pub const fn start(self, slot: SequenceSlot) -> usize {
        self.starts[slot.index()]
    }

    /// How many offsets a slot owns.
    pub const fn count(self, slot: SequenceSlot) -> usize {
        self.counts[slot.index()]
    }

    /// The slice of `offsets` belonging to `slot`.
    pub fn offset_slice(self, offsets: &[f32], slot: SequenceSlot) -> &[f32] {
        let start = self.start(slot);
        let end = start + self.count(slot);
        offsets.get(start..end).unwrap_or(&[])
    }

    /// Draws a complete set of offsets for one particle.
    ///
    /// Only keypoints whose envelope is greater than zero consume a draw.
    pub fn draw(self, sequences: [&NumberSequence; 14], rng: &mut SplitMix64) -> Vec<f32> {
        let mut offsets = Vec::with_capacity(self.total);
        for sequence in sequences {
            draw_into(sequence, &mut offsets, rng);
        }
        offsets
    }
}

pub(crate) fn draw_into(sequence: &NumberSequence, offsets: &mut Vec<f32>, rng: &mut SplitMix64) {
    for keypoint in sequence.keypoints() {
        let envelope = keypoint.envelope();
        if envelope > 0.0 {
            offsets.push(rng.signed_range(envelope));
        }
    }
}

/// Draws one sequence's envelope offsets, in keypoint order.
pub fn draw_sequence_offsets(sequence: &NumberSequence, rng: &mut SplitMix64) -> Vec<f32> {
    let mut offsets = Vec::new();
    draw_into(sequence, &mut offsets, rng);
    offsets
}

/// Samples a number sequence with per-particle offsets.
///
/// `offsets` holds one value per keypoint whose envelope is greater than
/// zero, in keypoint order. The fraction is clamped to `0..=1`; exactly one
/// returns the last adjusted keypoint.
pub fn sample_number(sequence: &NumberSequence, offsets: &[f32], fraction: f32) -> f32 {
    let keypoints = sequence.keypoints();
    if keypoints.is_empty() {
        return 0.0;
    }
    let fraction = if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    };
    let adjusted = |index: usize| -> f32 {
        let keypoint = keypoints[index];
        let mut value = keypoint.value();
        if keypoint.envelope() > 0.0 {
            let offset_index = keypoints[..index]
                .iter()
                .filter(|candidate| candidate.envelope() > 0.0)
                .count();
            value += offsets.get(offset_index).copied().unwrap_or(0.0);
        }
        value
    };
    if fraction <= keypoints[0].time() {
        return adjusted(0);
    }
    for pair in 0..keypoints.len() - 1 {
        let start = keypoints[pair];
        let end = keypoints[pair + 1];
        if fraction <= end.time() {
            let span = end.time() - start.time();
            let alpha = if span <= 0.0 {
                1.0
            } else {
                (fraction - start.time()) / span
            };
            return adjusted(pair) + (adjusted(pair + 1) - adjusted(pair)) * alpha;
        }
    }
    adjusted(keypoints.len() - 1)
}

/// Samples a colour sequence; `fraction` is clamped to `0..=1`.
pub fn sample_color(sequence: &ColorSequence, fraction: f32) -> Color3 {
    let keypoints = sequence.keypoints();
    if keypoints.is_empty() {
        return Color3::new(1.0, 1.0, 1.0);
    }
    let fraction = if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    };
    if fraction <= keypoints[0].time() {
        return keypoints[0].value();
    }
    for pair in 0..keypoints.len() - 1 {
        let start = keypoints[pair];
        let end = keypoints[pair + 1];
        if fraction <= end.time() {
            let span = end.time() - start.time();
            let alpha = if span <= 0.0 {
                1.0
            } else {
                (fraction - start.time()) / span
            };
            return Color3::new(
                start.value().r + (end.value().r - start.value().r) * alpha,
                start.value().g + (end.value().g - start.value().g) * alpha,
                start.value().b + (end.value().b - start.value().b) * alpha,
            );
        }
    }
    keypoints[keypoints.len() - 1].value()
}

/// Integrates an adjusted number sequence from time 0 to `fraction`.
///
/// The result is the area under the piecewise-linear curve, used by the
/// detail and warp scroll speeds.
pub fn integrate_number(sequence: &NumberSequence, offsets: &[f32], fraction: f32) -> f64 {
    let keypoints = sequence.keypoints();
    if keypoints.is_empty() {
        return 0.0;
    }
    let fraction = if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    } as f64;
    let adjusted = |index: usize| -> f64 {
        let keypoint = keypoints[index];
        let mut value = f64::from(keypoint.value());
        if keypoint.envelope() > 0.0 {
            let offset_index = keypoints[..index]
                .iter()
                .filter(|candidate| candidate.envelope() > 0.0)
                .count();
            value += f64::from(offsets.get(offset_index).copied().unwrap_or(0.0));
        }
        value
    };
    let mut integral = 0.0;
    for pair in 0..keypoints.len() - 1 {
        let t0 = f64::from(keypoints[pair].time());
        let t1 = f64::from(keypoints[pair + 1].time());
        if fraction <= t0 {
            break;
        }
        let end = fraction.min(t1);
        let span = t1 - t0;
        let start_value = adjusted(pair);
        let end_value = if span <= 0.0 {
            start_value
        } else {
            start_value + (adjusted(pair + 1) - start_value) * (end - t0) / span
        };
        integral += (start_value + end_value) * 0.5 * (end - t0);
        if fraction <= t1 {
            break;
        }
    }
    integral
}

/// A number sequence with the per-particle envelope offsets that belong to
/// one slot.
#[derive(Debug, Clone, Copy)]
pub struct SequenceSample<'a> {
    /// The sequence being sampled.
    pub sequence: &'a NumberSequence,
    /// This particle's offsets for the sequence.
    pub offsets: &'a [f32],
}

impl<'a> SequenceSample<'a> {
    /// Samples at `fraction`.
    pub fn sample(&self, fraction: f32) -> f32 {
        sample_number(self.sequence, self.offsets, fraction)
    }

    /// Integrates over `0..fraction`.
    pub fn integrate(&self, fraction: f32) -> f64 {
        integrate_number(self.sequence, self.offsets, fraction)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EnvelopeLayout, SequenceSlot, draw_sequence_offsets, integrate_number, sample_color,
        sample_number,
    };
    use crate::rng::SplitMix64;
    use rbx_math::{Color3, ColorSequence, NumberSequence, NumberSequenceKeypoint};

    fn keypoint(time: f32, value: f32, envelope: f32) -> NumberSequenceKeypoint {
        NumberSequenceKeypoint::new_with_envelope(time, value, envelope).unwrap()
    }

    #[test]
    fn envelope_offsets_use_one_draw_per_positive_keypoint() {
        let sequence = NumberSequence::from_keypoints(vec![
            keypoint(0.0, 0.0, 0.5),
            keypoint(0.5, 10.0, 0.0),
            keypoint(1.0, 20.0, 2.0),
        ])
        .unwrap();
        let mut rng = SplitMix64::new(0);
        let offsets = draw_sequence_offsets(&sequence, &mut rng);
        assert_eq!(offsets.len(), 2);
        assert!(offsets[0] >= -0.5 && offsets[0] <= 0.5);
        assert!(offsets[1] >= -2.0 && offsets[1] <= 2.0);
    }

    #[test]
    fn sample_applies_adjusted_keypoints() {
        let sequence =
            NumberSequence::from_keypoints(vec![keypoint(0.0, 1.0, 0.5), keypoint(1.0, 3.0, 0.0)])
                .unwrap();
        let offsets = [0.353_442_5];
        assert!((sample_number(&sequence, &offsets, 0.0) - 1.353_442_5).abs() < 1e-6);
        assert!((sample_number(&sequence, &offsets, 0.5) - 2.176_721_3).abs() < 1e-6);
        assert!((sample_number(&sequence, &offsets, 1.0) - 3.0).abs() < 1e-6);
    }

    #[test]
    fn integrate_is_area_under_adjusted_line() {
        let sequence = NumberSequence::linear(0.0, 2.0);
        assert!((integrate_number(&sequence, &[], 1.0) - 1.0).abs() < 1e-12);
        assert!((integrate_number(&sequence, &[], 0.5) - 0.25).abs() < 1e-12);
    }

    #[test]
    fn color_sampling_is_linear() {
        let sequence = ColorSequence::from_keypoints(vec![
            rbx_math::ColorSequenceKeypoint::new(0.0, Color3::new(1.0, 0.0, 0.0)).unwrap(),
            rbx_math::ColorSequenceKeypoint::new(1.0, Color3::new(0.0, 0.0, 1.0)).unwrap(),
        ])
        .unwrap();
        let mid = sample_color(&sequence, 0.5);
        assert!((mid.r - 0.5).abs() < 1e-6);
        assert!((mid.b - 0.5).abs() < 1e-6);
    }

    #[test]
    fn layout_tracks_slot_ranges() {
        let a = NumberSequence::constant(0.0);
        let b =
            NumberSequence::from_keypoints(vec![keypoint(0.0, 0.0, 1.0), keypoint(1.0, 0.0, 1.0)])
                .unwrap();
        let layout = EnvelopeLayout::new([&a, &b, &a, &a, &a, &a, &a, &a, &a, &a, &a, &a, &a, &a]);
        assert_eq!(layout.total(), 2);
        assert_eq!(layout.count(SequenceSlot::Transparency), 2);
        assert_eq!(layout.start(SequenceSlot::Squash), 2);
    }
}
