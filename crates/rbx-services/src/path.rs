//! Percent-encoded local-backend path components.
//!
//! `enc(s)` percent-encodes every UTF-8 byte outside `[A-Za-z0-9._-]` with
//! uppercase hexadecimal. The empty string uses the spec's `%00` convention so
//! a scope or key can never fall back to a missing file name.

/// Encodes one path component using the local backend's rules.
pub fn percent_encode(input: &str) -> String {
    if input.is_empty() {
        return "%00".to_owned();
    }
    let mut output = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-') {
            output.push(char::from(*byte));
        } else {
            output.push('%');
            output.push(hex_digit(byte >> 4));
            output.push(hex_digit(byte & 0x0f));
        }
    }
    output
}

fn hex_digit(value: u8) -> char {
    char::from_digit(u32::from(value), 16)
        .expect("nibble")
        .to_ascii_uppercase()
}

/// Splits an `AllScopes` key argument into its scope and key parts.
///
/// The scope is everything before the first `/`; both parts must be non-empty.
pub fn split_all_scopes_key(key: &str) -> Option<(&str, &str)> {
    let (scope, key) = key.split_once('/')?;
    if scope.is_empty() || key.is_empty() {
        None
    } else {
        Some((scope, key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreserved_characters_stay_plain() {
        assert_eq!(percent_encode("AZaz09._-"), "AZaz09._-");
    }

    #[test]
    fn reserved_and_non_ascii_bytes_are_uppercase_hex() {
        assert_eq!(percent_encode("a b"), "a%20b");
        assert_eq!(percent_encode("é"), "%C3%A9");
        assert_eq!(percent_encode("*"), "%2A");
        assert_eq!(percent_encode("%"), "%25");
        assert_eq!(percent_encode("/"), "%2F");
    }

    #[test]
    fn empty_uses_the_documented_placeholder() {
        assert_eq!(percent_encode(""), "%00");
    }

    #[test]
    fn all_scopes_keys_split_at_the_first_slash() {
        assert_eq!(split_all_scopes_key("x/k"), Some(("x", "k")));
        assert_eq!(split_all_scopes_key("x/a/b"), Some(("x", "a/b")));
        assert_eq!(split_all_scopes_key("k"), None);
        assert_eq!(split_all_scopes_key("/k"), None);
        assert_eq!(split_all_scopes_key("x/"), None);
    }
}
