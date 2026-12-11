//! Round-trip tests against the stock Luau compiler: no Roblox bytes needed.

use mlua::Lua;
use mlua::chunk::Compiler;
use rbx_bytecode::{Error, SIGNATURE, is_compiled_source, to_loadable, translate_source, v14};

const TRAILER: [u8; 24] = [0x5a; 24];

fn compile(source: &str, optimization: u8) -> Vec<u8> {
    Compiler::new()
        .set_optimization_level(optimization)
        .set_debug_level(1)
        .compile(source)
        .expect("synthetic source compiles")
}

/// Builds the value the official compiler would store for `stock`.
fn compiled_source(stock: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&SIGNATURE);
    out.extend_from_slice(&v14::encode(stock).expect("stock chunk encodes"));
    out.extend_from_slice(&TRAILER);
    out
}

#[test]
fn translates_to_the_exact_stock_chunk() {
    let sources = [
        "return 40 + 2",
        "local function double(x) return x * 2 end return double",
        "local t = {1, 2, 3}\nreturn function(i) return t[i] + #t end",
        "local s = 0\nfor i = 1, 10 do s += i end\nreturn s",
        "return function(a, b) if a == b then return 'same' end return 'other' end",
        "local x = game and game.Name\nreturn type(x)",
    ];
    for source in sources {
        for optimization in 0..=2 {
            let stock = compile(source, optimization);
            let wrapped = compiled_source(&stock);
            assert!(is_compiled_source(&wrapped));
            let translated = to_loadable(&wrapped).expect("translates");
            assert_eq!(
                translated, stock,
                "opcode decode must reproduce the compiler output for {source:?} at O{optimization}"
            );

            let container = v14::Container::parse(&wrapped[SIGNATURE.len()..]).expect("parses");
            assert_eq!(container.version(), v14::VERSION);
            assert_eq!(container.type_version(), v14::TYPE_VERSION);
            assert_eq!(container.trailer(), TRAILER);
            assert!((container.main() as usize) < container.functions().len());
        }
    }
}

#[test]
fn encoded_form_round_trips() {
    let stock = compile("local a = { x = 1 }\nreturn a.x + 1", 1);
    let encoded = v14::encode(&stock).expect("encodes");
    assert_ne!(encoded, stock);
    assert_eq!(v14::translate(&encoded).expect("decodes"), stock);

    // The container's body is the encoded chunk, so the helper agrees with the
    // full compiled-source path.
    let wrapped = compiled_source(&stock);
    assert_eq!(
        &wrapped[SIGNATURE.len()..wrapped.len() - TRAILER.len()],
        &encoded[..]
    );
}

#[test]
fn translated_chunks_load_and_run() {
    let stock = compile(
        "local function add(a, b) return a + b end\nreturn add(20, 22)",
        2,
    );
    let translated = translate_source(&compiled_source(&stock)).expect("translates");

    let lua = Lua::new();
    let from_bytecode: i64 = lua
        .load(&translated)
        .eval()
        .expect("translated bytecode runs");
    assert_eq!(from_bytecode, 42);

    let from_source: i64 = lua
        .load("local function add(a, b) return a + b end\nreturn add(20, 22)")
        .eval()
        .expect("source runs");
    assert_eq!(from_bytecode, from_source);
}

#[test]
fn rejects_non_compiled_sources() {
    assert_eq!(to_loadable(b"return 1"), Err(Error::NotCompiledSource));
    assert_eq!(translate_source(b"return 1"), Err(Error::NotCompiledSource));
    assert_eq!(translate_source(b""), Err(Error::NotCompiledSource));
    assert!(!is_compiled_source(b"Rz\x01"));
}

#[test]
fn rejects_other_versions() {
    let mut version_13 = SIGNATURE.to_vec();
    version_13.extend_from_slice(&[13, 3, 0, 0, 0]);
    assert_eq!(
        translate_source(&version_13),
        Err(Error::UnsupportedVersion(13))
    );

    let mut type_version_2 = SIGNATURE.to_vec();
    type_version_2.extend_from_slice(&[14, 2, 0, 0, 0]);
    assert_eq!(
        translate_source(&type_version_2),
        Err(Error::UnsupportedTypeVersion(2))
    );
}

#[test]
fn rejects_unknown_opcodes() {
    let stock = compile("return 1", 1);
    let mut encoded = v14::encode(&stock).expect("encodes");
    let container = v14::Container::parse(&encoded).expect("parses encoded chunk");
    let (offset, count) = container.function_code(0).expect("locates code");
    assert!(count > 0);
    encoded[offset] = v14::encode_opcode(200);
    let err = v14::translate(&encoded).expect_err("unknown opcode is rejected");
    assert!(matches!(
        err,
        Error::UnknownOpcode {
            byte: 88,
            instruction: 0,
            function: 0,
        }
    ));
}

#[test]
fn rejects_truncated_chunks() {
    let stock = compile("return 40 + 2", 1);
    let wrapped = compiled_source(&stock);
    let truncated = &wrapped[..SIGNATURE.len() + 3];
    assert!(matches!(
        translate_source(truncated),
        Err(Error::Truncated(_) | Error::LengthOutOfRange { .. })
    ));
}
