//! Dev-only live probe: fetch a fresh join script and exercise sealed OCR2
//! variants against the real RakNet edge.
//!
//! This is a probe, not part of the player: it never runs as a shipped binary,
//! it never writes credential or join material to disk, and it prints only
//! lengths and short prefixes of session values. A fresh Game Join request is
//! made for every variant, and attempts are paced at well under two per
//! second.
//!
//! ```sh
//! cargo run -p player --example join_probe -- \
//!     --place 920587237 --credential-file .roblosecurity
//! ```
//!
//! The matrix varies one field at a time against the baseline documented in
//! `docs/spec/join-security.md` §2.2. Every received datagram is recorded for
//! three seconds and summarized; `--hex` prints the first bytes.

use std::fmt::Write as FmtWrite;
use std::net::{SocketAddr, UdpSocket};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use player::engine::auth::{
    LiveTicketProvider, PlaceJoin, PlaceTarget, SessionCredential, SystemTicketClock,
    TicketProvider as _, UreqTicketHttp,
};
use rbx_net::roblox::join_security::aead;
use rbx_net::roblox::join_security::keys::KeyPair;
use sha2::{Digest as _, Sha256, Sha512};

/// RakNet offline magic sent on every offline handshake message.
const MAGIC: [u8; 16] = [
    0x00, 0xFF, 0xFF, 0x00, 0xFE, 0xFE, 0xFE, 0xFE, 0xFD, 0xFD, 0xFD, 0xFD, 0x12, 0x34, 0x56, 0x78,
];
/// Open Connection Request 1 (current profile).
const ID_OCR1: u8 = 0x7B;
/// Open Connection Reply 1 (current profile).
const ID_REPLY1: u8 = 0x7E;
/// Open Connection Request 2 (current profile).
const ID_OCR2: u8 = 0x78;
/// Open Connection Reply 2 (current profile).
const ID_REPLY2: u8 = 0x7D;
/// The handshake nonce counter base, `"UniqueNu"` little-endian.
const NONCE_BASE: u64 = 0x754E_6575_7169_6E55;
/// The capability bitmap the 0.745 capture carries.
const CAPTURE_CAPS: u64 = 0x4000_B80880;
/// The capability base constant `0x102baa27f` builds before its flag bits.
const BASE_CAPS: u64 = 0x4000_B00800;
/// MTU the client asks for in OCR1.
const CLIENT_MTU: u16 = 1200;
/// Reply wait, in milliseconds.
const REPLY_WAIT_MS: u64 = 3000;
/// Reply 1 wait, in milliseconds.
const REPLY1_WAIT_MS: u64 = 1500;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("join_probe: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut place = 920_587_237;
    let mut credential_file = None;
    let mut dump_hex = false;
    let mut key_override = None;
    let mut only = None;
    let mut preauth = None;
    let mut matrix = false;
    let mut keys = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--place" => {
                place = args
                    .next()
                    .ok_or("--place needs a value")?
                    .parse()
                    .map_err(|_| "--place is not an integer")?;
            }
            "--credential-file" => credential_file = args.next(),
            "--key" => key_override = Some(parse_key(&args.next().ok_or("--key needs hex")?)?),
            "--variant" => only = args.next(),
            "--preauth-key" => {
                let tag_and_key = args.next().ok_or("--preauth-key needs <tag>=<64-hex>")?;
                preauth = Some(parse_preauth(&tag_and_key, preauth)?);
            }
            "--pepper" => {
                let hex = args.next().ok_or("--pepper needs hex")?;
                let mut pepper = Vec::new();
                for byte in hex.as_bytes().chunks(2) {
                    let pair = std::str::from_utf8(byte)?;
                    pepper.push(u8::from_str_radix(pair, 16)?);
                }
                PREAUTH_PEPPER.with(|cell| *cell.borrow_mut() = pepper);
            }
            "--keys" => keys = true,
            "--matrix" => matrix = true,
            "--hex" => dump_hex = true,
            "--help" | "-h" => {
                println!(
                    "usage: join_probe --place <ID> --credential-file <FILE> \
                     [--variant <NAME>] [--key <64-hex>] \
                     [--preauth-key <tag>=<64-hex>] [--pepper <hex>] \
                     [--matrix] [--hex]"
                );
                return Ok(());
            }
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let Some(credential_file) = credential_file else {
        return Err("--credential-file is required".into());
    };
    let mut cookie = std::fs::read(credential_file)?;
    while cookie.last().is_some_and(|byte| byte.is_ascii_whitespace()) {
        cookie.pop();
    }
    let credential = SessionCredential::new(cookie)?;
    let target = PlaceTarget::matchmaking(place);
    let mut provider = LiveTicketProvider::new(UreqTicketHttp::new(), SystemTicketClock);
    if keys {
        return inspect_keys(&mut provider, &credential, &target);
    }

    println!(
        "{:<30} {:<16} {:<7} {:>5} {:>6} replies",
        "variant", "reply1", "rx#", "mtu", "pad"
    );
    let sweep = if matrix { MATRIX } else { VARIANTS };
    if matrix {
        dump_hex = true;
    }
    for variant in sweep {
        if only.as_deref().is_some_and(|name| name != variant.name) {
            continue;
        }
        let ticket = match provider.place_ticket(&credential, &target) {
            Ok(ticket) => ticket,
            Err(error) => {
                println!("{:<26} ticket error: {error:?}", variant.name);
                continue;
            }
        };
        let join = ticket.join();
        match one_attempt(
            join,
            variant,
            key_override.as_ref(),
            preauth.as_ref(),
            dump_hex,
        ) {
            Ok(report) => println!("{report}"),
            Err(error) => println!("{:<26} probe error: {error}", variant.name),
        }
        // At most ~1.4 attempts per second, including ticket acquisition.
        std::thread::sleep(Duration::from_millis(650));
    }
    Ok(())
}

