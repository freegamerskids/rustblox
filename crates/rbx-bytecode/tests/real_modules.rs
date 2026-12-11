//! Verification against the official client's content packs.
//!
//! These tests need Roblox's own `extracontent-models.zip` output and the
//! same-version Studio source tree; neither is stored in the repository, so
//! they are ignored by default. Run them locally with the git-ignored cache:
//!
//! ```text
//! RBX_BYTECODE_BULK_DIR=rbx-corescripts-cache/0.750.0.7502041/tree/InExperience \
//!     cargo test -p rbx-bytecode --test real_modules -- --ignored --nocapture
//! ```
//!
//! The default cache root is `rbx-corescripts-cache/0.750.0.7502041` at the
//! workspace root; `RBX_CORESCRIPTS_CACHE` overrides it.
//!
//! Individual files can be supplied with `RBX_BYTECODE_BC` (a `.luau.bc`
//! extracted from a patch) and `RBX_BYTECODE_SOURCE` (the matching Studio
//! `.lua` file).

use std::fs;
use std::path::{Path, PathBuf};

use mlua::chunk::Compiler;
use mlua::{Function, Lua, Table, Value};
use rbx_bytecode::{SIGNATURE, is_compiled_source, translate_source};

const MODULE: &str = "createShallowEqualAndTables";
const ARCHITECTURE_MODULE: &str = "getServerArchitectureSuffix";

fn cache_root() -> PathBuf {
    std::env::var_os("RBX_CORESCRIPTS_CACHE").map_or_else(
        || {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../rbx-corescripts-cache/0.750.0.7502041")
        },
        PathBuf::from,
    )
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn find_named(root: &Path, name: &str, preferred: &str) -> Option<PathBuf> {
    let mut files = Vec::new();
    walk(root, &mut files);
    let mut matches: Vec<PathBuf> = files
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|file| file == name)
        })
        .collect();
    matches.sort_by_key(|path| !path.to_string_lossy().contains(preferred));
    matches.into_iter().next()
}

fn compiled_module(studio_name: &str) -> (PathBuf, PathBuf) {
    // Explicit paths are handy when only one module is being tested; they only
    // apply when the source names the module the caller asked for.
    if let (Some(bc), Some(source)) = (
        std::env::var_os("RBX_BYTECODE_BC").map(PathBuf::from),
        std::env::var_os("RBX_BYTECODE_SOURCE").map(PathBuf::from),
    ) && source.file_stem().and_then(|stem| stem.to_str()) == Some(studio_name)
    {
        return (bc, source);
    }
    let root = cache_root();
    let bc = find_named(&root, &format!("{studio_name}.luau.bc"), "InExperience")
        .unwrap_or_else(|| panic!("no {studio_name}.luau.bc under {root:?}; set RBX_BYTECODE_BC"));
    let source = find_named(&root, &format!("{studio_name}.lua"), studio_name)
        .unwrap_or_else(|| panic!("no {studio_name}.lua under {root:?}; set RBX_BYTECODE_SOURCE"));
    (bc, source)
}

fn compile_source(source: &[u8]) -> Vec<u8> {
    Compiler::new()
        .set_optimization_level(1)
        .set_debug_level(1)
        .compile(source)
        .expect("Studio source compiles")
}

