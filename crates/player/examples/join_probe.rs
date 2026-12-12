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
            "--hex" => dump_hex = true,
            "--help" | "-h" => {
                println!(
                    "usage: join_probe --place <ID> --credential-file <FILE> \
                     [--variant <NAME>] [--key <64-hex>] \
                     [--preauth-key <tag>=<64-hex>] [--pepper <hex>] [--hex]"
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

    println!(
        "{:<26} {:<16} {:<9} {:>5} {:>6} replies",
        "variant", "reply1", "rx#", "mtu", "pad"
    );
    for variant in VARIANTS {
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
        }
    }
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
    let payload_len = usize::from(CLIENT_MTU) - 28;
    let mut ocr1 = Vec::with_capacity(payload_len);
    ocr1.push(ID_OCR1);
    ocr1.extend_from_slice(&MAGIC);
    ocr1.push(5);
    ocr1.push(1);
    ocr1.resize(payload_len, 0);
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
            reply1 = Some((framing, mtu));
            break;
        }
    }
    let Some((reply1_framing, reply_mtu)) = reply1 else {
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
    let record = preauth.map(|preauth| mint_record(preauth, variant, peer_key));
    let datagram = seal_ocr2(Ocr2Params {
        keypair: &keypair,
        peer_key: &peer_key,
        variant,
        mtu,
        addr: peer_addr,
        port: peer_port,
        second,
        record: record.as_ref(),
    })?;
    let inner_target = match variant.pad {
        PadSource::Minus71 => usize::from(mtu).saturating_sub(71),
        PadSource::Minus40 => usize::from(mtu).saturating_sub(40),
    };
    let mut datagram = datagram;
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
    row.push_str(&format!(" ocr2={}", hex(&hash[..8])));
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
    match record {
        Some(record) => {
            plaintext.push(u8::try_from(record.string1.len())?);
            plaintext.extend_from_slice(&record.string1);
        }
        None => plaintext.push(0),
    }
    header[box_len_at..box_len_at + 2].copy_from_slice(&(plaintext.len() as u16).to_be_bytes());

    let (_, seal_key) = keypair.derive(peer_key)?;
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
