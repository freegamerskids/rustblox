//! Build-specific `0x8A` join security material.
//!
//! The current `0x8A` message carries three build-dependent values: a
//! `security_key` string, a pair of ticket-hash words, and a `crypto_hash`
//! string. None of them is join material; the official client derives all three
//! at send time from constants in the executable. The derivation, the binary
//! addresses and the confidence labels live in
//! `docs/spec/join-ticket-encryption.md` §6.4–6.5.
//!
//! This module pins the desktop build `0.750.0.7502041`. The security key is a
//! public build constant, not a secret: every client of the build sends the
//! same bytes.
//!
//! # The key
//!
//! The builder at `0x105aa12dc` starts from the 40-byte ASCII literal at
//! `0x106d48734`, appends `b'!'` (`0x106b31f6e`), then for `k = 0, 8, 16, 24`
//! appends one little-endian byte of each of:
//!
//! 1. `0xC2FDF7B3` (constant at `0x1069aab4c`),
//! 2. `u32` at `0x10777a518` = `0xEBFF54BE`,
//! 3. `mix(u32 at 0x10777a510 * 0x763A05DD)` = [`SECURITY_MIX_1`],
//! 4. `mix(u32 at 0x10777a510 * u32 at 0x10777a514 * 0x763A05DD)`
//!    = [`SECURITY_MIX_2`],
//!
//! and finally `b'.'` (`0x2e`). `mix` is the SIMD table mixer at `0x105aa0dc9`;
//! the two mixed words are frozen here because they are build constants.
//!
//! # The ticket hash
//!
//! The builder at `0x1057c3ef4` hashes the client-ticket String with XXH32 and
//! seed 1 (`0x1031edf13`), then passes the 32-bit result through the
//! build-specific mixer at `0x1057c4400` ([`mix32`]). It writes the mixer
//! output and `output + 0xF4520FF3` as two varuints.
//!
//! # The crypto hash
//!
//! `0x105aa1860` builds a 32-byte buffer from the two hash words and XORs it
//! with the keystream seeded by that buffer, *in place over the `crypto_hash`
//! String copy* (`0x107ae6000`, via `0x102d725cb`). That String is
//! zero-initialised by the static initialiser at `0x105aa2197` and has no other
//! writer, so in this build the field is an empty varstring. The 32-byte buffer
//! is still recorded and exposed by [`crypto_hash_seed`] because it is the
//! actual mixer output and future builds may carry a non-empty base string.

use crate::roblox::messages::ClientInfoV1;

/// The build word XORed into the `0x92` place nonce (`0x105aa0fbf`).
///
/// The official `0x92` writer (`0x1057c772e`) draws one random 32-bit word,
/// calls the constant mixer at `0x105aa0fbf`, and writes the zigzag varint
/// `(random << 32) | (random ^ PLACE_NONCE_MIX)`. The mixer is the desktop
/// table mixer at `0x105aa0dc9` over
/// `mix(0x10777a510 * 0x10777a514 * 0x8314B55D) ^ ((mix(0x10777a510 *
/// 0x763A05DD) & 0xFFFF) | 0xF7B30000)`. This constant was checked by
/// executing `0x105aa0dc9` from a relocated image:
/// `mix(0x0867D029) = 0x47FD0700`, `mix(0xEAFBDF7F) = 0xB76A7F4F`, hence
/// `0x47FD0700 ^ 0xF7B37F4F = 0xB04E784F`. The value is per build, not a
/// secret; `docs/spec/join-ticket-encryption.md` §7 records the builder.
pub const PLACE_NONCE_MIX: u32 = 0xB04E_784F;

/// The Android build's `0x92` mix word.
///
/// Read from the official Android client's live `0x92` (`92 c38089a0c98ca46a`
/// decodes to halves `0xFF95B7CD`/`0xB5FEDFDE`, whose XOR is this word);
/// `docs/spec/rtcio-app.md` §8.14.
pub const ANDROID_PLACE_NONCE_MIX: u32 = 0x4A6B_6813;

