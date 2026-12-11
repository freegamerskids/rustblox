//! Strict standard padded base64 for buffer markers.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes bytes with the standard alphabet and mandatory padding.
pub fn encode(input: &[u8]) -> String {
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        output.push(ALPHABET[(first >> 2) as usize] as char);
        output.push(ALPHABET[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() > 1 {
            output.push(ALPHABET[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(ALPHABET[(third & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

/// Decodes standard padded base64. Any other alphabet, bad length or
/// non-zero trailing bits is an error.
pub fn decode(input: &[u8]) -> Option<Vec<u8>> {
    if !input.len().is_multiple_of(4) {
        return None;
    }
    let mut output = Vec::with_capacity(input.len() / 4 * 3);
    let mut padding = 0usize;
    for (index, chunk) in input.chunks(4).enumerate() {
        let mut values = [0u8; 4];
        for (slot, byte) in chunk.iter().copied().enumerate() {
            if byte == b'=' {
                let must_be_last = index + 1 == input.len() / 4;
                if !must_be_last || slot < 2 {
                    return None;
                }
                padding += 1;
                values[slot] = 0;
            } else {
                if padding != 0 {
                    return None;
                }
                values[slot] = decode_byte(byte)?;
            }
        }
        if padding > 2 {
            return None;
        }
        output.push((values[0] << 2) | (values[1] >> 4));
        if padding < 2 {
            let second = (values[1] << 4) | (values[2] >> 2);
            output.push(second);
        }
        if padding < 1 {
            let third = (values[2] << 6) | values[3];
            output.push(third);
        }
    }
    // Non-zero unused bits are not canonical base64.
    let data_len = input.len();
    if padding == 1 {
        let last = decode_byte(input[data_len - 2])?;
        if last & 0x03 != 0 {
            return None;
        }
    } else if padding == 2 {
        let last = decode_byte(input[data_len - 3])?;
        if last & 0x0f != 0 {
            return None;
        }
    }
    Some(output)
}

fn decode_byte(byte: u8) -> Option<u8> {
    Some(match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_length_class() {
        for input in [&b""[..], b"a", b"ab", b"abc", b"rustblox"] {
            let encoded = encode(input);
            assert_eq!(encoded.len() % 4, 0);
            assert_eq!(decode(encoded.as_bytes()).as_deref(), Some(input));
        }
    }

    #[test]
    fn known_vectors() {
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"f"), "Zg==");
        assert_eq!(encode(b"fo"), "Zm8=");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn rejects_malformed_input() {
        assert!(decode(b"not-base64!").is_none());
        assert!(decode(b"Zg=").is_none());
        assert!(decode(b"Z===").is_none());
        assert!(decode(b"=AAA").is_none());
        assert!(decode(b"Zh==").is_none());
        assert!(decode(b"Zm9v\n").is_none());
    }
}
