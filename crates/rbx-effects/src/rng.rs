//! The deterministic random-number policy shared by every effect.
//!
//! The generator is SplitMix64; a stream is seeded by hashing the effect's
//! full name with FNV-1a-64 and XORing the session effects seed. Every draw
//! advances the stream, including draws for degenerate ranges, so a sequence
//! of emitted particles consumes the same stream regardless of frame rate.

/// FNV-1a-64 offset basis.
pub const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a-64 prime.
pub const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Hashes a byte string with 64-bit FNV-1a.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Computes an effect seed from its full name and the session effects seed.
///
/// The seed is not re-derived after a rename or re-parent; callers compute it
/// once when the instance first enters the data model.
pub fn effect_seed(full_name: &str, session_seed: u64) -> u64 {
    fnv1a64(full_name.as_bytes()) ^ session_seed
}

/// A SplitMix64 stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

/// The increment applied before every SplitMix64 draw.
const SPLITMIX_INCREMENT: u64 = 0x9E37_79B9_7F4A_7C15;
const MIX_A: u64 = 0xBF58_476D_1CE4_E5B9;
const MIX_B: u64 = 0x94D0_49BB_1331_11EB;

impl SplitMix64 {
    /// Starts a stream at `seed`; the first draw uses `seed + increment`.
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The raw state; the next draw advances it before mixing.
    pub const fn state(&self) -> u64 {
        self.state
    }

    /// Draws the next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(SPLITMIX_INCREMENT);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(MIX_A);
        z = (z ^ (z >> 27)).wrapping_mul(MIX_B);
        z ^ (z >> 31)
    }

    /// Draws a uniform value in `[0, 1)` with 53 bits of precision.
    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1_u64 << 53) as f64))
    }

    /// Draws a uniform `f32` in `[0, 1)`.
    pub fn uniform_f32(&mut self) -> f32 {
        self.uniform() as f32
    }

    /// Draws a uniform value in `[min, max]`.
    ///
    /// The range is not re-ordered; callers pass an ordered range. A
    /// degenerate range still consumes one draw.
    pub fn range(&mut self, min: f32, max: f32) -> f32 {
        let unit = self.uniform();
        (f64::from(min) + (f64::from(max) - f64::from(min)) * unit) as f32
    }

    /// Draws a uniform value in `[-radius, radius]`.
    pub fn signed_range(&mut self, radius: f32) -> f32 {
        let unit = self.uniform();
        (f64::from(radius) * (2.0 * unit - 1.0)) as f32
    }

    /// Draws an integer in `0..n`.
    ///
    /// `n == 0` has no valid value and returns 0 without consuming a draw
    /// only when the caller is expected to handle the empty case; callers in
    /// this crate always pass a positive count. A positive `n` consumes one
    /// uniform draw.
    pub fn integer(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let unit = self.uniform();
        ((unit * f64::from(n)) as u32).min(n - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::{SplitMix64, effect_seed, fnv1a64};

    #[test]
    fn fnv1a_matches_vector_seed() {
        assert_eq!(
            fnv1a64(b"Workspace.P.Att.ParticleEmitter"),
            0x71f1_e879_0d8f_013f
        );
        assert_eq!(
            effect_seed("Workspace.P.Att.ParticleEmitter", 0),
            0x71f1_e879_0d8f_013f
        );
        assert_eq!(
            effect_seed("Workspace.P.Att.ParticleEmitter", 1),
            0x71f1_e879_0d8f_013e
        );
    }

    #[test]
    fn splitmix_first_draws_match_spec() {
        let stream = &mut SplitMix64::new(0x71f1_e879_0d8f_013f);
        let expected = [
            0.102_850_615,
            0.155_576_496,
            0.214_897_387,
            0.512_820_908,
            0.753_512_588,
            0.923_600_519,
            0.853_442_509,
            0.521_717_884,
            0.062_197_970,
            0.345_684_050,
            0.761_130_202,
            0.389_982_178,
        ];
        for value in expected {
            let drawn = stream.uniform();
            assert!((drawn - value).abs() < 1e-9, "{drawn} != {value}");
        }
    }

    #[test]
    fn degenerate_range_still_advances() {
        let mut stream = SplitMix64::new(7);
        let first = stream.uniform();
        let mut other = SplitMix64::new(7);
        assert_eq!(other.range(3.0, 3.0), 3.0);
        assert!((other.uniform() - first).abs() > 1e-12);
    }
}
