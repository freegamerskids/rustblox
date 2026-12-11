//! RakNet addresses and the offline magic constant.
//!
//! IPv4 addresses are transmitted bitwise-inverted relative to network order;
//! a decoder that reads them as ordinary octets produces the wrong address.

use crate::error::{Error, Result};
use crate::wire::{Reader, Writer};

/// The 16-byte RakNet offline magic.
pub const MAGIC: [u8; 16] = [
    0x00, 0xFF, 0xFF, 0x00, 0xFE, 0xFE, 0xFE, 0xFE, 0xFD, 0xFD, 0xFD, 0xFD, 0x12, 0x34, 0x56, 0x78,
];

/// The IPv4 address `0.0.0.0:0` as it appears in unused internal-address slots.
pub const NULL_ADDRESS: Address = Address::V4 {
    address: [0, 0, 0, 0],
    port: 0,
};

/// A RakNet endpoint address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Address {
    /// An IPv4 address and port.
    V4 {
        /// Network-order address octets.
        address: [u8; 4],
        /// UDP port.
        port: u16,
    },
    /// An IPv6 address, family word, port, flow info and scope id.
    V6 {
        /// Address family word as carried on the wire (little-endian).
        family: u16,
        /// UDP port.
        port: u16,
        /// IPv6 flow information.
        flow_info: u32,
        /// Network-order address bytes.
        address: [u8; 16],
        /// IPv6 scope id.
        scope_id: u32,
    },
}

impl Address {
    /// Builds an IPv4 address from three octets and a port.
    pub const fn ipv4(octets: [u8; 4], port: u16) -> Self {
        Self::V4 {
            address: octets,
            port,
        }
    }

    /// Returns the port regardless of address family.
    pub const fn port(self) -> u16 {
        match self {
            Self::V4 { port, .. } | Self::V6 { port, .. } => port,
        }
    }

    /// Encoded length in bytes: 7 for IPv4, 29 for IPv6.
    pub const fn encoded_len(self) -> usize {
        match self {
            Self::V4 { .. } => 7,
            Self::V6 { .. } => 29,
        }
    }

    /// Writes the address to `writer`.
    pub fn encode(self, writer: &mut Writer) {
        match self {
            Self::V4 { address, port } => {
                writer.u8(4);
                for octet in address {
                    writer.u8(!octet);
                }
                writer.u16_be(port);
            }
            Self::V6 {
                family,
                port,
                flow_info,
                address,
                scope_id,
            } => {
                writer.u8(6);
                writer.u16_le(family);
                writer.u16_be(port);
                writer.u32_be(flow_info);
                writer.bytes(&address);
                writer.u32_be(scope_id);
            }
        }
    }

    /// Reads an address from `reader`.
    pub fn decode(reader: &mut Reader<'_>) -> Result<Self> {
        match reader.u8()? {
            4 => {
                let bytes = reader.bytes(4)?;
                let mut address = [0u8; 4];
                for (target, wire) in address.iter_mut().zip(bytes) {
                    *target = !wire;
                }
                let port = reader.u16_be()?;
                Ok(Self::V4 { address, port })
            }
            6 => {
                let family = reader.u16_le()?;
                let port = reader.u16_be()?;
                let flow_info = reader.u32_be()?;
                let mut address = [0u8; 16];
                address.copy_from_slice(reader.bytes(16)?);
                let scope_id = reader.u32_be()?;
                Ok(Self::V6 {
                    family,
                    port,
                    flow_info,
                    address,
                    scope_id,
                })
            }
            version => Err(Error::InvalidAddressVersion(version)),
        }
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::V4 { address, port } => write!(
                f,
                "{}.{}.{}.{}:{port}",
                address[0], address[1], address[2], address[3]
            ),
            Self::V6 { address, port, .. } => {
                write!(
                    f,
                    "[{:02x}{:02x}:{:02x}{:02x}:{:02x}{:02x}:{:02x}{:02x}::{:02x}{:02x}]:{port}",
                    address[0],
                    address[1],
                    address[2],
                    address[3],
                    address[4],
                    address[5],
                    address[6],
                    address[7],
                    address[14],
                    address[15]
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_round_trip_and_inversion() {
        let address = Address::ipv4([192, 0, 2, 1], 53640);
        let mut writer = Writer::new();
        address.encode(&mut writer);
        assert_eq!(
            writer.as_slice(),
            &[0x04, 0x3F, 0xFF, 0xFD, 0xFE, 0xD1, 0x88]
        );
        let mut reader = Reader::new(writer.as_slice());
        assert_eq!(Address::decode(&mut reader).unwrap(), address);
        assert!(reader.is_empty());
    }

    #[test]
    fn ipv6_round_trip() {
        let address = Address::V6 {
            family: 23,
            port: 1234,
            flow_info: 7,
            address: [0xAB; 16],
            scope_id: 9,
        };
        let mut writer = Writer::new();
        address.encode(&mut writer);
        assert_eq!(writer.len(), 29);
        let mut reader = Reader::new(writer.as_slice());
        assert_eq!(Address::decode(&mut reader).unwrap(), address);
    }

    #[test]
    fn bad_version_and_truncation() {
        let mut reader = Reader::new(&[7, 0, 0]);
        assert_eq!(
            Address::decode(&mut reader).unwrap_err(),
            Error::InvalidAddressVersion(7)
        );
        let mut reader = Reader::new(&[4, 0, 0]);
        assert!(Address::decode(&mut reader).is_err());
    }
}