/// Builds the `0x92` nonce bit pattern from one random 32-bit word.
///
/// The wire value is the returned `u64` interpreted as an `i64` and written as
/// a zigzag varint. The official client uses the same random word in both
/// halves; only 32 bits are fresh per message.
#[must_use]
pub const fn place_nonce(random: u32) -> u64 {
    ((random as u64) << 32) | ((random ^ PLACE_NONCE_MIX) as u64)
}

/// The 40-byte ASCII base of the `security_key` (`0x106d48734`).
pub const SECURITY_KEY_BASE: &[u8; 40] = b"p85ns4s719soo715rr06p50s11nq32628rq3pp91";

/// `mix(0xEAFBDF7F)`, where `0xEAFBDF7F = 0x10777a510 * 0x763A05DD` and `mix`
/// is the desktop mixer at `0x105aa0dc9`.
pub const SECURITY_MIX_1: u32 = 0xB76A_7F4F;

/// `mix(0xFB927EA9)`, where `0xFB927EA9 = 0x10777a510 * 0x10777a514 *
/// 0x763A05DD`.
pub const SECURITY_MIX_2: u32 = 0x0BD2_C540;

/// The mixed bytes that the `security_key` renders as 32 hex digits.
///
/// Measured on the live RtcIo `0x8A` (rtcio-app.md §17): the field is the build
/// base, `b'!'`, then these bytes written as **lowercase hex text** by a
/// `std::hex`/width-2/fill-`'0'` stream, then `b'.'` — 74 bytes, not the 58 raw
/// bytes an earlier reading assumed.
pub const SECURITY_MIX_BYTES: [u8; 16] = [
    0xB3, 0xBE, 0x4F, 0x40, 0xF7, 0x54, 0x7F, 0xC5, 0xFD, 0xFF, 0x6A, 0xD2, 0xC2, 0xEB, 0xB7, 0x0B,
];

/// The 74-byte `security_key` sent by build `0.750.0.7502041`.
///
/// [`SECURITY_KEY_BASE`], `b'!'`, [`SECURITY_MIX_BYTES`] as 32 lowercase hex
/// digits, `b'.'`.
pub const SECURITY_KEY: &[u8; 74] =
    b"p85ns4s719soo715rr06p50s11nq32628rq3pp91!b3be4f40f7547fc5fdff6ad2c2ebb70b.";

/// The `crypto_hash` varstring sent by build `0.750.0.7502041`.
///
/// The field is the in-place-XORed content of the empty `crypto_hash` String at
/// `0x107ae6000`; an empty String has no bytes to mix, so the official client
/// sends an empty varstring.
pub const CRYPTO_HASH: &[u8] = &[];

/// XXH32 with an explicit seed, as called by the `0x8A` builder.
///
/// Matches the reference XXH32 algorithm (`0x1031edf13`); the builder passes
/// seed 1.
#[must_use]
pub fn xxh32(bytes: &[u8], seed: u32) -> u32 {
    const P1: u32 = 0x9E37_79B1;
    const P2: u32 = 0x85EB_CA77;
    const P3: u32 = 0xC2B2_AE3D;
    const P4: u32 = 0x27D4_EB2F;
    const P5: u32 = 0x1656_67B1;

    fn round(accumulator: u32, lane: u32) -> u32 {
        accumulator
            .wrapping_add(lane.wrapping_mul(P2))
            .rotate_left(13)
            .wrapping_mul(P1)
    }

    fn lane(bytes: &[u8], index: usize) -> u32 {
        u32::from_le_bytes([
            bytes[index],
            bytes[index + 1],
            bytes[index + 2],
            bytes[index + 3],
        ])
    }

    let mut index = 0;
    let mut hash = if bytes.len() >= 16 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while index + 16 <= bytes.len() {
            v1 = round(v1, lane(bytes, index));
            v2 = round(v2, lane(bytes, index + 4));
            v3 = round(v3, lane(bytes, index + 8));
            v4 = round(v4, lane(bytes, index + 12));
            index += 16;
        }
        v1.rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18))
    } else {
        seed.wrapping_add(P5)
    };

    hash = hash.wrapping_add(bytes.len() as u32);
    while index + 4 <= bytes.len() {
        hash = hash.wrapping_add(lane(bytes, index).wrapping_mul(P3));
        hash = hash.rotate_left(17).wrapping_mul(P4);
        index += 4;
    }
    while index < bytes.len() {
        hash = hash.wrapping_add(u32::from(bytes[index]).wrapping_mul(P5));
        hash = hash.rotate_left(11).wrapping_mul(P1);
        index += 1;
    }

    hash ^= hash >> 15;
    hash = hash.wrapping_mul(P2);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(P3);
    hash ^= hash >> 16;
    hash
}

