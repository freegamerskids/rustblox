use crate::json::{DecodeError, EncodeError, encode};
use crate::value::{Table, TableKey, UnsupportedType, Value};

fn number(value: f64) -> Value {
    Value::Number(value)
}

fn string(value: &str) -> Value {
    Value::str(value)
}

fn object(entries: &[(&str, Value)]) -> Value {
    Value::Table(Table::from_entries(
        entries
            .iter()
            .map(|(key, value)| (TableKey::str(key), value.clone())),
    ))
}

fn encoded(value: Value) -> String {
    encode(&value).expect("encode")
}

fn decode_text(text: &str) -> Result<Value, DecodeError> {
    crate::json::decode(text.as_bytes())
}

#[test]
fn encode_table_classification() {
    assert_eq!(encoded(Value::Table(Table::new())), "[]");
    assert_eq!(
        encoded(Value::array([number(1.0), number(2.0), number(3.0)])),
        "[1,2,3]"
    );
    assert_eq!(encoded(object(&[("a", number(1.0))])), "{\"a\":1}");
    assert_eq!(
        encoded(object(&[("b", number(2.0)), ("a", number(1.0))])),
        "{\"a\":1,\"b\":2}"
    );
    // A mixed table that is also a contiguous array drops string keys.
    let mut mixed = Table::new();
    mixed.insert_number(1.0, number(1.0));
    mixed.insert_number(2.0, number(2.0));
    mixed.insert_str("a", number(3.0));
    assert_eq!(encoded(Value::Table(mixed)), "[1,2]");
    // A single high numeric key is an object.
    let mut high = Table::new();
    high.insert_number(2.0, string("x"));
    assert_eq!(encoded(Value::Table(high)), "{\"2\":\"x\"}");
    // A hole is an object; keys are sorted as text.
    let mut hole = Table::new();
    hole.insert_number(1.0, number(1.0));
    hole.insert_number(3.0, number(3.0));
    assert_eq!(encoded(Value::Table(hole)), "{\"1\":1,\"3\":3}");
    // String keys sort by bytes, not numerically.
    assert_eq!(
        encoded(object(&[("10", number(1.0)), ("2", number(2.0))])),
        "{\"10\":1,\"2\":2}"
    );
}

#[test]
fn encode_scalars() {
    assert_eq!(encoded(Value::Bool(true)), "true");
    assert_eq!(encoded(Value::Bool(false)), "false");
    assert_eq!(encoded(number(0.0)), "0");
    assert_eq!(encoded(number(-0.0)), "0");
    assert_eq!(encoded(number(1.0)), "1");
    assert_eq!(encoded(number(1.5)), "1.5");
    assert_eq!(encoded(number(1.0 / 3.0)), "0.3333333333333333");
    assert_eq!(encoded(number(1e20)), "100000000000000000000");
    assert_eq!(encoded(number(1e21)), "1e21");
    assert_eq!(encoded(number(1e-6)), "0.000001");
    assert_eq!(encoded(number(1e-7)), "1e-7");
    assert_eq!(encoded(number(5e-324)), "5e-324");
    assert_eq!(
        encoded(number(1.2345678901234567e300)),
        "1.2345678901234567e300"
    );
    assert_eq!(encoded(number(9_007_199_254_740_993.0)), "9007199254740992");
    assert_eq!(
        encoded(number(f64::NAN)),
        "{\"m\":null,\"t\":\"numeric\",\"v\":\"NaN\"}"
    );
    assert_eq!(
        encoded(number(f64::INFINITY)),
        "{\"m\":null,\"t\":\"numeric\",\"v\":\"inf\"}"
    );
    assert_eq!(
        encoded(number(f64::NEG_INFINITY)),
        "{\"m\":null,\"t\":\"numeric\",\"v\":\"-inf\"}"
    );
}

#[test]
fn encode_string_escapes() {
    assert_eq!(encoded(string("\u{1}")), "\"\\u0001\"");
    assert_eq!(
        encoded(string("\u{8}\u{9}\u{A}\u{C}\u{D}")),
        "\"\\b\\t\\n\\f\\r\""
    );
    assert_eq!(encoded(string("a\"b\\c")), "\"a\\\"b\\\\c\"");
    assert_eq!(encoded(string("é")), "\"é\"");
    assert_eq!(encoded(string("a/b")), "\"a/b\"");
}

