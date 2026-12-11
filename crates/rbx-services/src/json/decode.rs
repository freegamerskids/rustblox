//! The canonical JSON decoder.
//!
//! The result is the Luau-shaped model described by the spec's decoding
//! table: object keys are always strings, duplicate keys use the last value,
//! `null` object members are omitted, `null` array elements leave holes, and
//! the numeric and buffer marker objects become numbers and buffers.

use crate::json::{DecodeError, MAX_DEPTH, base64, zstd_frame};
use crate::value::{Table, TableKey, Value};

/// Decodes one complete JSON text.
pub fn decode(input: &[u8]) -> Result<Value, DecodeError> {
    let text = match std::str::from_utf8(input) {
        Ok(text) => text,
        Err(error) => {
            return Err(DecodeError::InvalidUtf8 {
                offset: error.valid_up_to() + 1,
            });
        }
    };
    let _ = text;
    let mut parser = Parser { input, position: 0 };
    parser.skip_whitespace();
    let value = parser.parse_value(0)?;
    parser.skip_whitespace();
    if parser.position != input.len() {
        return Err(parser.invalid_json("trailing data"));
    }
    Ok(value)
}

struct Parser<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.input.get(self.position).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.input.get(self.position + offset).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.position += 1;
        Some(byte)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.position += 1;
        }
    }

    fn invalid_json(&self, reason: &'static str) -> DecodeError {
        DecodeError::InvalidJson {
            offset: self.position + 1,
            reason,
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, DecodeError> {
        match self.peek() {
            None => Err(DecodeError::UnexpectedEnd),
            Some(b'{') => self.parse_object(depth),
            Some(b'[') => self.parse_array(depth),
            Some(b'"') => Ok(Value::String(self.parse_string()?)),
            Some(b't') => self.parse_literal(b"true", Value::Bool(true)),
            Some(b'f') => self.parse_literal(b"false", Value::Bool(false)),
            Some(b'n') => self.parse_literal(b"null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(_) => Err(self.invalid_json("unexpected token")),
        }
    }

    fn parse_literal(&mut self, literal: &[u8], value: Value) -> Result<Value, DecodeError> {
        let remaining = &self.input[self.position..];
        if remaining.len() < literal.len() {
            self.position = self.input.len();
            return Err(DecodeError::UnexpectedEnd);
        }
        if &remaining[..literal.len()] != literal {
            return Err(self.invalid_json("unexpected token"));
        }
        self.position += literal.len();
        Ok(value)
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, DecodeError> {
        let open = self.position;
        self.check_depth(depth, open)?;
        self.position += 1;
        let mut table = Table::new();
        self.skip_whitespace();
        if self.peek() == Some(b'}') {
            self.position += 1;
            return Ok(Value::Table(table));
        }
        loop {
            self.skip_whitespace();
            if self.peek() != Some(b'"') {
                return Err(match self.peek() {
                    None => DecodeError::UnexpectedEnd,
                    Some(_) => self.invalid_json("unexpected token"),
                });
            }
            let key = self.parse_string()?;
            self.skip_whitespace();
            if self.peek() != Some(b':') {
                return Err(match self.peek() {
                    None => DecodeError::UnexpectedEnd,
                    Some(_) => self.invalid_json("expected colon"),
                });
            }
            self.position += 1;
            self.skip_whitespace();
            let value = self.parse_value(depth + 1)?;
            let key = TableKey::String(key);
            if matches!(value, Value::Null) {
                table.remove(&key);
            } else {
                table.insert(key, value);
            }
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.position += 1;
                    self.skip_whitespace();
                    if self.peek() == Some(b'}') {
                        return Err(self.invalid_json("unexpected token"));
                    }
                }
                Some(b'}') => {
                    self.position += 1;
                    break;
                }
                None => return Err(DecodeError::UnexpectedEnd),
                Some(_) => return Err(self.invalid_json("unexpected token")),
            }
        }
        self.apply_markers(table, open)
    }

    fn parse_array(&mut self, depth: usize) -> Result<Value, DecodeError> {
        let open = self.position;
        self.check_depth(depth, open)?;
        self.position += 1;
        let mut table = Table::new();
        let mut index = 1.0f64;
        self.skip_whitespace();
        if self.peek() == Some(b']') {
            self.position += 1;
            return Ok(Value::Table(table));
        }
        loop {
            self.skip_whitespace();
            let value = self.parse_value(depth + 1)?;
            if !matches!(value, Value::Null) {
                table.insert(TableKey::Number(index), value);
            }
            index += 1.0;
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.position += 1;
                    self.skip_whitespace();
                    if self.peek() == Some(b']') {
                        return Err(self.invalid_json("unexpected token"));
                    }
                }
                Some(b']') => {
                    self.position += 1;
                    break;
                }
                None => return Err(DecodeError::UnexpectedEnd),
                Some(_) => return Err(self.invalid_json("unexpected token")),
            }
        }
        Ok(Value::Table(table))
    }

    fn check_depth(&self, depth: usize, open: usize) -> Result<(), DecodeError> {
        if depth >= MAX_DEPTH {
            return Err(DecodeError::Nesting { offset: open + 1 });
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<Vec<u8>, DecodeError> {
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.position += 1;
        let mut output = Vec::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(DecodeError::UnexpectedEnd);
            };
            match byte {
                b'"' => {
                    self.position += 1;
                    return Ok(output);
                }
                b'\\' => {
                    let escape_start = self.position;
                    self.position += 1;
                    let Some(escape) = self.bump() else {
                        return Err(DecodeError::UnexpectedEnd);
                    };
                    match escape {
                        b'"' => output.push(b'"'),
                        b'\\' => output.push(b'\\'),
                        b'/' => output.push(b'/'),
                        b'b' => output.push(0x08),
                        b'f' => output.push(0x0c),
                        b'n' => output.push(b'\n'),
                        b'r' => output.push(b'\r'),
                        b't' => output.push(b'\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            if (0xd800..=0xdbff).contains(&first) {
                                if self.peek() != Some(b'\\') || self.peek_at(1) != Some(b'u') {
                                    return Err(DecodeError::InvalidSurrogate {
                                        offset: escape_start + 1,
                                    });
                                }
                                self.position += 2;
                                let second = self.parse_hex4()?;
                                if !(0xdc00..=0xdfff).contains(&second) {
                                    return Err(DecodeError::InvalidSurrogate {
                                        offset: escape_start + 1,
                                    });
                                }
                                let code = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                                push_code_point(&mut output, code);
                            } else if (0xdc00..=0xdfff).contains(&first) {
                                return Err(DecodeError::InvalidSurrogate {
                                    offset: escape_start + 1,
                                });
                            } else {
                                push_code_point(&mut output, first);
                            }
                        }
                        _ => return Err(self.invalid_json("invalid escape")),
                    }
                }
                byte if byte < 0x20 => {
                    return Err(DecodeError::ControlCharacter {
                        offset: self.position + 1,
                    });
                }
                _ => {
                    // The whole input is valid UTF-8, so copying bytes of one
                    // code point at a time is safe. Copy the full sequence to
                    // keep the output valid even before validation elsewhere.
                    let length = utf8_length(byte);
                    let end = (self.position + length).min(self.input.len());
                    output.extend_from_slice(&self.input[self.position..end]);
                    self.position = end;
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, DecodeError> {
        let mut value = 0u32;
        for _ in 0..4 {
            let Some(byte) = self.bump() else {
                return Err(DecodeError::UnexpectedEnd);
            };
            let Some(digit) = hex_value(byte) else {
                return Err(self.invalid_json("invalid unicode escape"));
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Value, DecodeError> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.position += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(self.invalid_json("unexpected digit after leading zero"));
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            None => return Err(DecodeError::UnexpectedEnd),
            Some(_) => return Err(self.invalid_json("unexpected token")),
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            match self.peek() {
                None => return Err(DecodeError::UnexpectedEnd),
                Some(b'0'..=b'9') => {
                    while matches!(self.peek(), Some(b'0'..=b'9')) {
                        self.position += 1;
                    }
                }
                Some(_) => return Err(self.invalid_json("unexpected token")),
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            match self.peek() {
                None => return Err(DecodeError::UnexpectedEnd),
                Some(b'0'..=b'9') => {
                    while matches!(self.peek(), Some(b'0'..=b'9')) {
                        self.position += 1;
                    }
                }
                Some(_) => return Err(self.invalid_json("unexpected token")),
            }
        }
        let text = std::str::from_utf8(&self.input[start..self.position])
            .expect("the number token is ASCII");
        let number: f64 = text
            .parse()
            .map_err(|_| self.invalid_json("unexpected token"))?;
        if !number.is_finite() {
            return Err(DecodeError::NumberOutOfRange { offset: start + 1 });
        }
        Ok(Value::Number(number))
    }

    fn apply_markers(&self, table: Table, open: usize) -> Result<Value, DecodeError> {
        if let Some(number) = numeric_marker(&table) {
            return Ok(Value::Number(number));
        }
        if let Some(text) = buffer_marker(&table) {
            let Some(compressed) = base64::decode(text) else {
                return Err(DecodeError::InvalidBuffer { offset: open + 1 });
            };
            let Some(bytes) = zstd_frame::decode(&compressed) else {
                return Err(DecodeError::InvalidBuffer { offset: open + 1 });
            };
            return Ok(Value::Buffer(bytes));
        }
        Ok(Value::Table(table))
    }
}

fn numeric_marker(table: &Table) -> Option<f64> {
    if table.len() != 2 {
        return None;
    }
    let t = table.get_str("t")?.as_str()?;
    let v = table.get_str("v")?.as_str()?;
    if t != "numeric" {
        return None;
    }
    match v {
        "inf" => Some(f64::INFINITY),
        "-inf" => Some(f64::NEG_INFINITY),
        "NaN" => Some(f64::NAN),
        _ => None,
    }
}

fn buffer_marker(table: &Table) -> Option<&[u8]> {
    if table.len() != 2 {
        return None;
    }
    let t = table.get_str("t")?.as_str()?;
    if t != "buffer" {
        return None;
    }
    match table.get_str("zbase64")? {
        Value::String(bytes) => Some(bytes),
        _ => None,
    }
}

fn hex_value(byte: u8) -> Option<u32> {
    Some(u32::from(match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => return None,
    }))
}

fn utf8_length(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

fn push_code_point(output: &mut Vec<u8>, code: u32) {
    if let Some(character) = char::from_u32(code) {
        let mut buffer = [0u8; 4];
        output.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
    }
}
