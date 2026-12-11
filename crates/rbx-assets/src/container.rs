//! Validation and pass-through of `.rbxm` and `.rbxmx` containers.
//!
//! rbx-assets does not parse the instance tree. It checks that the bytes are a
//! binary `<roblox!` container or an XML document whose root is
//! `<roblox version="4">`, then hands the exact bytes to the caller, which
//! parses them with rbx-formats.

use crate::error::{LoadError, decode, unsupported};

/// The container encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerFormat {
    /// The binary `.rbxm` format.
    Binary,
    /// The XML `.rbxmx` format.
    Xml,
}

/// A validated container passed through unmodified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetContainer {
    /// The container encoding.
    pub format: ContainerFormat,
    /// The exact file bytes.
    pub bytes: Vec<u8>,
}

impl AssetContainer {
    /// The container encoding.
    pub fn format(&self) -> ContainerFormat {
        self.format
    }

    /// The exact file bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Recognises a binary or XML Roblox container without copying it.
pub(crate) fn sniff(bytes: &[u8]) -> Option<ContainerFormat> {
    if bytes.starts_with(b"<roblox!") {
        return Some(ContainerFormat::Binary);
    }
    if is_roblox_xml(bytes) {
        return Some(ContainerFormat::Xml);
    }
    None
}

/// Validates a container without interpreting its instance tree.
pub(crate) fn parse(bytes: &[u8]) -> Result<AssetContainer, LoadError> {
    if bytes.is_empty() {
        return Err(decode("empty container"));
    }
    if let Some(format) = sniff(bytes) {
        return Ok(AssetContainer {
            format,
            bytes: bytes.to_vec(),
        });
    }
    if bytes.starts_with(b"<roblox") {
        return Err(decode("XML container is not version 4"));
    }
    Err(unsupported("not a binary or XML Roblox container"))
}

fn is_roblox_xml(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut rest = text.trim_start_matches(|character: char| character.is_ascii_whitespace());
    loop {
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return false;
            };
            rest = &after[end + 2..];
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return false;
            };
            rest = &after[end + 3..];
        } else if rest.starts_with("<!") {
            let Some(end) = rest.find('>') else {
                return false;
            };
            rest = &rest[end + 1..];
        } else {
            break;
        }
        rest = rest.trim_start_matches(|character: char| character.is_ascii_whitespace());
    }
    let Some(after) = rest.strip_prefix("<roblox") else {
        return false;
    };
    let Some(first) = after.chars().next() else {
        return false;
    };
    if !(first.is_ascii_whitespace() || first == '>' || first == '/') {
        return false;
    }
    let Some(end) = after.find('>') else {
        return false;
    };
    attribute_value(&after[..end], "version").as_deref() == Some("4")
}

fn attribute_value(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let name_start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'=' {
            index += 1;
        }
        let attribute_name = &tag[name_start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            if index >= bytes.len() {
                break;
            }
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let quote = bytes[index];
        if quote != b'"' && quote != b'\'' {
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            continue;
        }
        index += 1;
        let value_start = index;
        while index < bytes.len() && bytes[index] != quote {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let value = &tag[value_start..index];
        index += 1;
        if attribute_name == name {
            return Some(value.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_binary_and_version_4_xml() {
        assert_eq!(
            parse(b"<roblox!\x89\xff\r\n\x1a\n").unwrap().format,
            ContainerFormat::Binary
        );
        assert_eq!(
            parse(b"<?xml version=\"1.0\"?>\n<roblox version=\"4\"></roblox>")
                .unwrap()
                .format,
            ContainerFormat::Xml
        );
        assert_eq!(
            parse(b"<roblox  version = '4' ><Workspace/></roblox>")
                .unwrap()
                .format,
            ContainerFormat::Xml
        );
    }

    #[test]
    fn rejects_other_documents() {
        assert_eq!(parse(b"").unwrap_err().kind(), crate::LoadErrorKind::Decode);
        assert_eq!(
            parse(b"<roblox version=\"3\"></roblox>")
                .unwrap_err()
                .kind(),
            crate::LoadErrorKind::Decode
        );
        assert_eq!(
            parse(b"PNG\x89PNG").unwrap_err().kind(),
            crate::LoadErrorKind::UnsupportedFormat
        );
    }
}