/// The build-specific ticket-hash mixer at `0x1057c4400`.
///
/// The binary reads two per-build words, `C1 = 0x557BB5D7` (`0x10777a514`) and
/// `C2 = 0x752FAB0B` (`0x10777a510`), derives the branch word
/// `r14 = (C1 + 0x763A05DD) * C2`, and selects constants and rotation amounts
/// from its bits plus a table comparison. For this build `r14 = 0xDF3C4CBC`
/// and the selected path reduces to the straight-line mixing below. The
/// selection was checked against the image with 200 random words.
#[must_use]
pub fn mix32(word: u32) -> u32 {
    const C1: u32 = 0x557B_B5D7;
    const C2: u32 = 0x752F_AB0B;

    let mut a = C1.wrapping_add(word).rotate_left(25);
    a = a.wrapping_sub(C2);
    let b = C2.wrapping_mul(a).rotate_left(13);
    let c = (C1 ^ C2.wrapping_sub(b)).rotate_left(17);
    let d = 0u32
        .wrapping_sub(C1)
        .wrapping_sub(C2)
        .wrapping_add(c)
        .rotate_left(23);
    let e = C2.wrapping_add(d.wrapping_neg());
    let f = e.wrapping_add(C1).rotate_left(3) ^ C2;
    f.wrapping_neg()
}

/// The wire ticket-hash word for a client ticket: `mix32(XXH32(ticket, 1))`.
#[must_use]
pub fn ticket_hash(ticket: &[u8]) -> u64 {
    u64::from(mix32(xxh32(ticket, 1)))
}

/// The `security_key` the official Android client build `2.748.0.1527` sends.
///
/// Read from that client's own `0x8A` on a successful live join
/// (`docs/spec/rtcio-app.md` §8.14). Like [`SECURITY_KEY`] it is a public
/// per-build constant: every Android client of the build sends these bytes.
pub const ANDROID_SECURITY_KEY: &[u8; 74] =
    b"2e427f51c4dab762fe9e3471c6cfa1650841723b!108436f131d17236c0501b0a6f739404.";

/// The ticket-hash mixer of the Android build `2.748.0.1527`.
///
/// Same construction as [`mix32`] with that build's words: the per-build word
/// `C = 0x71375635` selects, through `C * 0x7DF4BBB0 = 0x4D87FB70`, a fixed
/// path through the mixer (`docs/spec/rtcio-app.md` §8.14). Checked against
/// the image on 5,000 random words and against the client's live `0x8A`.
#[must_use]
pub fn android_mix32(word: u32) -> u32 {
    const C: u32 = 0x7137_5635;
    const D: u32 = 0x557B_B5D7;

    let a = word
        .wrapping_add(D)
        .rotate_left(25)
        .wrapping_mul(D)
        .wrapping_add(0xFC3C_456F)
        .rotate_left(13);
    let b = (C.wrapping_sub(a) ^ C).rotate_left(15);
    let t = C.wrapping_add(D).wrapping_add(b).rotate_left(9);
    t.wrapping_sub(C).wrapping_add(D).rotate_left(29) ^ C
}

/// The client version the Android build reports (`ClientRobloxVersion`).
pub const ANDROID_CLIENT_VERSION: &str = "2.748.0.1527";

/// The `0x90` capability bytes the Android build writes after the protocol
/// word: `03`, then `0E` (the alternative value `64` is selected by a
/// client-side switch that is off in the observed joins).
pub const ANDROID_CLIENT_INFO_CAPABILITIES: [u8; 2] = [0x03, 0x0E];