#[test]
fn encode_errors() {
    assert_eq!(
        encode(&Value::Null).expect_err("nil"),
        EncodeError::TopLevelNil
    );
    let mut invalid_key = Table::new();
    invalid_key.insert(TableKey::Unsupported, number(1.0));
    assert_eq!(
        encode(&Value::Table(invalid_key)).expect_err("key"),
        EncodeError::InvalidTableKeyType
    );
    assert_eq!(
        encode(&object(&[(
            "f",
            Value::Unsupported(UnsupportedType::Function)
        )]))
        .expect_err("function"),
        EncodeError::UnsupportedType(UnsupportedType::Function)
    );
    assert_eq!(
        encode(&Value::String(vec![0xff])).expect_err("utf8"),
        EncodeError::InvalidUtf8
    );
    let mut cyclic = Table::new();
    cyclic.insert_str("self", Value::Cyclic);
    assert_eq!(
        encode(&Value::Table(cyclic)).expect_err("cycle"),
        EncodeError::Cyclic
    );
    assert_eq!(
        encode(&Value::Table(Table::from_entries([(
            TableKey::Unsupported,
            number(1.0),
        )])))
        .expect_err("invalid key"),
        EncodeError::InvalidTableKeyType
    );
    // 401 nested arrays fail, 400 succeed.
    let mut value = Value::Table(Table::new());
    for _ in 0..399 {
        let mut outer = Table::new();
        outer.insert_number(1.0, value);
        value = Value::Table(outer);
    }
    assert!(encode(&value).is_ok());
    let mut outer = Table::new();
    outer.insert_number(1.0, value);
    assert_eq!(
        encode(&Value::Table(outer)).expect_err("depth"),
        EncodeError::Nesting
    );
    let oversized = vec![1u8; crate::json::MAX_BUFFER_BYTES + 1];
    assert_eq!(
        encode(&Value::Buffer(oversized)).expect_err("buffer"),
        EncodeError::BufferTooLarge
    );
}

#[test]
fn buffer_marker_round_trips() {
    let value = Value::Buffer(b"rustblox".to_vec());
    let text = encoded(value.clone());
    assert!(text.starts_with("{\"m\":null,\"t\":\"buffer\",\"zbase64\":\""));
    assert!(text.contains("\"t\":\"buffer\""));
    assert_eq!(decode_text(&text).expect("decode"), value);
}

#[test]
fn decodes_documented_values() {
    assert_eq!(
        decode_text("[]").expect("empty array"),
        Value::Table(Table::new())
    );
    assert_eq!(
        decode_text("{}").expect("empty object"),
        Value::Table(Table::new())
    );
    assert_eq!(
        decode_text("{\"a\":1}").expect("object"),
        object(&[("a", number(1.0))])
    );
    let array = decode_text("[1,2,3]").expect("array");
    assert_eq!(
        array.as_table().expect("table").get_number(2.0),
        Some(&number(2.0))
    );
    assert_eq!(decode_text("null").expect("null"), Value::Null);
    assert_eq!(decode_text("\"x\"").expect("string"), string("x"));
    assert_eq!(decode_text("123").expect("number"), number(123.0));
    assert_eq!(decode_text("true").expect("bool"), Value::Bool(true));
    assert_eq!(
        decode_text("{\"a\":1,\"a\":2}").expect("duplicate"),
        object(&[("a", number(2.0))])
    );
    assert_eq!(
        decode_text("{\"1\":\"a\"}").expect("numeric string key"),
        object(&[("1", string("a"))])
    );
    assert_eq!(
        decode_text("{\"a\":1,\"1\":2}").expect("two keys"),
        object(&[("a", number(1.0)), ("1", number(2.0))])
    );
    let holes = decode_text("[1,null,3]").expect("holes");
    let holes = holes.as_table().expect("table");
    assert_eq!(holes.len(), 2);
    assert_eq!(holes.get_number(1.0), Some(&number(1.0)));
    assert_eq!(holes.get_number(3.0), Some(&number(3.0)));
    assert!(holes.get_number(2.0).is_none());
    assert_eq!(
        decode_text("{\"a\":null}").expect("null member"),
        Value::Table(Table::new())
    );
    assert_eq!(decode_text("\"\\u00E9\"").expect("escape"), string("é"));
    assert_eq!(
        decode_text("\"\\uD83D\\uDE00\"").expect("surrogate"),
        string("😀")
    );
    assert_eq!(
        decode_text("{\"m\":null,\"t\":\"numeric\",\"v\":\"inf\"}").expect("inf"),
        number(f64::INFINITY)
    );
    let nan = decode_text("{\"t\":\"numeric\",\"v\":\"NaN\"}").expect("nan");
    assert!(matches!(nan, Value::Number(value) if value.is_nan()));
    assert_eq!(
        decode_text("{\"m\":null,\"t\":\"numeric\",\"v\":\"-inf\"}").expect("-inf"),
        number(f64::NEG_INFINITY)
    );
    assert_eq!(
        decode_text("{\"m\":null,\"t\":\"numeric\",\"v\":\"Infinity\"}").expect("ordinary"),
        object(&[("t", string("numeric")), ("v", string("Infinity"))])
    );
    assert_eq!(
        decode_text("{\"m\":1,\"t\":\"numeric\",\"v\":\"inf\"}").expect("ordinary"),
        object(&[
            ("m", number(1.0)),
            ("t", string("numeric")),
            ("v", string("inf")),
        ])
    );
    assert_eq!(
        decode_text("{\"m\":null,\"t\":\"numeric\",\"v\":\"inf\",\"x\":1}").expect("ordinary"),
        object(&[
            ("t", string("numeric")),
            ("v", string("inf")),
            ("x", number(1.0))
        ])
    );
    assert_eq!(
        decode_text("9007199254740993").expect("rounded"),
        number(9_007_199_254_740_992.0)
    );
    let negative_zero = decode_text("-0").expect("-0");
    assert!(matches!(
        negative_zero,
        Value::Number(value) if value == 0.0 && value.is_sign_negative()
    ));
    assert_eq!(encoded(negative_zero), "0");
}

