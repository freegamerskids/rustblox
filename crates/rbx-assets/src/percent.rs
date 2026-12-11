//! Minimal percent-encoding helpers shared by URI and glTF buffer handling.

/// Why a percent-encoded string could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PercentError {
    /// A `%` was not followed by exactly two hexadecimal digits.
    MalformedEscape,
    /// The decoded bytes were not valid UTF-8.
    InvalidUtf8,
    /// The decoded bytes contained a NUL byte.
    Nul,
}

/// Checks that every `%` in `input` starts a valid escape.
pub(crate) fn validate(input: &str) -> Result<(), PercentError> {
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let first = bytes.get(index + 1).and_then(|byte| hex_value(*byte));
                let second = bytes.get(index + 2).and_then(|byte| hex_value(*byte));
                if first.is_none() || second.is_none() {
                    return Err(PercentError::MalformedEscape);
                }
                index += 3;
            }
            b'\0' => return Err(PercentError::Nul),
            _ => index += 1,
        }
    }
    Ok(())
}

/// Decodes every `%HH` escape in `input` as UTF-8.
pub(crate) fn decode(input: &str) -> Result<String, PercentError> {
    validate(input)?;
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_value(bytes[index + 1]).ok_or(PercentError::MalformedEscape)?;
            let low = hex_value(bytes[index + 2]).ok_or(PercentError::MalformedEscape)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    if decoded.contains(&0) {
        return Err(PercentError::Nul);
    }
    String::from_utf8(decoded).map_err(|_| PercentError::InvalidUtf8)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decodes every `%HH` escape to raw bytes without UTF-8 or NUL checks.
pub(crate) fn decode_bytes(input: &str) -> Result<Vec<u8>, PercentError> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes
                .get(index + 1)
                .and_then(|byte| hex_value(*byte))
                .ok_or(PercentError::MalformedEscape)?;
            let low = bytes
                .get(index + 2)
                .and_then(|byte| hex_value(*byte))
                .ok_or(PercentError::MalformedEscape)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_escapes_and_utf8() {
        assert_eq!(decode("a%20b%2Fc").unwrap(), "a b/c");
        assert_eq!(decode("caf%C3%A9").unwrap(), "café");
    }

    #[test]
    fn rejects_malformed_escapes() {
        assert_eq!(decode("%2").unwrap_err(), PercentError::MalformedEscape);
        assert_eq!(decode("%zz").unwrap_err(), PercentError::MalformedEscape);
        assert_eq!(decode("%00").unwrap_err(), PercentError::Nul);
        assert_eq!(decode("%FF").unwrap_err(), PercentError::InvalidUtf8);
    }
}