/// The synchronised flag names the Android build lists in `0x90`, in wire
/// order, as observed on its live joins (`docs/spec/rtcio-app.md` §8.14).
pub const ANDROID_CLIENT_INFO_SYNC_FLAGS: [&str; 54] = [
    "AnimGraphServerAuthorityValueNodes",
    "UserPlayerScriptsRefactor4",
    "UserPlayerScriptsRefactor2",
    "AnimGraphServerAuthorityPhaseSyncSkip",
    "UserAbilitiesUserInterfaceF",
    "UserPlayerScriptsCCLIntegrationF",
    "UserServerAuthorityDontSetAutoRotate",
    "CLI198718SyncVer",
    "UserAbilitiesUserInterfaceC",
    "UserPlayerScriptsSAuthDirectAPIs",
    "AnimGraphServerAuthorityNodeIndices",
    "UserPlayerScriptsTapToMoveUsesIAS2",
    "UserPlayerScriptsImprovementA",
    "EnableTextChatHistoryReplay2",
    "CLI198718Ver",
    "UserPlayerScriptsCCLIntegrationDGA",
    "AnimGraphServerAuthorityFloatAttributes",
    "PlayerUserStoresEffectiveId",
    "UserAbilitiesUserInterfaceD",
    "UserPlayerScriptsCCLIntegrationH",
    "UserPlayerScriptsImprovementB",
    "AnimGraphValueNodes2",
    "UserPlayerScriptsSAuthDirectAPIs2",
    "SunsetRejectCharacterDeletions",
    "UserPlayerScriptsSupportTVRemoteKeycodes",
    "DebugTextChatWindowPhase3Defer",
    "UserPlayerScriptsPlayerControlState2GA",
    "UserPlayerScriptsImprovementC",
    "UserAbilitiesUserInterfaceG",
    "UserAbilitiesUserInterfaceE",
    "UserPlayerScriptsCCLIntegrationG",
    "UserPlayerScriptsCCLIntegrationA",
    "UserPlayerScriptsRefactor3",
    "UserPlayerScriptsRefactor1",
    "UserPlayerScriptsClassicThumbstickUsesIAS",
    "UserPlayerScriptsDynamicThumbstickUsesIAS",
    "UserPlayerScriptsCameraTouchUsesIAS",
    "UserPlayerScriptsPlayerControlState",
    "TerrainUndoUseCompressedChunks",
    "UserPlayerScriptsCCLIntegrationE",
    "TextChatWindowEnabledPhase2",
    "UserPlayerScriptsThumbstickContext",
    "UserPlayerScriptsUseScriptableBindings",
    "StudioOpenWithStreaming",
    "TextChatWindowEnabledPhase3",
    "UserPlayerScriptsCCLIntegrationB",
    "RCCChannelName",
    "DebugAdaptivePVCompressor",
    "SAuthLocallyPreservePVPosition",
    "AnimGraphFixLoopedClipDoubleAdvance",
    "AnimGraphFeatureMatch",
    "UserPlayerScriptsCCLIntegrationC",
    "UserPlayerScriptsImprovementD",
    "UserAbilitiesUserInterfaceH",
];

/// The `0x90` trailer the Android build appends after the document: seven
/// little-endian words, five literal and two mixed from the build word, all
/// constant for the build.
pub const ANDROID_CLIENT_INFO_TRAILER: [u32; 7] = [
    0x6FC0_3110,
    0x6FC0_3110,
    0x7350_D184,
    0x941B_7236,
    0x6FC0_3110,
    0x7B7B_1A25,
    0x0E3C_475F,
];

/// A client build whose `0x8A` identity rustblox reproduces.
///
/// The server checks the platform, the security key and the ticket-hash pair
/// together; each build derives the pair with its own mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClientBuild {
    /// The pinned desktop build `0.750.0.7502041`.
    #[default]
    Desktop,
    /// The Android build `2.748.0.1527`.
    Android,
}

