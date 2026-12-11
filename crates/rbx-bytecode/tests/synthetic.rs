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

/// Sources chosen to exercise every auxiliary-word family and nested
/// prototypes: imports and globals, table keys, namecalls, table
/// constructors, loops, upvalue captures and fast calls.
const AUXILIARY_SOURCES: &[&str] = &[
    // FASTCALL (one word) followed by GETIMPORT and CALL.
    "local t = {...} return math.max(unpack(t))",
    // NEWTABLE/SETTABLEKS and a child proto.
    "local a = { x = 1, [2] = 3 }\nreturn function() return a.x end",
    // Numeric and generic loops.
    "local s = 0\nfor i = 1, 10 do s += i end\nfor k, v in pairs({}) do s += v end\nreturn s",
    // Ref capture: the compiler poisons CAPTURE's unused C byte.
    "local n = 0\nreturn function() n += 1 return n end",
    // Varargs, select and a string constant.
    "local function f(...) return select('#', ...) end\nlocal t = {...}\nreturn f(unpack(t))",
    // Method namecall and a table constant.
    "local lib = {}\nfunction lib:method(x) return x * 2 end\nreturn lib:method(21)",
];

#[test]
fn round_trips_auxiliary_words_and_nested_prototypes() {
    for source in AUXILIARY_SOURCES {
        for optimization in 0..=2 {
            let stock = compile(source, optimization);
            let translated = to_loadable(&compiled_source(&stock)).expect("translates");
            assert_eq!(
                translated, stock,
                "auxiliary words must round-trip exactly for {source:?} at O{optimization}"
            );
        }
    }
}

#[test]
fn fastcall_is_a_single_word() {
    // FASTCALL carries its skip in C; treating it as two words shifted the
    // next instruction's opcode and left it encoded.
    assert!(!v14::takes_aux(68));
    assert!(!v14::takes_aux(73));
    assert!(!v14::takes_aux(89));
    assert!(v14::takes_aux(60));
    assert!(v14::takes_aux(74));
    assert!(v14::takes_aux(75));
    assert!(v14::takes_aux(66));
}

fn code_word(chunk: &[u8], offset: usize, instruction: usize) -> u32 {
    let start = offset + instruction * 4;
    u32::from_le_bytes(chunk[start..start + 4].try_into().expect("word"))
}

fn set_code_word(chunk: &mut [u8], offset: usize, instruction: usize, word: u32) {
    let start = offset + instruction * 4;
    chunk[start..start + 4].copy_from_slice(&word.to_le_bytes());
}

/// Finds the first instruction with `opcode` and returns its code offset and
/// index.
fn find_instruction(chunk: &[u8], opcode: u8) -> (usize, usize) {
    let container = v14::Container::parse(chunk).expect("parses stock chunk");
    for function in 0..container.functions().len() {
        let (offset, count) = container.function_code(function).expect("locates code");
        for instruction in 0..count {
            if code_word(chunk, offset, instruction) & 0xff == u32::from(opcode) {
                return (offset, instruction);
            }
        }
    }
    panic!("no instruction with opcode {opcode}");
}

#[test]
fn verifier_accepts_compiled_sources() {
    for source in AUXILIARY_SOURCES {
        let stock = compile(source, 1);
        v14::verify(&stock).expect("stock chunk verifies");
    }
}

#[test]
fn verifier_rejects_unknown_opcodes() {
    let mut stock = compile("return 1", 1);
    let container = v14::Container::parse(&stock).expect("parses");
    let (offset, _) = container.function_code(0).expect("locates code");
    stock[offset] = 200;
    assert_eq!(
        v14::verify(&stock),
        Err(Error::UnknownOpcode {
            byte: 200,
            instruction: 0,
            function: 0,
        })
    );
}

#[test]
fn verifier_rejects_register_out_of_range() {
    let mut stock = compile("return 1", 1);
    let container = v14::Container::parse(&stock).expect("parses");
    let (offset, _) = container.function_code(0).expect("locates code");
    set_code_word(&mut stock, offset, 0, 4 | (250 << 8));
    assert!(matches!(
        v14::verify(&stock),
        Err(Error::OperandOutOfRange {
            function: 0,
            instruction: 0,
            field: "A",
            value: 250,
            ..
        })
    ));
}

#[test]
fn verifier_rejects_constant_out_of_range() {
    let mut stock = compile("return 1", 1);
    let container = v14::Container::parse(&stock).expect("parses");
    let (offset, _) = container.function_code(0).expect("locates code");
    set_code_word(&mut stock, offset, 0, 5 | (999 << 16));
    assert!(matches!(
        v14::verify(&stock),
        Err(Error::OperandOutOfRange {
            field: "D",
            value: 999,
            ..
        })
    ));
}

#[test]
fn verifier_rejects_jump_out_of_range() {
    let mut stock = compile("return 1", 1);
    let container = v14::Container::parse(&stock).expect("parses");
    let (offset, _) = container.function_code(0).expect("locates code");
    set_code_word(&mut stock, offset, 0, 23 | (1000 << 16));
    assert!(matches!(
        v14::verify(&stock),
        Err(Error::JumpOutOfRange {
            instruction: 0,
            target: 1001,
            ..
        })
    ));
}