/// The probe matrix. Every row changes one field against `baseline`.
const VARIANTS: &[Variant] = &[
    Variant {
        name: "baseline-ephemeral",
        key: KeySource::Ephemeral,
        kex: 5,
        addr: AddrSource::Relay,
        mtu: MtuSource::Cap1200,
        pad: PadSource::Minus71,
        caps: CAPTURE_CAPS,
        second: SecondU64::Random,
        rupp: RuppMode::Full,
        header_version: 3,
        box_version: 4,
        body: BodyMode::Sealed,
        record: RecordMode::Absent,
        echo: EchoMode::Paired,
        half: SealHalf::ClientToServer,
    },
    Variant {
        name: "document-key",
        key: KeySource::Document,
        ..Variant::baseline()
    },
    Variant {
        name: "document-first",
        key: KeySource::DocumentFirst,
        ..Variant::baseline()
    },
    Variant {
        name: "document-inner-addr",
        addr: AddrSource::Inner,
        ..Variant::baseline()
    },
    Variant {
        name: "document-reply-mtu",
        mtu: MtuSource::Reply,
        pad: PadSource::Minus71,
        ..Variant::baseline()
    },
    Variant {
        name: "document-pad40",
        pad: PadSource::Minus40,
        ..Variant::baseline()
    },
    Variant {
        name: "document-caps-base",
        caps: BASE_CAPS,
        ..Variant::baseline()
    },
    Variant {
        name: "document-connid-zero",
        second: SecondU64::Zero,
        ..Variant::baseline()
    },
    Variant {
        name: "document-bare",
        rupp: RuppMode::Bare,
        ..Variant::baseline()
    },
    Variant {
        name: "document-empty-rupp",
        rupp: RuppMode::Empty,
        ..Variant::baseline()
    },
    Variant {
        name: "document-kex0",
        kex: 0,
        ..Variant::baseline()
    },
    Variant {
        name: "document-header4",
        header_version: 4,
        ..Variant::baseline()
    },
    Variant {
        name: "document-box3",
        box_version: 3,
        ..Variant::baseline()
    },
];

