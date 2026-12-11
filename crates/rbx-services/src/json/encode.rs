//! The canonical JSON encoder.

use crate::json::number::{format_integer_key, format_number};
use crate::json::{EncodeError, MAX_BUFFER_BYTES, MAX_DEPTH, base64, zstd_frame};
use crate::value::{Table, TableKey, Value};

/// Encodes one value as canonical JSON text.
pub fn encode(value: &Value) -> Result<String, EncodeError> {
    if matches!(value, Value::Null) {
        return Err(EncodeError::TopLevelNil);
    }
    let mut output = String::new();
    write_value(value, 0, &mut output)?;
    Ok(output)
}

fn write_value(value: &Value, depth: usize, output: &mut String) -> Result<(), EncodeError> {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(true) => output.push_str("true"),
        Value::Bool(false) => output.push_str("false"),
        Value::Number(number) => write_number(*number, output),
        Value::String(bytes) => write_string(bytes, output)?,
        Value::Buffer(bytes) => write_buffer(bytes, output)?,
        Value::Table(table) => write_table(table, depth + 1, output)?,
        Value::Cyclic => return Err(EncodeError::Cyclic),
        Value::Unsupported(kind) => return Err(EncodeError::UnsupportedType(*kind)),
    }
    Ok(())
}

fn write_number(number: f64, output: &mut String) {
    if number.is_nan() {
        output.push_str("{\"m\":null,\"t\":\"numeric\",\"v\":\"NaN\"}");
    } else if number == f64::INFINITY {
        output.push_str("{\"m\":null,\"t\":\"numeric\",\"v\":\"inf\"}");
    } else if number == f64::NEG_INFINITY {
        output.push_str("{\"m\":null,\"t\":\"numeric\",\"v\":\"-inf\"}");
    } else {
        output.push_str(&format_number(number));
    }
}

fn write_string(bytes: &[u8], output: &mut String) -> Result<(), EncodeError> {
    let text = std::str::from_utf8(bytes).map_err(|_| EncodeError::InvalidUtf8)?;
    output.push('"');
    for character in text.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\u{0008}' => output.push_str("\\b"),
            '\u{0009}' => output.push_str("\\t"),
            '\u{000a}' => output.push_str("\\n"),
            '\u{000c}' => output.push_str("\\f"),
            '\u{000d}' => output.push_str("\\r"),
            character if (character as u32) < 0x20 => {
                let code = character as u32;
                output.push_str("\\u00");
                output.push(hex_digit((code >> 4) & 0xf));
                output.push(hex_digit(code & 0xf));
            }
            character => output.push(character),
        }
    }
    output.push('"');
    Ok(())
}

fn hex_digit(value: u32) -> char {
    match value {
        0..=9 => char::from(b'0' + value as u8),
        _ => char::from(b'a' + (value as u8 - 10)),
    }
}

fn write_buffer(bytes: &[u8], output: &mut String) -> Result<(), EncodeError> {
    if bytes.len() > MAX_BUFFER_BYTES {
        return Err(EncodeError::BufferTooLarge);
    }
    let frame = zstd_frame::encode(bytes);
    let encoded = base64::encode(&frame);
    output.push_str("{\"m\":null,\"t\":\"buffer\",\"zbase64\":\"");
    output.push_str(&encoded);
    output.push_str("\"}");
    Ok(())
}

fn write_table(table: &Table, depth: usize, output: &mut String) -> Result<(), EncodeError> {
    if depth > MAX_DEPTH {
        return Err(EncodeError::Nesting);
    }
    if table.is_empty() {
        output.push_str("[]");
        return Ok(());
    }

    // Validate every key first: an invalid key is an error even when the
    // table would otherwise classify as an array.
    for (key, _) in table.entries() {
        match key {
            TableKey::Number(number) => {
                if !number.is_finite() || number.fract() != 0.0 {
                    return Err(EncodeError::InvalidTableKeyType);
                }
            }
            TableKey::String(_) => {}
            TableKey::Unsupported => return Err(EncodeError::InvalidTableKeyType),
        }
    }

    let mut numeric_count = 0usize;
    let mut array = true;
    for (key, _) in table.entries() {
        if let TableKey::Number(number) = key {
            numeric_count += 1;
            if *number < 1.0 || *number > numeric_count as f64 || number.fract() != 0.0 {
                array = false;
            }
        }
    }
    // The loop above only proves `number <= current count`; a final check
    // that every key in 1..=numeric_count exists is needed.
    if array && numeric_count > 0 {
        for index in 1..=numeric_count {
            if table.get_number(index as f64).is_none() {
                array = false;
                break;
            }
        }
    }
    if array && numeric_count > 0 {
        output.push('[');
        for index in 1..=numeric_count {
            if index > 1 {
                output.push(',');
            }
            let value = table
                .get_number(index as f64)
                .expect("array classification checked key presence");
            write_value(value, depth, output)?;
        }
        output.push(']');
        return Ok(());
    }

    // Object form. String keys contribute their bytes; numeric keys are
    // converted to their plain base-10 text. Sorted by UTF-8 byte order.
    let mut names: Vec<(Vec<u8>, &Value)> = Vec::with_capacity(table.len());
    for (key, value) in table.entries() {
        match key {
            TableKey::String(bytes) => names.push((bytes.clone(), value)),
            TableKey::Number(number) => {
                names.push((format_integer_key(*number).into_bytes(), value));
            }
            TableKey::Unsupported => return Err(EncodeError::InvalidTableKeyType),
        }
    }
    names.sort_by(|left, right| left.0.cmp(&right.0));
    output.push('{');
    for (index, (name, value)) in names.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        write_string(name, output)?;
        output.push(':');
        write_value(value, depth, output)?;
    }
    output.push('}');
    Ok(())
}