impl ClientBuild {
    /// The `security_key` varstring.
    #[must_use]
    pub const fn security_key(self) -> &'static [u8] {
        match self {
            Self::Desktop => SECURITY_KEY,
            Self::Android => ANDROID_SECURITY_KEY,
        }
    }

    /// The `0x92` nonce bit pattern for one random word.
    #[must_use]
    pub const fn place_nonce(self, random: u32) -> u64 {
        let mix = match self {
            Self::Desktop => PLACE_NONCE_MIX,
            Self::Android => ANDROID_PLACE_NONCE_MIX,
        };
        ((random as u64) << 32) | ((random ^ mix) as u64)
    }

    /// The `0x8A` ticket-hash pair for a client ticket.
    #[must_use]
    pub fn ticket_hash_words(self, ticket: &[u8]) -> (u64, u64) {
        let word = xxh32(ticket, 1);
        let hash = u64::from(match self {
            Self::Desktop => mix32(word),
            Self::Android => android_mix32(word),
        });
        (hash, ticket_hash_xor(hash))
    }

    /// The version-1 `0x90` envelope this build writes, or `None` for the
    /// legacy one-byte form.
    #[must_use]
    pub fn client_info_v1(self, protocol_version: u32) -> Option<ClientInfoV1> {
        match self {
            Self::Desktop => None,
            Self::Android => Some(ClientInfoV1 {
                protocol_version,
                capabilities: ANDROID_CLIENT_INFO_CAPABILITIES.to_vec(),
                sync_flags: ANDROID_CLIENT_INFO_SYNC_FLAGS
                    .iter()
                    .map(|name| name.as_bytes().to_vec())
                    .collect(),
                trailer: ANDROID_CLIENT_INFO_TRAILER
                    .iter()
                    .flat_map(|word| word.to_le_bytes())
                    .collect(),
            }),
        }
    }
}

/// The second wire ticket-hash word: `ticket_hash + 0xF4520FF3` mod 2^32.
#[must_use]
pub fn ticket_hash_xor(hash: u64) -> u64 {
    u64::from((hash as u32).wrapping_add(0xF452_0FF3))
}