/// The falsification sweep `--matrix` runs: reachability controls, the
/// plaintext profile, and the preauth-verdict ladder of
/// `docs/spec/preauth-tokens.md` §2.4. One variable per row against the sealed
/// absent-record baseline, which is included as the in-process control.
const MATRIX: &[Variant] = &[
    Variant {
        name: "matrix-baseline",
        ..Variant::baseline()
    },
    Variant {
        name: "plaintext-current",
        body: BodyMode::PlainCurrent,
        pad: PadSource::None,
        ..Variant::baseline()
    },
    Variant {
        name: "plaintext-current-padded",
        body: BodyMode::PlainCurrent,
        ..Variant::baseline()
    },
    Variant {
        name: "plaintext-legacy",
        body: BodyMode::PlainLegacy,
        pad: PadSource::None,
        ..Variant::baseline()
    },
    Variant {
        name: "plaintext-current-bare",
        body: BodyMode::PlainCurrent,
        pad: PadSource::None,
        rupp: RuppMode::Bare,
        ..Variant::baseline()
    },
    Variant {
        name: "garbage-datagram",
        body: BodyMode::Garbage,
        pad: PadSource::None,
        ..Variant::baseline()
    },
    Variant {
        name: "ocr1-repeat",
        body: BodyMode::Ocr1Again,
        pad: PadSource::None,
        ..Variant::baseline()
    },
    Variant {
        name: "ocr1-badver-4",
        body: BodyMode::Ocr1BadVersion(4),
        pad: PadSource::None,
        ..Variant::baseline()
    },
    Variant {
        name: "ocr1-badver-6",
        body: BodyMode::Ocr1BadVersion(6),
        pad: PadSource::None,
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag1",
        record: RecordMode::Mismatch { tag: 1 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag2",
        record: RecordMode::Mismatch { tag: 2 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag3",
        record: RecordMode::Mismatch { tag: 3 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag4",
        record: RecordMode::Mismatch { tag: 4 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag5",
        record: RecordMode::Mismatch { tag: 5 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag6",
        record: RecordMode::Mismatch { tag: 6 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag12",
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain50-tag12-13",
        record: RecordMode::Mismatch50 {
            tag0: 0x12,
            tag1: 0x13,
        },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-legacy32",
        record: RecordMode::Legacy32,
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag12-kex0",
        kex: 0,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag12-pad40",
        pad: PadSource::Minus40,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag0",
        record: RecordMode::Mismatch { tag: 0 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag7",
        record: RecordMode::Mismatch { tag: 7 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag8",
        record: RecordMode::Mismatch { tag: 8 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag17",
        record: RecordMode::Mismatch { tag: 0x11 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag19",
        record: RecordMode::Mismatch { tag: 0x13 },
        ..Variant::baseline()
    },
    // The kex field's own ladder: an exact-version compare would accept the
    // server's configured id, which the join's `send` only hints at.
    Variant {
        name: "kex1-absent",
        kex: 1,
        ..Variant::baseline()
    },
    Variant {
        name: "kex2-absent",
        kex: 2,
        ..Variant::baseline()
    },
    Variant {
        name: "kex3-absent",
        kex: 3,
        ..Variant::baseline()
    },
    Variant {
        name: "kex4-absent",
        kex: 4,
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag5-kex1",
        kex: 1,
        record: RecordMode::Mismatch { tag: 5 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag12-kex1",
        kex: 1,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    // The box-echo layout fork: the 0.745 shape echoes both records.
    Variant {
        name: "echo745-tag12",
        record: RecordMode::Mismatch { tag: 0x12 },
        echo: EchoMode::Both,
        ..Variant::baseline()
    },
    Variant {
        name: "echo745-tag5",
        record: RecordMode::Mismatch { tag: 5 },
        echo: EchoMode::Both,
        ..Variant::baseline()
    },
    Variant {
        name: "box-noecho",
        echo: EchoMode::None,
        ..Variant::baseline()
    },
    // The kex-0 ladder: `kex = 0` selects the four built-in constants, which
    // is the only path that needs no KeyRing material. Run with `--key`.
    Variant {
        name: "kex0-builtin-kb",
        kex: 0,
        ..Variant::baseline()
    },
    Variant {
        name: "kex0-builtin-ka",
        kex: 0,
        half: SealHalf::ServerToClient,
        ..Variant::baseline()
    },
    // The peer-key ladder with a `Failover` chain, so the box is opened: the
    // join's `EphemeralEarlyPubKey` is the deployment's
    // `RakNetEphemeralEarlyPublicKey` v1, the pair the four-key peer opens
    // with; the document's `RakNetEarlyPublicKey` v5 is the static pair.
    Variant {
        name: "chain-eph-tag12",
        key: KeySource::Ephemeral,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-eph-tag12-ka",
        key: KeySource::Ephemeral,
        record: RecordMode::Mismatch { tag: 0x12 },
        half: SealHalf::ServerToClient,
        ..Variant::baseline()
    },
    Variant {
        name: "chain-eph-tag5",
        key: KeySource::Ephemeral,
        record: RecordMode::Mismatch { tag: 5 },
        ..Variant::baseline()
    },
    // The post-open variables, in case the box opens and a later check drops
    // the attempt: the box's endpoint words, the MTU cap and the capability
    // word are only consumed after a successful open.
    Variant {
        name: "chain-eph-inner",
        key: KeySource::Ephemeral,
        addr: AddrSource::Inner,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-eph-mtu",
        key: KeySource::Ephemeral,
        mtu: MtuSource::Reply,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-eph-capsbase",
        key: KeySource::Ephemeral,
        caps: BASE_CAPS,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    // The box-key ladder, now that a mismatching chain yields `Failover` and
    // the box is actually opened: peer-key source x digest half.
    Variant {
        name: "chain-tag12-ka",
        record: RecordMode::Mismatch { tag: 0x12 },
        half: SealHalf::ServerToClient,
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag12-dockey",
        key: KeySource::Document,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag12-dockey-ka",
        key: KeySource::Document,
        record: RecordMode::Mismatch { tag: 0x12 },
        half: SealHalf::ServerToClient,
        ..Variant::baseline()
    },
    Variant {
        name: "chain-tag12-docfirst",
        key: KeySource::DocumentFirst,
        record: RecordMode::Mismatch { tag: 0x12 },
        ..Variant::baseline()
    },
    // The same shape minted from `--preauth-key` material; without that flag
    // the row degrades to the absent record and is the control again.
    Variant {
        name: "chain-minted",
        record: RecordMode::Minted,
        ..Variant::baseline()
    },
];

#[derive(Clone, Copy)]
struct Variant {
    name: &'static str,
    key: KeySource,
    kex: u16,
    addr: AddrSource,
    mtu: MtuSource,
    pad: PadSource,
    caps: u64,
    second: SecondU64,
    rupp: RuppMode,
    header_version: u8,
    box_version: u8,
    body: BodyMode,
    record: RecordMode,
    echo: EchoMode,
    half: SealHalf,
}

/// Which half of the derived pair seals the OCR2 box. The two-key client
/// writer uses `digest[32..64]`; the four-key peer opens with the same half
/// after its own derivation, so the other value is only a falsification row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SealHalf {
    /// `digest[32..64]` — the client-to-server half.
    ClientToServer,
    /// `digest[0..32]` — the server-to-client half.
    ServerToClient,
}

impl Variant {
    const fn baseline() -> Self {
        Self {
            name: "baseline",
            key: KeySource::Document,
            kex: 5,
            addr: AddrSource::Relay,
            mtu: MtuSource::Cap1200,
            pad: PadSource::Minus71,
            caps: CAPTURE_CAPS,
            second: SecondU64::Random,
            rupp: RuppMode::Full,
            header_version: 3,
            box_version: 4,
            body: BodyMode::Sealed,
            record: RecordMode::Absent,
            echo: EchoMode::Paired,
            half: SealHalf::ClientToServer,
        }
    }
}

/// Which record bytes the sealed box echoes after the endpoint words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EchoMode {
    /// `len1 ‖ string1` (the 0.750 writer), or one zero byte when absent.
    Paired,
    /// `len0 ‖ string0 ‖ len1 ‖ string1` (the 0.745 capture's shape).
    Both,
    /// Nothing at all; the box ends after `addr_word`.
    None,
}

/// What the attempt sends as the OCR2 payload.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyMode {
    /// The sealed 0x750 handshake box.
    Sealed,
    /// The plaintext (security-off) OCR2 body under the current id.
    PlainCurrent,
    /// The plaintext body under the legacy id (`0x07`).
    PlainLegacy,
    /// A datagram that is not an OCR2 at all: the receive-path control.
    Garbage,
    /// A second OCR1: proves the offline handler answers after the Reply 1.
    Ocr1Again,
    /// An OCR1 with an unsupported protocol version. A real RakNet peer
    /// answers `Incompatible Protocol Version` (0x19), which distinguishes
    /// "the peer parses and rejects" from "nothing reaches the peer".
    Ocr1BadVersion(u8),
}

/// Which preauthentication record the header and box carry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordMode {
    /// `A=0,len0=0` in the header and a zero echo byte in the box.
    Absent,
    /// A well-formed 33-byte chain whose token cannot match: the verifier
    /// returns `Failover` when the tag has KeyRing material and `Fail`
    /// otherwise (`docs/spec/preauth-tokens.md` §2.4).
    Mismatch { tag: u8 },
    /// A well-formed 50-byte chain (two mismatching records).
    Mismatch50 { tag0: u8, tag1: u8 },
    /// The legacy 32-byte form (implicit tag 6).
    Legacy32,
    /// Minted from CLI-supplied `PreAuthKey` material (`--preauth-key`).
    Minted,
}

#[derive(Clone, Copy)]
enum KeySource {
    /// `EphemeralEarlyPubKey` (the production path's first choice).
    Ephemeral,
    /// The `ClientPublicKeyData` entry with `id == send`.
    Document,
    /// The first version in the document.
    DocumentFirst,
}

#[derive(Clone, Copy)]
enum AddrSource {
    /// The public UDMUX relay the datagram is sent to.
    Relay,
    /// The private `MachineAddress` the RUPP header names.
    Inner,
}

#[derive(Clone, Copy)]
enum MtuSource {
    /// The client's 1200-byte cap.
    Cap1200,
    /// The MTU Reply 1 negotiated.
    Reply,
}

#[derive(Clone, Copy)]
enum PadSource {
    /// Pad the inner OCR2 to `mtu - 40 - 31`; the RUPP header then brings the
    /// UDP payload to `mtu - 40`.
    Minus71,
    /// Pad the inner OCR2 to `mtu - 40`, matching the writer's own target.
    Minus40,
    /// Send the payload at its natural size.
    None,
}

#[derive(Clone, Copy)]
enum SecondU64 {
    Random,
    Zero,
}

#[derive(Clone, Copy)]
enum RuppMode {
    Full,
    Bare,
    Empty,
}

/// Prints the public key material the join supplies (public values only) and
/// whether the two fields carry the same bytes. Two fresh joins show whether
/// the values are per-join or per-deployment.
fn inspect_keys(
    provider: &mut LiveTicketProvider<UreqTicketHttp, SystemTicketClock>,
    credential: &SessionCredential,
    target: &PlaceTarget,
) -> Result<(), Box<dyn std::error::Error>> {
    for round in 0..2 {
        let ticket = provider.place_ticket(credential, target)?;
        let join = ticket.join();
        let ephemeral = join.server_early_public_key();
        let document = document_value(join, None);
        let document_first = document_value(join, Some(()));
        println!("join {round}:");
        match ephemeral {
            Some(key) => println!("  EphemeralEarlyPubKey  {}", hex(&key)),
            None => println!("  EphemeralEarlyPubKey  absent"),
        }
        match &document {
            Ok(key) => println!("  RakNetEarlyPublicKey  {}", hex(key)),
            Err(error) => println!("  RakNetEarlyPublicKey  error: {error}"),
        }
        match &document_first {
            Ok(key) => println!("  document first version {}", hex(key)),
            Err(error) => println!("  document first version error: {error}"),
        }
        if let (Some(a), Ok(b)) = (ephemeral, document) {
            println!("  equal: {}", a == b);
        }
        println!(
            "  text = {}",
            join.client_public_key_data().unwrap_or("<none>")
        );
        // A second join in the same run reveals per-join versus static values.
        std::thread::sleep(Duration::from_millis(650));
    }
    Ok(())
}

/// The plaintext OCR1 payload: id, magic, protocol version 5, the RUPP opt-in
/// byte, then zero padding to the MTU probe length.
fn ocr1_datagram() -> Vec<u8> {
    let payload_len = usize::from(CLIENT_MTU) - 28;
    let mut payload = Vec::with_capacity(payload_len);
    payload.push(ID_OCR1);
    payload.extend_from_slice(&MAGIC);
    payload.push(5);
    payload.push(1);
    payload.resize(payload_len, 0);
    payload
}

/// The plaintext (security-off) OCR2 body: id, magic, server address, MTU,
/// client GUID, supported version and capability word.
fn plaintext_ocr2(
    legacy: bool,
    address: [u8; 4],
    port: u16,
    mtu: u16,
    guid: u64,
    caps: u64,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(46);
    body.push(if legacy { 0x07 } else { ID_OCR2 });
    body.extend_from_slice(&MAGIC);
    body.push(4); // IPv4 address family discriminator
    for octet in address {
        body.push(!octet);
    }
    body.extend_from_slice(&port.to_be_bytes());
    body.extend_from_slice(&mtu.to_be_bytes());
    body.extend_from_slice(&guid.to_be_bytes());
    body.extend_from_slice(&36u32.to_be_bytes());
    body.extend_from_slice(&caps.to_be_bytes());
    body
}

/// A datagram that is not an OCR2: the receive-path control.
fn garbage_datagram(seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(160);
    for _ in 0..160 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push(state as u8);
    }
    out[0] = 0x42;
    out
}

/// A well-formed record whose tokens cannot match any KeyRing key, so the
/// verifier's verdict is `Failover` when the tag resolves and `Fail` when it
/// does not (`docs/spec/preauth-tokens.md` §2.4).
fn mismatch_record(mode: RecordMode) -> MintedRecord {
    /// Distinguishes rows minted inside one process even when the clock's
    /// granularity is coarser than a nanosecond.
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut prefix = [0u8; 16];
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(1)
        ^ serial.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    prefix[..8].copy_from_slice(&nanos.to_le_bytes());
    prefix[8..].copy_from_slice(&0x5A5A_A55A_0BAD_F00Du64.to_le_bytes());
    let token = |salt: u8| {
        let mut out = [0u8; 16];
        let mut state = nanos ^ 0x9E37_79B9_7F4A_7C15 ^ (u64::from(salt) << 56);
        for chunk in out.chunks_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
        }
        out
    };
    let mut string0 = prefix.to_vec();
    let mut string1 = prefix.to_vec();
    match mode {
        RecordMode::Mismatch { tag } => {
            string0.push(tag);
            string0.extend_from_slice(&token(1));
            string1.extend_from_slice(&token(6));
        }
        RecordMode::Mismatch50 { tag0, tag1 } => {
            string0.push(tag0);
            string0.extend_from_slice(&token(2));
            string0.push(tag1);
            string0.extend_from_slice(&token(3));
            string1.extend_from_slice(&token(6));
        }
        RecordMode::Legacy32 => {
            string0.extend_from_slice(&token(6));
            string1.extend_from_slice(&token(6));
        }
        RecordMode::Absent | RecordMode::Minted => {}
    }
    MintedRecord {
        outer_tag: 0x12,
        string0,
        string1,
    }
}

fn one_attempt(
    join: &PlaceJoin,
    variant: &Variant,
    key_override: Option<&[u8; 32]>,
    preauth: Option<&Preauth>,
    dump_hex: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let relay = join
        .udmux_endpoints
        .first()
        .ok_or("join has no UdmuxEndpoints")?;
    let token = join.token_value().ok_or("join has no TokenValue")?;
    let token: [u8; 16] = token.try_into().map_err(|_| "TokenValue is not 16 bytes")?;
    let machine = join
        .machine_address
        .as_deref()
        .ok_or("join has no MachineAddress")?;
    let port = join.server_port.ok_or("join has no ServerPort")?;
    let inner_ip = dot_quad(machine).ok_or("MachineAddress is not an IPv4 literal")?;
    let relay_addr: SocketAddr = format!("{}:{}", relay.address, relay.port).parse()?;
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(relay_addr)?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;

    // OCR1 with the RUPP opt-in byte the 0.750 client writes after the
    // protocol version.
    let ocr1 = ocr1_datagram();
    socket.send(&rupp(&token, inner_ip, port, &ocr1))?;

    let start = Instant::now();
    let mut reply1 = None;
    while start.elapsed() < Duration::from_millis(REPLY1_WAIT_MS) {
        let Some(datagram) = receive(&socket)? else {
            continue;
        };
        let (framing, payload) = strip_rupp(&datagram);
        if payload.first() == Some(&ID_REPLY1) && payload.len() >= 28 {
            let mtu = u16::from_be_bytes([payload[26], payload[27]]);
            let guid = u64::from_be_bytes(payload[17..25].try_into().unwrap_or([0; 8]));
            reply1 = Some((framing, mtu, guid));
            break;
        }
    }
    let Some((reply1_framing, reply_mtu, reply1_guid)) = reply1 else {
        return Ok(format!("{:<26} no Reply 1", variant.name));
    };

    let peer_key = match key_override {
        Some(key) => *key,
        None => match variant.key {
            KeySource::Ephemeral => join
                .server_early_public_key()
                .ok_or("join has no usable early public key")?,
            KeySource::Document => document_value(join, None)?,
            KeySource::DocumentFirst => document_value(join, Some(()))?,
        },
    };
    let keypair = KeyPair::generate()?;
    let (peer_addr, peer_port) = match variant.addr {
        AddrSource::Relay => {
            let ip = match relay_addr {
                SocketAddr::V4(v4) => v4.ip().octets(),
                SocketAddr::V6(_) => return Err("relay is not IPv4".into()),
            };
            (ip, relay.port)
        }
        AddrSource::Inner => (inner_ip, port),
    };
    let mtu = match variant.mtu {
        MtuSource::Cap1200 => CLIENT_MTU,
        MtuSource::Reply => reply_mtu,
    };
    let compute_guid = || {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(1);
        nanos ^ (u64::from(std::process::id()) << 32) ^ 0x5A5A_A55A_0BAD_F00D
    };
    let second = match variant.second {
        SecondU64::Random => compute_guid(),
        SecondU64::Zero => 0,
    };
    let record = match variant.record {
        RecordMode::Absent => None,
        RecordMode::Minted => preauth.map(|preauth| mint_record(preauth, variant, peer_key)),
        other => Some(mismatch_record(other)),
    };
    let mut datagram = match variant.body {
        BodyMode::Sealed => seal_ocr2(Ocr2Params {
            keypair: &keypair,
            peer_key: &peer_key,
            variant,
            mtu,
            addr: peer_addr,
            port: peer_port,
            second,
            record: record.as_ref(),
        })?,
        BodyMode::PlainCurrent => {
            plaintext_ocr2(false, peer_addr, peer_port, mtu, second, variant.caps)
        }
        BodyMode::PlainLegacy => {
            plaintext_ocr2(true, peer_addr, peer_port, mtu, second, variant.caps)
        }
        BodyMode::Garbage => garbage_datagram(second),
        BodyMode::Ocr1Again => ocr1.clone(),
        BodyMode::Ocr1BadVersion(version) => {
            let mut payload = ocr1.clone();
            payload[17] = version;
            payload
        }
    };
    let inner_target = match variant.pad {
        PadSource::Minus71 => usize::from(mtu).saturating_sub(71),
        PadSource::Minus40 => usize::from(mtu).saturating_sub(40),
        PadSource::None => 0,
    };
    if datagram.len() < inner_target {
        datagram.resize(inner_target, 0);
    }
    let wire = match variant.rupp {
        RuppMode::Full => rupp(&token, inner_ip, port, &datagram),
        RuppMode::Bare => datagram.clone(),
        RuppMode::Empty => {
            let mut wire = vec![0x01, 0x00, 0x00, 0x04];
            wire.extend_from_slice(&datagram);
            wire
        }
    };
    socket.send(&wire)?;

    let start = Instant::now();
    let mut replies = Vec::new();
    while start.elapsed() < Duration::from_millis(REPLY_WAIT_MS) {
        let Some(received) = receive(&socket)? else {
            continue;
        };
        replies.push(received);
    }
    let hash = Sha256::digest(&datagram);
    let mut row = format!(
        "{:<26} {:<16} {} {:>5} {:>6}",
        variant.name,
        format!("{reply1_framing}/{reply_mtu}"),
        replies.len(),
        mtu,
        inner_target,
    );
    if replies.is_empty() {
        row.push_str(" none");
    }
    for reply in &replies {
        let (framing, payload) = strip_rupp(reply);
        let id = payload.first().copied().unwrap_or(0);
        row.push_str(&format!(" {framing}/id={id:#04x}/len={}", payload.len()));
        if dump_hex {
            let prefix = &reply[..reply.len().min(48)];
            let _ = write!(row, " {}", hex(prefix));
        }
        if id == ID_REPLY2 {
            row.push_str(" <reply2>");
        }
    }
    let peer_hash = Sha256::digest(peer_key);
    row.push_str(&format!(
        " r1guid={reply1_guid:016x} peer={} ocr2={}",
        hex(&peer_hash[..4]),
        hex(&hash[..8])
    ));
    Ok(row)
}

/// The inputs of one sealed OCR2.
struct Ocr2Params<'a> {
    keypair: &'a KeyPair,
    peer_key: &'a [u8; 32],
    variant: &'a Variant,
    mtu: u16,
    addr: [u8; 4],
    port: u16,
    second: u64,
    record: Option<&'a MintedRecord>,
}

fn seal_ocr2(params: Ocr2Params<'_>) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let Ocr2Params {
        keypair,
        peer_key,
        variant,
        mtu,
        addr,
        port,
        second,
        record,
    } = params;
    let mut header = Vec::with_capacity(64);
    header.push(ID_OCR2);
    header.extend_from_slice(&MAGIC);
    header.push(variant.header_version);
    let aad_len_at = header.len();
    header.push(0);
    let box_len_at = header.len();
    header.extend_from_slice(&[0, 0]);
    header.extend_from_slice(&variant.kex.to_be_bytes());
    header.extend_from_slice(keypair.public());
    match record {
        Some(record) => {
            header.push(record.outer_tag);
            header.push(u8::try_from(record.string0.len())?);
            header.extend_from_slice(&record.string0);
        }
        None => header.extend_from_slice(&[0, 0]),
    }
    header[aad_len_at] = u8::try_from(header.len())?;

    let mut plaintext = Vec::with_capacity(27);
    plaintext.extend_from_slice(&variant.caps.to_be_bytes());
    plaintext.extend_from_slice(&second.to_be_bytes());
    plaintext.extend_from_slice(&mtu.to_be_bytes());
    plaintext.push(1); // ChaCha20-Poly1305 steady format
    plaintext.push(variant.box_version);
    let complement = !u32::from_le_bytes(addr);
    plaintext.extend_from_slice(&complement.to_be_bytes());
    plaintext.extend_from_slice(&port.swap_bytes().to_be_bytes());
    match (record, variant.echo) {
        (Some(record), EchoMode::Both) => {
            plaintext.push(u8::try_from(record.string0.len())?);
            plaintext.extend_from_slice(&record.string0);
            plaintext.push(u8::try_from(record.string1.len())?);
            plaintext.extend_from_slice(&record.string1);
        }
        (Some(record), _) => {
            plaintext.push(u8::try_from(record.string1.len())?);
            plaintext.extend_from_slice(&record.string1);
        }
        (None, EchoMode::None) => {}
        (None, _) => plaintext.push(0),
    }
    header[box_len_at..box_len_at + 2].copy_from_slice(&(plaintext.len() as u16).to_be_bytes());

    let (k_a, k_b) = keypair.derive(peer_key)?;
    let seal_key = match variant.half {
        SealHalf::ClientToServer => k_b,
        SealHalf::ServerToClient => k_a,
    };
    let mut nonce = [0u8; 12];
    nonce[..8].copy_from_slice(&NONCE_BASE.to_le_bytes());
    nonce[8..].copy_from_slice(b"mber");
    let (ciphertext, tag) = aead::seal(seal_key.expose(), &nonce, &header, &plaintext);
    let mut datagram = header;
    datagram.extend_from_slice(&ciphertext);
    datagram.extend_from_slice(&nonce);
    datagram.extend_from_slice(&tag);
    Ok(datagram)
}

/// A minted preauthentication record, from a caller-supplied `PreAuthKey`.
struct Preauth {
    /// KeyRing `PreAuthKey` version id used for the header record.
    tag: u8,
    /// That version's key value.
    key: [u8; 32],
    /// KeyRing `PreAuthKey` version 6, used for the paired value.
    paired_key: [u8; 32],
}

struct MintedRecord {
    outer_tag: u8,
    string0: Vec<u8>,
    string1: Vec<u8>,
}

thread_local! {
    /// Optional per-join pepper supplied on the command line.
    static PREAUTH_PEPPER: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Parses `--preauth-key <tag>=<64-hex>`; tag `06` sets the paired key and
/// the first tag seen sets the header record's key.
fn parse_preauth(
    text: &str,
    existing: Option<Preauth>,
) -> Result<Preauth, Box<dyn std::error::Error>> {
    let (tag, key) = text.split_once('=').ok_or("expected <tag>=<hex>")?;
    let tag = u8::from_str_radix(tag.trim_start_matches("0x"), 16)?;
    let key = parse_key(key)?;
    let mut preauth = existing.unwrap_or(Preauth {
        tag,
        key,
        paired_key: [0u8; 32],
    });
    if tag == 6 {
        preauth.paired_key = key;
    } else {
        preauth.tag = tag;
        preauth.key = key;
    }
    Ok(preauth)
}

/// Mints the 33/32 record form from the spec's inverse law, with the CLI
/// pepper (empty by default).
fn mint_record(preauth: &Preauth, variant: &Variant, _peer_key: [u8; 32]) -> MintedRecord {
    let pepper = PREAUTH_PEPPER.with(|cell| cell.borrow().clone());
    let mut prefix = [0u8; 16];
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(1);
    prefix[..8].copy_from_slice(&nanos.to_le_bytes());
    prefix[8..].copy_from_slice(&variant.caps.to_le_bytes()[..8]);
    mint_record_with_prefix(preauth, &prefix, &pepper)
}

/// Mints the 33/32 form for a fixed prefix and pepper (the spec's inverse
/// law, including the optional `HMAC(key, pepper)[:32]` key derivation).
fn mint_record_with_prefix(preauth: &Preauth, prefix: &[u8; 16], pepper: &[u8]) -> MintedRecord {
    let key0 = derived_key(&preauth.key, pepper);
    let key6 = derived_key(&preauth.paired_key, pepper);
    let mut message = prefix.to_vec();
    message.extend_from_slice(pepper);
    let token0 = hmac_sha512_truncated(&key0, &message);
    let token6 = hmac_sha512_truncated(&key6, &message);
    let mut string0 = prefix.to_vec();
    string0.push(preauth.tag);
    string0.extend_from_slice(&token0);
    let mut string1 = prefix.to_vec();
    string1.extend_from_slice(&token6);
    MintedRecord {
        outer_tag: preauth.tag,
        string0,
        string1,
    }
}

/// The KeyRing lookup's optional pepper derivation: `HMAC(key, pepper)[:32]`
/// when a pepper is present, otherwise the raw key.
fn derived_key(key: &[u8; 32], pepper: &[u8]) -> [u8; 32] {
    if pepper.is_empty() {
        return *key;
    }
    let digest = hmac_sha512(key, pepper);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest[..32]);
    out
}

/// `HMAC-SHA-512(key, message)[:16]` per the spec.
fn hmac_sha512_truncated(key: &[u8], message: &[u8]) -> [u8; 16] {
    let digest = hmac_sha512(key, message);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// Full HMAC-SHA-512.
fn hmac_sha512(key: &[u8], message: &[u8]) -> [u8; 64] {
    const BLOCK: usize = 128;
    let mut normalized = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha512::digest(key);
        normalized[..64].copy_from_slice(&digest);
    } else {
        normalized[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha512::new();
    let mut outer = Sha512::new();
    let mut pad = [0u8; BLOCK];
    for (slot, byte) in pad.iter_mut().zip(normalized.iter()) {
        *slot = byte ^ 0x36;
    }
    inner.update(pad);
    inner.update(message);
    let inner_digest = inner.finalize();
    for (slot, byte) in pad.iter_mut().zip(normalized.iter()) {
        *slot = byte ^ 0x5c;
    }
    outer.update(pad);
    outer.update(inner_digest);
    let digest = outer.finalize();
    let mut out = [0u8; 64];
    out.copy_from_slice(&digest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        text.as_bytes()
            .chunks(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16).expect("hex")
            })
            .collect()
    }

    fn array(text: &str) -> [u8; 32] {
        hex(text).try_into().expect("32 bytes")
    }

    /// `docs/spec/preauth-tokens.md` §3.1 worked vector V1 (recomputed: the
    /// first publication of this vector carried arithmetic errors).
    #[test]
    fn the_mint_reproduces_the_v1_vector() {
        let preauth = Preauth {
            tag: 0x12,
            key: array("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"),
            paired_key: array("101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f"),
        };
        let prefix: [u8; 16] = hex("8899aabbccddeeff0011223344556677")
            .try_into()
            .expect("prefix");
        let record = mint_record_with_prefix(&preauth, &prefix, b"rbx-preauth-vector-pepper");
        assert_eq!(
            record.string0,
            hex("8899aabbccddeeff0011223344556677 12 2c46f67ebabfbf8b57a305865724ac29")
        );
        assert_eq!(
            record.string1,
            hex("8899aabbccddeeff0011223344556677 998332a5383a3b150547a8e1dcece0c7")
        );
        assert_eq!(record.outer_tag, 0x12);
    }

    /// The falsification rows must stay well-formed: the OCR2 parser's verdict
    /// depends on the record *length* (`33`/`50`/`32`), and a row whose record
    /// silently shrank would test the `Fail` path instead of `Failover`
    /// (`docs/spec/preauth-tokens.md` §2.4).
    #[test]
    fn the_mismatch_records_keep_their_wire_shapes() {
        let one = mismatch_record(RecordMode::Mismatch { tag: 0x12 });
        assert_eq!(one.string0.len(), 33);
        assert_eq!(one.string1.len(), 32);
        assert_eq!(one.string0[16], 0x12);
        assert_eq!(one.string1[..16], one.string0[..16]);

        let two = mismatch_record(RecordMode::Mismatch50 {
            tag0: 0x12,
            tag1: 0x13,
        });
        assert_eq!(two.string0.len(), 50);
        assert_eq!(two.string0[16], 0x12);
        assert_eq!(two.string0[33], 0x13);
        assert_eq!(two.string1.len(), 32);

        let legacy = mismatch_record(RecordMode::Legacy32);
        assert_eq!(legacy.string0.len(), 32);
        assert_eq!(legacy.string1.len(), 32);
        assert_eq!(legacy.outer_tag, 0x12);

        // Two rows minted in the same process must not share a token: a
        // repeated digest is the parser's `Dupe` verdict, a different path.
        let again = mismatch_record(RecordMode::Mismatch { tag: 0x12 });
        assert_ne!(again.string0, one.string0);
    }
}

fn receive(socket: &UdpSocket) -> Result<Option<Vec<u8>>, Box<dyn std::error::Error>> {
    let mut buffer = vec![0u8; 65_535];
    match socket.recv(&mut buffer) {
        Ok(length) => {
            buffer.truncate(length);
            Ok(Some(buffer))
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn strip_rupp(datagram: &[u8]) -> (String, &[u8]) {
    if datagram.len() >= 4 && datagram[..2] == [0x01, 0x00] {
        let length = usize::from(u16::from_be_bytes([datagram[2], datagram[3]]));
        if (4..=datagram.len()).contains(&length) {
            return (format!("rupp{length}"), &datagram[length..]);
        }
    }
    ("bare".to_owned(), datagram)
}

fn rupp(token: &[u8; 16], ip: [u8; 4], port: u16, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(31);
    body.extend_from_slice(&[0x01, 0x11, 0x01]);
    body.extend_from_slice(token);
    body.extend_from_slice(&[0x02, 0x06]);
    body.extend_from_slice(&ip);
    body.extend_from_slice(&port.to_be_bytes());
    let mut wire = Vec::with_capacity(4 + body.len() + payload.len());
    wire.extend_from_slice(&[0x01, 0x00]);
    wire.extend_from_slice(&u16::try_from(body.len() + 4).unwrap_or(0).to_be_bytes());
    wire.extend_from_slice(&body);
    wire.extend_from_slice(payload);
    wire
}

fn document_value(
    join: &PlaceJoin,
    first: Option<()>,
) -> Result<[u8; 32], Box<dyn std::error::Error>> {
    let text = join
        .client_public_key_data()
        .ok_or("join has no ClientPublicKeyData")?;
    let value: serde_json::Value = serde_json::from_str(text)?;
    let application = value
        .get("applications")
        .and_then(|applications| applications.get("RakNetEarlyPublicKey"))
        .ok_or("document has no RakNetEarlyPublicKey")?;
    let versions = application
        .get("versions")
        .and_then(|versions| versions.as_array())
        .ok_or("document has no versions")?;
    let send = application.get("send").and_then(|send| send.as_i64());
    let entry = if first.is_some() || send.is_none() {
        versions.first()
    } else {
        versions
            .iter()
            .find(|entry| entry.get("id").and_then(|id| id.as_i64()) == send)
    }
    .ok_or("document has no matching version")?;
    let encoded = entry
        .get("value")
        .and_then(|value| value.as_str())
        .ok_or("no value")?;
    let bytes = decode_base64(encoded).ok_or("value is not base64")?;
    bytes.try_into().map_err(|_| "value is not 32 bytes".into())
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) || bytes.len() > 4096 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let mut buffer = [0u8; 4];
        let mut padding = 0;
        for (index, byte) in chunk.iter().enumerate() {
            if *byte == b'=' {
                padding += 1;
                buffer[index] = 0;
            } else {
                buffer[index] = value(*byte)?;
            }
        }
        let packed = (u32::from(buffer[0]) << 18)
            | (u32::from(buffer[1]) << 12)
            | (u32::from(buffer[2]) << 6)
            | u32::from(buffer[3]);
        out.push((packed >> 16) as u8);
        if padding < 2 {
            out.push((packed >> 8) as u8);
        }
        if padding == 0 {
            out.push(packed as u8);
        }
    }
    Some(out)
}

fn dot_quad(text: &str) -> Option<[u8; 4]> {
    let mut octets = [0u8; 4];
    let mut parts = text.split('.');
    for octet in &mut octets {
        *octet = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(octets)
}

fn parse_key(text: &str) -> Result<[u8; 32], Box<dyn std::error::Error>> {
    if text.len() != 64 {
        return Err("--key needs 64 hex characters".into());
    }
    let mut key = [0u8; 32];
    for (index, byte) in text.as_bytes().chunks(2).enumerate() {
        let pair = std::str::from_utf8(byte)?;
        key[index] = u8::from_str_radix(pair, 16)?;
    }
    Ok(key)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}
