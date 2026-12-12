//! The plaintext Open Connection Request 2 fields the sealed transport reads.
//!
//! `rbx-raknet` emits a plaintext OCR2 with the server address, the negotiated
//! MTU, the client GUID and the version words. The live profile replaces that
//! whole message with a sealed box, but the MTU and the destination still come
//! from the datagram `rbx-raknet` produced. This module is the parser for that
//! one input.
//!
//! The sealed message's own layout lives in
//! [`crate::roblox::join_security::session_crypto`]; nothing here writes a
//! handshake box.

use rbx_raknet::Address;
use rbx_raknet::MAGIC;
use rbx_raknet::offline::{ID_OCR2, ID_OCR2_LEGACY};
use rbx_raknet::wire::Reader;

use crate::roblox::join_security::SecurityError;

/// The OCR2 plaintext fields, after the id and magic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ocr2Fields {
    /// The server address the client is dialling.
    pub server: Address,
    /// The MTU negotiated in Reply 1.
    pub mtu: u16,
    /// The client GUID.
    pub client_guid: u64,
    /// Roblox's supported-version word.
    pub supported_version: u32,
    /// Roblox's capability bitmap.
    pub capabilities: u64,
}

impl Ocr2Fields {
    /// Builds the fields of one request.
    pub const fn new(
        server: Address,
        mtu: u16,
        client_guid: u64,
        supported_version: u32,
        capabilities: u64,
    ) -> Self {
        Self {
            server,
            mtu,
            client_guid,
            supported_version,
            capabilities,
        }
    }

    /// Returns the OCR2 message id of `datagram`, if it is an OCR2 at all.
    ///
    /// Both ID generations are recognized. Connected datagrams cannot be
    /// mistaken for one: their first byte is a datagram flag bitmap with bit 7
    /// set.
    pub fn message_id(datagram: &[u8]) -> Option<u8> {
        match datagram.first() {
            Some(&id) if id == ID_OCR2 || id == ID_OCR2_LEGACY => Some(id),
            _ => None,
        }
    }

    /// Parses a complete plaintext OCR2 datagram.
    pub fn parse(datagram: &[u8]) -> Result<Self, SecurityError> {
        let mut reader = Reader::new(datagram);
        let id = reader.u8().map_err(|_| SecurityError::Truncated {
            what: "OCR2 id",
            needed: 1,
            available: datagram.len(),
        })?;
        if id != ID_OCR2 && id != ID_OCR2_LEGACY {
            return Err(SecurityError::MalformedField {
                field: "OCR2",
                rule: "not an Open Connection Request 2",
            });
        }
        let magic = reader.bytes(16).map_err(|_| SecurityError::Truncated {
            what: "OCR2 magic",
            needed: 16,
            available: datagram.len().saturating_sub(1),
        })?;
        if magic != MAGIC {
            return Err(SecurityError::MalformedField {
                field: "OCR2",
                rule: "wrong offline magic",
            });
        }
        let server = Address::decode(&mut reader).map_err(|_| SecurityError::MalformedField {
            field: "OCR2",
            rule: "server address",
        })?;
        let mtu = reader.u16_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 MTU",
            needed: 2,
            available: reader.remaining(),
        })?;
        let client_guid = reader.u64_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 client GUID",
            needed: 8,
            available: reader.remaining(),
        })?;
        let supported_version = reader.u32_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 supported version",
            needed: 4,
            available: reader.remaining(),
        })?;
        let capabilities = reader.u64_be().map_err(|_| SecurityError::Truncated {
            what: "OCR2 capabilities",
            needed: 8,
            available: reader.remaining(),
        })?;
        if !reader.is_empty() {
            return Err(SecurityError::MalformedField {
                field: "OCR2",
                rule: "trailing bytes after the plaintext fields",
            });
        }
        Ok(Self {
            server,
            mtu,
            client_guid,
            supported_version,
            capabilities,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_raknet::offline::OpenConnectionRequest2;

    fn server_address() -> Address {
        Address::V4 {
            address: [192, 0, 2, 10],
            port: 53640,
        }
    }

    fn fields() -> Ocr2Fields {
        Ocr2Fields::new(server_address(), 1200, 0x0123_4567_89AB_CDEF, 36, 0x2CFE)
    }

    fn plaintext() -> Vec<u8> {
        OpenConnectionRequest2 {
            server: server_address(),
            mtu: 1200,
            client_guid: 0x0123_4567_89AB_CDEF,
            supported_version: 36,
            capabilities: 0x2CFE,
        }
        .encode(rbx_raknet::OfflineProfile::Current)
    }

    #[test]
    fn plaintext_ocr2_round_trips() {
        let datagram = plaintext();
        assert_eq!(datagram.len(), 46);
        assert_eq!(Ocr2Fields::message_id(&datagram), Some(ID_OCR2));
        assert_eq!(Ocr2Fields::parse(&datagram).expect("parse"), fields());
    }

    #[test]
    fn legacy_id_is_recognized() {
        let mut datagram = plaintext();
        datagram[0] = ID_OCR2_LEGACY;
        assert_eq!(Ocr2Fields::message_id(&datagram), Some(ID_OCR2_LEGACY));
        assert_eq!(Ocr2Fields::parse(&datagram).expect("parse"), fields());
    }

    #[test]
    fn truncation_and_trailing_bytes_are_typed() {
        let datagram = plaintext();
        for length in 0..datagram.len() {
            assert!(
                Ocr2Fields::parse(&datagram[..length]).is_err(),
                "prefix of {length} bytes parsed"
            );
        }
        let mut long = datagram;
        long.push(0);
        assert!(Ocr2Fields::parse(&long).is_err());
    }

    #[test]
    fn wrong_magic_and_id_are_rejected() {
        let mut datagram = plaintext();
        datagram[1] ^= 0xFF;
        assert!(matches!(
            Ocr2Fields::parse(&datagram),
            Err(SecurityError::MalformedField { field: "OCR2", .. })
        ));
        let mut datagram = plaintext();
        datagram[0] = 0x7B;
        assert!(Ocr2Fields::parse(&datagram).is_err());
        assert_eq!(Ocr2Fields::message_id(&[0x80]), None);
    }
}