#[test]
fn decode_error_offsets_and_reasons() {
    let cases = [
        (
            "[1,]",
            "JSONDecode: invalid JSON at byte 4: unexpected token",
        ),
        (
            "{\"a\":01}",
            "JSONDecode: invalid JSON at byte 7: unexpected digit after leading zero",
        ),
        ("\"abc", "JSONDecode: unexpected end of input"),
        ("[1]x", "JSONDecode: invalid JSON at byte 4: trailing data"),
        (
            "// comment",
            "JSONDecode: invalid JSON at byte 1: unexpected token",
        ),
        (
            "\u{feff}{}",
            "JSONDecode: invalid JSON at byte 1: unexpected token",
        ),
        (
            "\"\\uD800\"",
            "JSONDecode: invalid surrogate pair at byte 2",
        ),
        ("1e309", "JSONDecode: number out of range at byte 1"),
        (
            "\"a\u{1}b\"",
            "JSONDecode: control character in string at byte 3",
        ),
        ("", "JSONDecode: unexpected end of input"),
        ("   ", "JSONDecode: unexpected end of input"),
        (
            "{\"a\" 1}",
            "JSONDecode: invalid JSON at byte 6: expected colon",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(
            decode_text(input).expect_err(input).to_string(),
            expected,
            "input {input:?}"
        );
    }

    let mut deep = String::new();
    for _ in 0..401 {
        deep.push('[');
    }
    assert_eq!(
        decode_text(&deep).expect_err("depth").to_string(),
        "JSONDecode: nesting exceeds 400 at byte 401"
    );

    let invalid_utf8 = [b'"', 0xff, b'"'];
    assert_eq!(
        crate::json::decode(&invalid_utf8)
            .expect_err("utf8")
            .to_string(),
        "JSONDecode: invalid UTF-8 at byte 2"
    );
}

#[test]
fn decodes_published_buffer_vector() {
    let text =
        "{\"m\":null,\"t\":\"buffer\",\"zbase64\":\"KLUv/SA8rQAAeEhlbGxvRnJvbVJvYmxveAEAijnr\"}";
    let value = decode_text(text).expect("buffer marker");
    let Value::Buffer(bytes) = value else {
        panic!("expected buffer");
    };
    assert_eq!(bytes, b"HelloFromRoblox".repeat(4));
    assert_eq!(
        decode_text("{\"m\":null,\"t\":\"buffer\",\"zbase64\":\"not-base64!\"}")
            .expect_err("bad base64")
            .to_string(),
        "JSONDecode: invalid buffer at byte 1"
    );
}
