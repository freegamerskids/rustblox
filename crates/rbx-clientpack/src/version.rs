//! Client version detection from binary bytes.

/// Returns the most plausible dotted-quad client version in `bytes`.
///
/// A client version has four numeric components and a non-zero last
/// component. The 0.750 desktop clients use `0.750.0.7502041`; the Android
/// client uses `2.748.0.1527`. Build-tool and OS versions are rejected by a
/// shape rule: either the minor component is three digits (`750`, `748`) or
/// the last component is large (`7502041`). When several candidates match,
/// the one with the largest last component wins.
pub fn detect_version(bytes: &[u8]) -> Option<String> {
    let mut best: Option<(String, u64)> = None;
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        if index - start > 32 {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes[start..index]) else {
            continue;
        };
        let Some((version, score)) = parse_client_version(text) else {
            continue;
        };
        if best
            .as_ref()
            .is_none_or(|(_, best_score)| score > *best_score)
        {
            best = Some((version, score));
        }
    }
    best.map(|(version, _)| version)
}

fn parse_client_version(text: &str) -> Option<(String, u64)> {
    let mut parts = text.split('.');
    let mut values = [0u64; 4];
    for value in &mut values {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *value = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    if values[3] == 0 {
        return None;
    }
    let plausible = (values[0] <= 9 && values[1] >= 100) || values[3] >= 100_000;
    if !plausible {
        return None;
    }
    Some((text.to_owned(), values[3]))
}

#[cfg(test)]
mod tests {
    use super::detect_version;

    #[test]
    fn finds_a_desktop_client_version() {
        assert_eq!(
            detect_version(b"noise\0AppVersion\x000.750.0.7502041\0more"),
            Some("0.750.0.7502041".to_owned())
        );
    }

    #[test]
    fn finds_an_android_client_version() {
        assert_eq!(
            detect_version(b"2.748.0.1527\0paymentSessionId"),
            Some("2.748.0.1527".to_owned())
        );
    }

    #[test]
    fn ignores_ipv4_addresses() {
        assert_eq!(detect_version(b"127.0.0.1 and 8.8.8.8"), None);
    }

    #[test]
    fn ignores_a_build_tool_version_before_the_client_version() {
        assert_eq!(
            detect_version(b"2024.10.20240919.0 then 0.750.0.7502041"),
            Some("0.750.0.7502041".to_owned())
        );
    }

    #[test]
    fn rejects_wrong_component_counts() {
        assert_eq!(detect_version(b"1.2.3 1.2.3.4.5 1..3.4"), None);
    }
}