/// The 32-byte buffer mixed at `0x105aa1860` for a client ticket.
///
/// The official builder passes the two wire hash words as `(A, B) =
/// (mix32(XXH32(ticket, 1)), XXH32(ticket, 1))` and this recurrence fills the
/// buffer: `buf[2i] = A as u8`, `buf[2i + 1] = B as u8`, then
/// `A = (A >> 8) + B`, `B = (B << 8) + A`. In this build that buffer is the
/// keystream seed for the empty [`CRYPTO_HASH`] base string, so it does not
/// reach the wire; it is exposed for the spec and for future builds.
#[must_use]
pub fn crypto_hash_seed(ticket: &[u8]) -> [u8; 32] {
    let h1 = xxh32(ticket, 1);
    let mut a = mix32(h1);
    let mut b = h1;
    let mut buffer = [0u8; 32];
    for pair in buffer.as_chunks_mut::<2>().0 {
        pair[0] = a as u8;
        pair[1] = b as u8;
        a = (a >> 8).wrapping_add(b);
        b = (b << 8).wrapping_add(a);
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_nonce_matches_the_image_constant() {
        // `0x105aa0fbf` was executed from the relocated image:
        // `mix(0x0867D029) = 0x47FD0700` and the low half of
        // `mix(0xEAFBDF7F) | 0xF7B30000` is `0xF7B37F4F`, so the XOR is
        // `0xB04E784F`. The high half is the random word itself.
        assert_eq!(PLACE_NONCE_MIX, 0xB04E_784F);
        assert_eq!(place_nonce(0), 0x0000_0000_B04E_784F);
        assert_eq!(place_nonce(0x1234_5678), 0x1234_5678_A27A_2E37);
    }

    #[test]
    fn security_key_matches_the_build_vector() {
        assert_eq!(SECURITY_KEY.len(), 74);
        assert_eq!(
            SECURITY_KEY,
            b"p85ns4s719soo715rr06p50s11nq32628rq3pp91!b3be4f40f7547fc5fdff6ad2c2ebb70b."
        );
    }

    #[test]
    fn security_key_composes_from_the_recorded_words() {
        let mut words = [0u8; 16];
        let mut offset = 0;
        for shift in (0..32).step_by(8) {
            for word in [0xC2FD_F7B3u32, 0xEBFF_54BE, SECURITY_MIX_1, SECURITY_MIX_2] {
                words[offset] = (word >> shift) as u8;
                offset += 1;
            }
        }
        assert_eq!(words, SECURITY_MIX_BYTES);
        let mut key = Vec::with_capacity(74);
        key.extend_from_slice(SECURITY_KEY_BASE);
        key.push(b'!');
        for byte in SECURITY_MIX_BYTES {
            key.extend_from_slice(format!("{byte:02x}").as_bytes());
        }
        key.push(b'.');
        assert_eq!(key.as_slice(), SECURITY_KEY.as_slice());
    }

    #[test]
    fn android_mixer_matches_the_image() {
        // Executed from the Android image's builder (C word 0x71375635).
        for (word, mixed) in [
            (0x0000_0000, 0x60C3_A877),
            (0x0000_0001, 0xA8C3_A80D),
            (0xDEAD_BEEF, 0xF1CA_699E),
            (0x1234_5678, 0x0670_837F),
            (0xFFFF_FFFF, 0x38C3_A80C),
            // The live client's own pair: XXH32(ticket, 1) and its wire word.
            (0x4467_2622, 0xE03E_559D),
        ] {
            assert_eq!(android_mix32(word), mixed, "{word:#010x}");
        }
        assert_eq!(ticket_hash_xor(0xE03E_559D), 0xD490_6590);
    }

    #[test]
    fn crypto_hash_is_empty_in_this_build() {
        assert!(CRYPTO_HASH.is_empty());
        assert_eq!(
            CRYPTO_HASH,
            crate::roblox::messages::SubmitTicket::current(1, b"T".to_vec(), 36).crypto_hash()
        );
    }

    #[test]
    fn xxh32_matches_the_spec_vectors() {
        assert_eq!(xxh32(b"", 0), 0x02CC_5D05);
        assert_eq!(xxh32(b"", 1), 0x0B2C_B792);
        assert_eq!(xxh32(b"a", 0), 0x550D_7456);
        assert_eq!(xxh32(b"synthetic-ticket-bytes", 1), 0x727E_F769);
        assert_eq!(xxh32(b"join-ticket-test-vector", 1), 0x5BE0_7840);
    }

    #[test]
    fn mix32_matches_the_image() {
        assert_eq!(mix32(0), 0xD184_B644);
        assert_eq!(mix32(1), 0xD18E_B644);
        assert_eq!(mix32(u32::MAX), 0xD1BA_B644);
        assert_eq!(mix32(0x1234_5678), 0x26B9_72F5);
    }

    #[test]
    fn submit_ticket_emits_the_build_material() {
        use crate::roblox::messages::{JoinLimits, SubmitTicket};

        let ticket = SubmitTicket::current(12_345, b"TICKET".to_vec(), 36);
        assert_eq!(ticket.security_key(), SECURITY_KEY);
        assert_eq!(ticket.crypto_hash(), CRYPTO_HASH);

        let encoded = ticket.encode(&JoinLimits::DEFAULT).unwrap();
        assert_eq!(encoded.first(), Some(&0x8A));
        assert!(
            encoded
                .windows(SECURITY_KEY.len())
                .any(|window| window == SECURITY_KEY),
            "the security key must be carried verbatim"
        );
        match SubmitTicket::decode(&encoded, &JoinLimits::DEFAULT).unwrap() {
            SubmitTicket::Current(decoded) => {
                assert_eq!(decoded.security_key.as_slice(), SECURITY_KEY.as_slice());
                assert_eq!(decoded.crypto_hash.as_slice(), CRYPTO_HASH);
                assert_eq!(decoded.ticket_hash, 0xF1BF_114E);
                assert_eq!(decoded.ticket_hash_xor, 0xE611_2141);
            }
            SubmitTicket::Legacy(_) => panic!("expected the current layout"),
        }
    }

    #[test]
    fn ticket_hash_vector() {
        let hash = ticket_hash(b"TICKET");
        assert_eq!(hash, 0xF1BF_114E);
        assert_eq!(ticket_hash_xor(hash), 0xE611_2141);
        assert_eq!(
            crypto_hash_seed(b"TICKET"),
            [
                0x4E, 0xB7, 0xC8, 0xC8, 0xF6, 0xF6, 0x7F, 0x7F, 0x5B, 0x5B, 0xC7, 0xC7, 0xDB, 0xDB,
                0xF4, 0xF4, 0x04, 0x04, 0x27, 0x27, 0x83, 0x83, 0xE1, 0xE1, 0x61, 0x61, 0xD8, 0xD8,
                0x56, 0x56, 0xE9, 0xE9,
            ]
        );
    }
}
