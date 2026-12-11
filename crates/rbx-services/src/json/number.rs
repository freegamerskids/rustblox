//! ECMAScript number-to-string formatting for the canonical JSON encoder.
//!
//! Rust's `LowerExp` formatting already produces the shortest digit string
//! that round-trips to the same binary64 value, with the decimal exponent of
//! the first digit. Only the plain-versus-scientific presentation differs from
//! the rule in `docs/spec/server-services.md` section 8.2.

/// Formats a finite, non-zero number using the canonical JSON rule.
pub fn format_number(value: f64) -> String {
    debug_assert!(value.is_finite());
    if value == 0.0 {
        return "0".to_owned();
    }
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("LowerExp always writes an exponent");
    let exponent: i32 = exponent
        .parse()
        .expect("LowerExp writes a decimal exponent");
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, mantissa),
    };
    let digits: String = mantissa
        .chars()
        .filter(|character| *character != '.')
        .collect();

    let mut result = String::new();
    if negative {
        result.push('-');
    }
    if (-6..21).contains(&exponent) {
        if exponent >= 0 {
            let integer_digits = exponent as usize + 1;
            if digits.len() <= integer_digits {
                result.push_str(&digits);
                result.extend(std::iter::repeat_n('0', integer_digits - digits.len()));
            } else {
                result.push_str(&digits[..integer_digits]);
                result.push('.');
                result.push_str(&digits[integer_digits..]);
            }
        } else {
            result.push_str("0.");
            result.extend(std::iter::repeat_n('0', (-exponent - 1) as usize));
            result.push_str(&digits);
        }
    } else {
        result.push_str(&digits[..1]);
        if digits.len() > 1 {
            result.push('.');
            result.push_str(&digits[1..]);
        }
        result.push('e');
        result.push_str(&exponent.to_string());
    }
    result
}

/// Formats an integral finite number as a plain base-10 object key.
pub fn format_integer_key(value: f64) -> String {
    debug_assert!(value.is_finite() && value.fract() == 0.0);
    if value == 0.0 {
        "0".to_owned()
    } else {
        format!("{value:.0}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(value: f64, expected: &str) {
        assert_eq!(format_number(value), expected, "value {value:?}");
    }

    #[test]
    fn plain_thresholds() {
        check(1.0, "1");
        check(-1.5, "-1.5");
        check(1.5, "1.5");
        check(100.0, "100");
        check(0.001, "0.001");
        check(0.000001, "0.000001");
        check(1e20, "100000000000000000000");
        check(123.456, "123.456");
        check(9007199254740992.0, "9007199254740992");
        check(1.0 / 3.0, "0.3333333333333333");
    }

    #[test]
    fn scientific_thresholds() {
        check(1e21, "1e21");
        check(1e-7, "1e-7");
        check(5e-324, "5e-324");
        check(1.2345678901234567e300, "1.2345678901234567e300");
        check(-2.5e-10, "-2.5e-10");
    }

    #[test]
    fn zero_loses_its_sign() {
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(-0.0), "0");
    }
}
