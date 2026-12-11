//! Deterministic malformed-input sweep: no decoder may panic, and every
//! truncation or bad length must produce a typed error.

use rbx_raknet::Limits;
use rbx_raknet::datagram::decode_datagram;
use rbx_raknet::offline::decode_offline;
use rbx_raknet::roblox::{
    CompressedBatch, CompressedRegion, decode_compressed_packet, decode_data_message,
    decode_schema_frame,
};
use rbx_raknet::wire::Reader;

const LIMITS: Limits = Limits::DEFAULT;

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn ping() -> Vec<u8> {
    hex("01 00 00 00 00 00 00 04 D2 \
         00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
         01 23 45 67 89 AB CD EF")
}

fn reply1() -> Vec<u8> {
    hex("7E 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 \
         0F ED CB A9 87 65 43 21 00 04 B0")
}

fn ack() -> Vec<u8> {
    hex("C0 00 01 01 0A 00 00")
}

fn frame_set() -> Vec<u8> {
    hex("80 0A 00 00 60 00 10 07 00 00 07 00 00 00 83 00")
}

fn split_frame_set() -> Vec<u8> {
    hex("80 02 00 00 70 00 08 00 00 00 00 00 00 00 00 00 00 02 00 01 00 00 00 00 83")
}

fn batch_zstd() -> Vec<u8> {
    hex("83 16 00 0E 00 00 00 05 00 00 00 \
         28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F 00 00")
}

fn compressed_packet() -> Vec<u8> {
    hex("A9 05 50 68 65 6C 6C 6F")
}

fn schema_current() -> Vec<u8> {
    hex("97 A3 CF 00 00 05 00 00 00 \
         28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F")
}

fn schema_legacy() -> Vec<u8> {
    hex("97 00 00 00 0E 00 00 00 05 \
         28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F")
}

fn join_data() -> Vec<u8> {
    hex("83 0B 00 00 00 01 00 00 00 0E 00 00 00 05 \
         28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F 00")
}

#[test]
fn every_truncation_is_an_error() {
    type Decoder = fn(&[u8]) -> bool;
    let strict: &[(Vec<u8>, Decoder)] = &[
        (ping(), |b| decode_offline(b, &LIMITS).is_err()),
        (reply1(), |b| decode_offline(b, &LIMITS).is_err()),
        (ack(), |b| decode_datagram(b, &LIMITS).is_err()),
        (batch_zstd(), |b| decode_data_message(b, &LIMITS).is_err()),
        (compressed_packet(), |b| {
            decode_compressed_packet(b, &LIMITS).is_err()
        }),
        (schema_current(), |b| {
            decode_schema_frame(b, &LIMITS).is_err()
        }),
        (schema_legacy(), |b| {
            decode_schema_frame(b, &LIMITS).is_err()
        }),
        (join_data(), |b| decode_data_message(b, &LIMITS).is_err()),
    ];
    for (bytes, is_error) in strict {
        for cut in 0..bytes.len() {
            assert!(
                is_error(&bytes[..cut]),
                "a {cut}-byte prefix unexpectedly decoded"
            );
        }
    }

    // Frame-set datagrams have a legal empty form after the four-byte header.
    for bytes in [frame_set(), split_frame_set()] {
        for cut in 0..bytes.len() {
            let result = decode_datagram(&bytes[..cut], &LIMITS);
            if cut <= 4 {
                continue;
            }
            assert!(result.is_err(), "a {cut}-byte datagram prefix decoded");
        }
    }
}

#[test]
fn every_single_byte_mutation_is_safe() {
    let messages = [
        ping(),
        reply1(),
        ack(),
        frame_set(),
        split_frame_set(),
        batch_zstd(),
        compressed_packet(),
        schema_current(),
        schema_legacy(),
        join_data(),
    ];
    let replacements = [0x00u8, 0xFF, 0x80];
    for message in &messages {
        for index in 0..message.len() {
            for replacement in replacements {
                let mut mutated = message.clone();
                mutated[index] = replacement;
                // The decoders may accept or reject, but must never panic.
                let _ = decode_offline(&mutated, &LIMITS);
                let _ = decode_datagram(&mutated, &LIMITS);
                let _ = decode_data_message(&mutated, &LIMITS);
                let _ = decode_compressed_packet(&mutated, &LIMITS);
                let _ = decode_schema_frame(&mutated, &LIMITS);
                let _ = CompressedBatch::decode(&mutated, &LIMITS);
                let mut reader = Reader::new(&mutated);
                let _ = CompressedRegion::decode(&mut reader, &LIMITS);
            }
        }
    }
}

#[test]
fn declared_lengths_are_rejected_before_they_can_allocate() {
    // Frame payload length claims 8192 bytes while one byte follows.
    let oversized_frame = hex("80 00 00 00 60 FF FF 00 00 00 00 00 00 00 83");
    assert!(decode_datagram(&oversized_frame, &LIMITS).is_err());

    // Split count larger than the fragment cap.
    let oversized_split =
        hex("80 00 00 00 70 00 08 00 00 00 00 00 00 00 00 10 20 00 00 01 00 00 00 00 83");
    assert!(decode_datagram(&oversized_split, &LIMITS).is_err());

    // ACK record count far beyond the bytes present.
    assert!(decode_datagram(&hex("C0 FF FF 01 00 00 00"), &LIMITS).is_err());

    // Compressed batch lengths far beyond the cap.
    let body = hex("00 FF FF FF FF 00 00 00 00 00");
    assert!(CompressedBatch::decode(&body, &LIMITS).is_err());

    // Region lengths far beyond the cap.
    let region_bytes = hex("FF FF FF FF FF FF FF FF");
    let mut reader = Reader::new(&region_bytes);
    assert!(CompressedRegion::decode(&mut reader, &LIMITS).is_err());

    // Current schema form declares a 4 GiB decompressed size.
    let schema = hex("97 A3 CF 00 00 FF FF FF FF 28 B5 2F FD 00");
    assert!(decode_schema_frame(&schema, &LIMITS).is_err());

    // Compressed packet declares more than the 8 MiB output cap.
    let packet = hex("A9 FF FF FF 04 50 68 65 6C 6C 6F");
    assert!(decode_compressed_packet(&packet, &LIMITS).is_err());

    // A chain item claiming a 4 GiB compressed region.
    let chain = hex("83 0B 00 00 00 01 FF FF FF FF 00 00 00 05 00");
    assert!(decode_data_message(&chain, &LIMITS).is_err());

    // A varstring length beyond the configured and remaining bounds.
    let varstring_bytes = hex("FF FF FF FF 0F 01");
    let mut reader = Reader::new(&varstring_bytes);
    assert!(reader.var_string(16).is_err());
}
