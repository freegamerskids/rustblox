//! Throwaway probe: dumps the sealed OCR2 `rbx-net` builds, with and without
//! a preauthentication record, and the RUPP envelope around it.
//!
//! Deterministic: the session keypair comes from a fixed secret, the relay
//! endpoint is fixed, and the preauth records are fixed bytes. The output is
//! what a byte-exact comparison against `docs/spec/preauth-tokens.md` §8 uses.
//!
//! Run with `cargo run -p rbx-net --example ocr2_dump`.

use rbx_net::roblox::join_security::{LiveSessionCrypto, Ocr2Fields};
use rbx_net::roblox::rupp::RuppHeader;
use rbx_raknet::Address;
use sha2::{Digest, Sha256};

const CLIENT_SECRET: [u8; 32] = [0x20; 32];
const SERVER_PUBLIC: [u8; 32] = [
    0x49, 0x3e, 0x82, 0xfc, 0x74, 0x46, 0x4a, 0x59, 0x26, 0x88, 0x17, 0x62, 0x3d, 0x20, 0x53, 0xc5,
    0xeb, 0x8e, 0x2c, 0xc4, 0xa9, 0x88, 0xb4, 0xfe, 0xe1, 0x79, 0xec, 0x6b, 0x01, 0x0d, 0x53, 0x1d,
];
const RELAY: [u8; 4] = [192, 0, 2, 1];
const RELAY_PORT: u16 = 53640;
const MTU: u16 = 1200;
/// The live wiring reserves the native 40-byte budget plus the 31-byte RUPP
/// header, so the inner OCR2 pads to `mtu - 71`.
const OVERHEAD: u16 = 40 + 31;
const RUPP_TOKEN: [u8; 16] = [
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn fields() -> Ocr2Fields {
    Ocr2Fields::new(
        Address::V4 {
            address: RELAY,
            port: RELAY_PORT,
        },
        MTU,
        0x1122_3344_5566_7788,
        36,
        0x2CFE,
    )
}

fn session() -> LiveSessionCrypto {
    let mut crypto =
        LiveSessionCrypto::with_secret(CLIENT_SECRET, SERVER_PUBLIC, RELAY, RELAY_PORT)
            .expect("session");
    crypto.set_ocr2_overhead(OVERHEAD);
    crypto
}

/// A 0.745-shaped but invalid preauth pair: prefix, tag 0x12, digest-shaped
/// token; and the paired prefix + token. Synthetic bytes only.
fn invalid_pair() -> (u8, Vec<u8>, Vec<u8>) {
    let mut prefix = [0u8; 16];
    for (index, byte) in prefix.iter_mut().enumerate() {
        *byte = 0xa0 + index as u8;
    }
    let mut token0 = [0u8; 16];
    for (index, byte) in token0.iter_mut().enumerate() {
        *byte = 0xb0 + index as u8;
    }
    let mut token1 = [0u8; 16];
    for (index, byte) in token1.iter_mut().enumerate() {
        *byte = 0xc0 + index as u8;
    }
    let mut header = Vec::with_capacity(33);
    header.extend_from_slice(&prefix);
    header.push(0x12);
    header.extend_from_slice(&token0);
    let mut paired = Vec::with_capacity(32);
    paired.extend_from_slice(&prefix);
    paired.extend_from_slice(&token1);
    (0x12, header, paired)
}

fn dump(label: &str, kex: u16, preauth: Option<(u8, Vec<u8>, Vec<u8>)>) {
    let mut crypto = session();
    crypto.set_kex_version(kex);
    let mut record_hex = String::new();
    if let Some((tag, header, paired)) = &preauth {
        crypto.set_preauthentication(*tag, header.clone(), paired.clone());
        record_hex = format!(" header_chain={} paired={}", hex(header), hex(paired));
    }
    let inner = crypto.seal_ocr2(&fields()).expect("seal");
    let rupp = RuppHeader::phase1(
        &RUPP_TOKEN,
        RuppHeader::endpoint_value([198, 51, 100, 7], 64989),
    )
    .encode();
    let mut wire = rupp.clone();
    wire.extend_from_slice(&inner);

    let aad_len = inner[18] as usize;
    let box_len = usize::from(u16::from_be_bytes([inner[19], inner[20]]));
    let kex_wire = u16::from_be_bytes([inner[21], inner[22]]);
    let true_len = aad_len + box_len + 28;
    let digest = Sha256::digest(&inner);
    println!("== {label} ==");
    println!(
        "kex_wire={kex_wire} aad_len={aad_len} box_len={box_len} true_len={true_len} inner_len={} rupp_len={} wire_len={} sha256(inner)={}",
        inner.len(),
        rupp.len(),
        wire.len(),
        hex(&digest)
    );
    println!("client_pub={}", hex(&inner[23..55]));
    println!("header_hex={}", hex(&inner[..aad_len]));
    if !record_hex.is_empty() {
        println!("record:{record_hex}");
    }
    println!("rupp_hex={}", hex(&rupp));
    println!("inner_prefix={}", hex(&inner[..aad_len.min(120)]));
    println!(
        "padding_zero={}",
        inner[true_len..].iter().all(|byte| *byte == 0)
    );
}

fn main() {
    dump("absent-kex5", 5, None);
    dump("absent-kex0", 0, None);
    dump("invalid33-kex5", 5, Some(invalid_pair()));
}