#[test]
fn verifier_rejects_missing_auxiliary_word() {
    let mut stock = compile("return 40 + 2", 1);
    let container = v14::Container::parse(&stock).expect("parses");
    let (offset, count) = container.function_code(0).expect("locates code");
    set_code_word(&mut stock, offset, count - 1, 15);
    assert!(matches!(
        v14::verify(&stock),
        Err(Error::MissingAuxiliary {
            opcode: 15,
            instruction,
            function: 0,
        }) if instruction + 1 == count
    ));
}

#[test]
fn verifier_rejects_proto_out_of_range() {
    let mut stock = compile(
        "local function outer()\n  local x = 1\n  local function inner() x += 1 return x end\n  return inner\nend\nreturn outer",
        1,
    );
    let (offset, instruction) = find_instruction(&stock, 19);
    set_code_word(&mut stock, offset, instruction, 19 | (999 << 16));
    assert!(matches!(
        v14::verify(&stock),
        Err(Error::OperandOutOfRange {
            field: "child proto",
            value: 999,
            ..
        })
    ));
}

#[test]
fn verifier_rejects_malformed_capture_sequence() {
    let mut stock = compile(
        "local function outer()\n  local x = 1\n  local function inner() x += 1 return x end\n  return inner\nend\nreturn outer",
        1,
    );
    let (offset, instruction) = find_instruction(&stock, 19);
    let capture = code_word(&stock, offset, instruction + 1);
    assert_eq!(capture & 0xff, 70, "NEWCLOSURE is followed by CAPTURE");
    set_code_word(&mut stock, offset, instruction + 1, 0);
    assert!(matches!(
        v14::verify(&stock),
        Err(Error::MalformedFunction {
            reason: "closure is not followed by CAPTURE",
            ..
        })
    ));

    // A stray CAPTURE outside a closure is rejected too.
    let mut stock = compile("return 1", 1);
    let (offset, _) = v14::Container::parse(&stock)
        .expect("parses")
        .function_code(0)
        .expect("locates code");
    set_code_word(&mut stock, offset, 0, 70);
    assert!(matches!(
        v14::verify(&stock),
        Err(Error::MalformedFunction {
            reason: "CAPTURE outside a closure",
            ..
        })
    ));
}

#[test]
fn translation_rejects_invalid_operands_in_compiled_sources() {
    let stock = compile("return 40 + 2", 1);
    let mut encoded = v14::encode(&stock).expect("encodes");
    let container = v14::Container::parse(&encoded).expect("parses encoded chunk");
    let (offset, _) = container.function_code(0).expect("locates code");
    // LOADN with a register far beyond maxstack, still with a valid encoded
    // opcode byte.
    let word = u32::from(v14::encode_opcode(4)) | (250 << 8);
    set_code_word(&mut encoded, offset, 0, word);
    let mut wrapped = SIGNATURE.to_vec();
    wrapped.extend_from_slice(&encoded);
    wrapped.extend_from_slice(&TRAILER);
    assert!(matches!(
        translate_source(&wrapped),
        Err(Error::OperandOutOfRange { field: "A", .. })
    ));
}

/// The historical bug: `FASTCALL` was walked as two words, so the following
/// `GETIMPORT` was treated as its auxiliary word and its opcode byte stayed
/// encoded. The verifier must reject that chunk instead of handing it to the
/// VM.
#[test]
fn verifier_rejects_an_undecoded_instruction_after_fastcall() {
    let stock = compile("local t = {...} return math.max(unpack(t))", 1);
    let broken = v14::encode(&stock).expect("encodes");
    let container = v14::Container::parse(&broken).expect("parses encoded chunk");
    let mut skipped = None;
    for function in 0..container.functions().len() {
        let (offset, count) = container.function_code(function).expect("locates code");
        for instruction in 0..count {
            if code_word(&broken, offset, instruction) & 0xff == u32::from(v14::encode_opcode(68)) {
                skipped = Some(offset + (instruction + 1) * 4);
                break;
            }
        }
        if skipped.is_some() {
            break;
        }
    }
    let skipped = skipped.expect("the source compiles to FASTCALL");
    assert_eq!(
        u32::from_le_bytes(broken[skipped..skipped + 4].try_into().expect("word")) & 0xff,
        u32::from(v14::encode_opcode(12)),
        "FASTCALL is followed by the encoded GETIMPORT"
    );
    let mut decoded = broken.clone();
    for function in 0..container.functions().len() {
        let (offset, count) = container.function_code(function).expect("locates code");
        let mut instruction = 0;
        while instruction < count {
            let word = code_word(&broken, offset, instruction);
            let op = v14::decode_opcode((word & 0xff) as u8);
            if offset + instruction * 4 != skipped {
                let word = u32::from(op) | (word & 0xffff_ff00);
                set_code_word(&mut decoded, offset, instruction, word);
            }
            instruction += if v14::takes_aux(op) { 2 } else { 1 };
        }
    }
    assert!(matches!(
        v14::verify(&decoded),
        Err(Error::UnknownOpcode { byte, .. }) if byte == v14::encode_opcode(12)
    ));
}