/// Returns every function's instruction words, in serialization order.
fn instruction_words(chunk: &[u8]) -> Vec<Vec<u32>> {
    let container = rbx_bytecode::v14::Container::parse(chunk).expect("parses chunk");
    (0..container.functions().len())
        .map(|index| {
            let (offset, count) = container.function_code(index).expect("locates code");
            (0..count)
                .map(|instruction| {
                    let start = offset + instruction * 4;
                    u32::from_le_bytes(chunk[start..start + 4].try_into().expect("word"))
                })
                .collect()
        })
        .collect()
}

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn translates_to_studio_source_instructions() {
    let (bc, source) = compiled_module(MODULE);
    let bytes = fs::read(&bc).expect("compiled module");
    assert!(is_compiled_source(&bytes), "{}", bc.display());
    let translated = translate_source(&bytes).expect("translates");
    let stock = compile_source(&fs::read(&source).expect("Studio source"));

    // The whole container need not match byte for byte: the Studio source tree
    // is a different revision and the official compiler records native type
    // information and inlining flags our compiler does not. The instruction
    // streams are what the VM executes, and they must match exactly.
    let patch = rbx_bytecode::v14::Container::parse(&translated).expect("parses patch");
    let reference = rbx_bytecode::v14::Container::parse(&stock).expect("parses reference");
    assert_eq!(patch.version(), reference.version());
    assert_eq!(patch.type_version(), reference.type_version());
    assert_eq!(patch.strings(), reference.strings());
    assert_eq!(patch.functions().len(), reference.functions().len());
    assert_eq!(patch.main(), reference.main());
    assert_eq!(
        instruction_words(&translated),
        instruction_words(&stock),
        "decoded instructions must equal the stock compiler output for {}",
        source.display()
    );
}

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn executes_like_the_studio_source() {
    let (bc, source) = compiled_module(MODULE);
    let translated =
        translate_source(&fs::read(&bc).expect("compiled module")).expect("translates");
    let stock = compile_source(&fs::read(&source).expect("Studio source"));

    let lua = Lua::new();
    let from_patch: Function = lua.load(&translated).eval().expect("patch module runs");
    let from_source: Function = lua.load(&stock).eval().expect("source module runs");

    let cases = [
        ("return {}", "return {}", true),
        ("return { a = { x = 1 } }", "return { a = { x = 1 } }", true),
        (
            "return { a = { x = 1 } }",
            "return { a = { x = 2 } }",
            false,
        ),
        (
            "return { a = { x = 1, y = 2 } }",
            "return { a = { x = 1 } }",
            false,
        ),
        (
            "return { a = { x = 1 } }",
            "return { a = { x = 1, y = 2 } }",
            false,
        ),
        ("return { a = 1 }", "return { a = 1 }", false),
        ("return { b = 1 }", "return { b = 1 }", true),
        ("return { b = 1 }", "return { b = 2 }", false),
        ("return { b = 1 }", "return { b = 1, c = 2 }", false),
        (
            "return { a = { x = 1 }, b = 2 }",
            "return { a = { x = 1 }, b = 2 }",
            true,
        ),
    ];
    let keys: Table = lua.load("return { 'a' }").eval().expect("keys table");
    let patch_equal: Function = from_patch.call(keys.clone()).expect("factory call");
    let source_equal: Function = from_source.call(keys).expect("factory call");

    for (previous_source, next_source, expected) in cases {
        let case = format!("{previous_source} vs {next_source}");
        let previous: Table = lua.load(previous_source).eval().expect("previous props");
        let next: Table = lua.load(next_source).eval().expect("next props");
        let patch_result: bool = patch_equal
            .call((previous.clone(), next.clone()))
            .expect("patch comparison");
        let source_result: bool = source_equal
            .call((previous, next))
            .expect("source comparison");
        assert_eq!(patch_result, expected, "case {case}");
        assert_eq!(source_result, expected, "case {case}");
    }
}

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn executes_a_pcall_based_module_like_the_studio_source() {
    let (bc, source) = compiled_module(ARCHITECTURE_MODULE);
    let translated =
        translate_source(&fs::read(&bc).expect("compiled module")).expect("translates");
    let stock = compile_source(&fs::read(&source).expect("Studio source"));
    assert_eq!(
        instruction_words(&translated),
        instruction_words(&stock),
        "decoded instructions must equal the stock compiler output for {}",
        source.display()
    );

    let lua = Lua::new();
    let from_patch: Function = lua.load(&translated).eval().expect("patch module runs");
    let from_source: Function = lua.load(&stock).eval().expect("source module runs");

    for lua_source in [
        "local t = {} function t:GetRobloxArchitecture() return 'x86_64' end return t",
        "local t = {} function t:GetRobloxArchitecture() error('disabled') end return t",
        "local t = {} function t:GetRobloxArchitecture() return '' end return t",
        "return {}",
    ] {
        let argument: Value = lua.load(lua_source).eval().expect("argument table");
        let patch_result: String = from_patch
            .call(argument.clone())
            .expect("patch module returns a string");
        let source_result: String = from_source
            .call(argument)
            .expect("source module returns a string");
        assert_eq!(patch_result, source_result, "case {lua_source:?}");
    }
}

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn translates_and_loads_a_real_tree() {
    let Some(root) = std::env::var_os("RBX_BYTECODE_BULK_DIR").map(PathBuf::from) else {
        eprintln!("set RBX_BYTECODE_BULK_DIR to a tree of extracted .luau.bc modules");
        return;
    };
    let mut files = Vec::new();
    walk(&root, &mut files);
    let lua = Lua::new();
    let mut modules = 0usize;
    let mut failures = Vec::new();
    for path in files {
        if path.extension().and_then(|extension| extension.to_str()) != Some("bc") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if !is_compiled_source(&bytes) {
            continue;
        }
        modules += 1;
        match translate_source(&bytes) {
            Ok(chunk) => {
                if let Err(error) = lua.load(&chunk).set_name("module").into_function() {
                    failures.push(format!("{}: {error}", path.display()));
                }
            }
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
    }
    assert!(modules > 0, "no compiled modules under {root:?}");
    assert!(
        failures.is_empty(),
        "{} of {modules} modules failed: {:?}",
        failures.len(),
        failures.iter().take(10).collect::<Vec<_>>()
    );
    eprintln!("translated and loaded {modules} real modules from {root:?}");
}

#[test]
fn signature_matches_the_documented_bytes() {
    assert_eq!(SIGNATURE, [0x52, 0x7a, 0x10, 0x4a, 0x5b, 0x32, 0x09, 0xe0]);
}

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn verifies_every_compiled_module_in_the_packs() {
    let root = cache_root();
    let mut modules = 0usize;
    let mut failures = Vec::new();
    for pack in [
        "tree/InExperience",
        "tree/UniversalApp",
        "tree/CrossExpVoice",
    ] {
        let mut files = Vec::new();
        walk(&root.join(pack), &mut files);
        files.sort();
        for path in files {
            if path.extension().and_then(|extension| extension.to_str()) != Some("bc") {
                continue;
            }
            let bytes = fs::read(&path).expect("readable module");
            if !is_compiled_source(&bytes) {
                continue;
            }
            modules += 1;
            match translate_source(&bytes) {
                Ok(chunk) => {
                    if let Err(error) = rbx_bytecode::v14::verify(&chunk) {
                        failures.push(format!("{}: {error}", path.display()));
                    }
                }
                Err(error) => failures.push(format!("{}: {error}", path.display())),
            }
        }
    }
    assert_eq!(
        modules, 48_273,
        "the pinned cache has 48,273 compiled sources"
    );
    assert!(
        failures.is_empty(),
        "{} of {modules} modules failed verification: {:?}",
        failures.len(),
        failures.iter().take(20).collect::<Vec<_>>()
    );
    eprintln!("verified {modules} compiled modules");
}

/// The compiler stores `0xFF` in the unused C operand of a `CAPTURE` that
/// captures a register by reference; stock Luau ignores it. The earlier
/// extractor in the cache zeroed that byte but decoded every other word the
/// same way, so this module is a byte-for-byte oracle for the transform once
/// the auxiliary-word walk is right.
#[test]
#[ignore = "needs Roblox CoreScripts"]
fn decoding_matches_the_pre_extracted_supplement_except_unused_capture_bytes() {
    let root = cache_root();
    let pack = root.join(
        "tree/InExperience/PatchRoot/DataModelInstances/CoreGui/RobloxGui/Modules/AbuseReportMenu/Components/Containers/ReportPersonMenuItemsContainer.luau.bc",
    );
    let reference = root.join(
        "source/CoreGui/RobloxGui/Modules/AbuseReportMenu/Components/Containers/ReportPersonMenuItemsContainer.luau.bc",
    );
    if !pack.is_file() || !reference.is_file() {
        eprintln!("skipping: pinned cache does not contain both files");
        return;
    }
    let translated = translate_source(&fs::read(&pack).expect("pack module")).expect("translates");
    let reference = fs::read(&reference).expect("reference module");
    assert_eq!(translated.len(), reference.len());
    let container = rbx_bytecode::v14::Container::parse(&translated).expect("parses translated");
    let mut differences = Vec::new();
    for (offset, (ours, theirs)) in translated.iter().zip(&reference).enumerate() {
        if ours == theirs {
            continue;
        }
        let mut capture = false;
        for function in 0..container.functions().len() {
            let (start, count) = container.function_code(function).expect("locates code");
            if offset >= start && offset < start + count * 4 {
                let instruction = (offset - start) / 4;
                let field = (offset - start) % 4;
                let word = u32::from_le_bytes(
                    translated[start + instruction * 4..start + instruction * 4 + 4]
                        .try_into()
                        .expect("word"),
                );
                let op = word & 0xff;
                let a = (word >> 8) & 0xff;
                capture = field == 3 && op == 70 && a == 1;
                break;
            }
        }
        assert!(
            capture && *ours == 0xff && *theirs == 0x00,
            "unexpected difference at byte {offset}: ours 0x{ours:02x}, reference 0x{theirs:02x}"
        );
        differences.push(offset);
    }
    assert!(
        !differences.is_empty(),
        "the module is expected to contain reference captures"
    );
    eprintln!(
        "{} differences, all the unused C byte of a REF capture",
        differences.len()
    );
}
