//! Deterministic seeded randomness for GUIDs, reserved codes and purchase ids.
//!
//! Test mode draws every random value from this stream. The algorithm is part
//! of the crate's behaviour: two runs with the same seed must produce the same
//! sequence. It is xoshiro256** seeded through SplitMix64; a 128-bit counter
//! mixed into the stream is not needed because the generator's period is far
//! beyond the 10,000 identifiers one process can request in a test.

/// The default seed: the ASCII bytes `rustblox`.
pub const DEFAULT_SEED: u64 = 0x7275_7374_626c_6f78;

/// A deterministic xoshiro256** generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeterministicRng {
    state: [u64; 4],
}

impl DeterministicRng {
    /// Seeds the generator.
    pub fn new(seed: u64) -> Self {
        let mut mixer = SplitMix64 { state: seed };
        Self {
            state: [mixer.next(), mixer.next(), mixer.next(), mixer.next()],
        }
    }

    /// Returns the next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        let result = self.state[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let temporary = self.state[1] << 17;
        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= temporary;
        self.state[3] = self.state[3].rotate_left(45);
        result
    }

    /// Fills a byte slice from the stream, little-endian per 64-bit word.
    pub fn fill_bytes(&mut self, bytes: &mut [u8]) {
        for chunk in bytes.chunks_mut(8) {
            let word = self.next_u64().to_le_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
    }

    /// Draws `count` bytes.
    pub fn bytes(&mut self, count: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; count];
        self.fill_bytes(&mut bytes);
        bytes
    }

    /// Draws `count` lowercase hexadecimal characters.
    pub fn hex(&mut self, count: usize) -> String {
        let mut text = String::with_capacity(count);
        while text.len() < count {
            let word = self.next_u64();
            for index in 0..16 {
                if text.len() == count {
                    break;
                }
                let digit = (word >> (index * 4)) & 0xf;
                text.push(char::from_digit(digit as u32, 16).expect("hex digit"));
            }
        }
        text
    }
}

impl Default for DeterministicRng {
    fn default() -> Self {
        Self::new(DEFAULT_SEED)
    }
}

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }
}

/// Formats 16 bytes as a lowercase version-4 UUID.
///
/// Bytes 6 and 8 are overwritten with the version and RFC 4122 variant bits.
pub fn uuid_from_bytes(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut text = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text.push(char::from_digit((byte >> 4) as u32, 16).expect("hex digit"));
        text.push(char::from_digit((byte & 0x0f) as u32, 16).expect("hex digit"));
    }
    text
}

/// Generates version-4 UUIDs from a deterministic stream.
#[derive(Debug, Clone)]
pub struct GuidGenerator {
    rng: DeterministicRng,
}

impl GuidGenerator {
    /// Creates a generator with the given seed.
    pub fn new(seed: u64) -> Self {
        Self {
            rng: DeterministicRng::new(seed),
        }
    }

    /// Draws the next UUID, optionally wrapped in curly braces.
    pub fn next_guid(&mut self, wrap_in_curly_braces: bool) -> String {
        let mut bytes = [0u8; 16];
        self.rng.fill_bytes(&mut bytes);
        let uuid = uuid_from_bytes(bytes);
        if wrap_in_curly_braces {
            format!("{{{uuid}}}")
        } else {
            uuid
        }
    }
}

impl Default for GuidGenerator {
    fn default() -> Self {
        Self::new(DEFAULT_SEED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injected_bytes_set_version_and_variant() {
        let bytes = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        assert_eq!(
            uuid_from_bytes(bytes),
            "00112233-4455-4677-8899-aabbccddeeff"
        );
        assert_eq!(
            uuid_from_bytes([0u8; 16]),
            "00000000-0000-4000-8000-000000000000"
        );
    }

    #[test]
    fn same_seed_same_stream() {
        let mut first = GuidGenerator::new(0);
        let mut second = GuidGenerator::new(0);
        for _ in 0..100 {
            assert_eq!(first.next_guid(true), second.next_guid(true));
        }
    }

    #[test]
    fn generated_values_are_distinct_and_well_formed() {
        let mut generator = GuidGenerator::new(DEFAULT_SEED);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..10_000 {
            let guid = generator.next_guid(false);
            assert_eq!(guid.len(), 36);
            let bytes = guid.as_bytes();
            assert_eq!(bytes[8], b'-');
            assert_eq!(bytes[13], b'-');
            assert_eq!(bytes[18], b'-');
            assert_eq!(bytes[23], b'-');
            assert_eq!(bytes[14], b'4');
            assert!(matches!(bytes[19], b'8' | b'9' | b'a' | b'b'));
            assert!(seen.insert(guid));
        }
    }

    #[test]
    fn braces_are_optional() {
        let mut generator = GuidGenerator::new(7);
        assert_eq!(generator.next_guid(true).len(), 38);
        assert_eq!(generator.next_guid(false).len(), 36);
    }
}
