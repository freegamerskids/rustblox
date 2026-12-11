//! Roblox compiled-source chunks and their translation to stock Luau bytecode.
//!
//! The official client ships the Lua for its app shell and core scripts as
//! *compiled sources*: an eight-byte signature, a Luau serialized chunk whose
//! instruction opcodes are re-encoded, and a 24-byte trailer. Stock Luau cannot
//! load those instruction bytes directly; this crate recovers a chunk the
//! vendored Luau VM accepts.
//!
//! The layout and the opcode transform are documented in
//! `docs/spec/luau-bytecode-v14.md`. Only the opcode byte of each instruction is
//! transformed: operands, auxiliary words, the string table, constants and
//! debug information are standard Luau version 14 data, so the translated chunk
//! executes unchanged on the stock VM.
//!
//! ```
//! use rbx_bytecode::{is_compiled_source, to_loadable};
//!
//! fn load(bytes: &[u8]) -> Option<Vec<u8>> {
//!     if is_compiled_source(bytes) {
//!         Some(to_loadable(bytes).expect("compiled source"))
//!     } else {
//!         None
//!     }
//! }
//! ```
//!
//! Translation never guesses: malformed input is rejected with an [`Error`],
//! and an instruction byte that does not decode to a known Luau 14 opcode is an
//! error rather than being copied through.

pub mod cache;
mod error;
pub mod v14;

pub use cache::{CACHE_FILE_NAME, CachedTranslation, TRANSLATOR_VERSION, TranslationCache};
pub use error::Error;

/// The eight bytes that precede a compiled `Source` value.
pub const SIGNATURE: [u8; 8] = [0x52, 0x7a, 0x10, 0x4a, 0x5b, 0x32, 0x09, 0xe0];

/// Returns whether `bytes` starts with [`SIGNATURE`].
#[must_use]
pub fn is_compiled_source(bytes: &[u8]) -> bool {
    bytes.starts_with(&SIGNATURE)
}

/// Converts a compiled `Source` value into bytes `mlua` can load as binary bytecode.
///
/// This is the host-facing entry point: it is [`translate_source`] under a name
/// that states the contract. A `Source` that is text, not compiled, is not
/// converted here; check [`is_compiled_source`] first and load text as text.
///
/// # Errors
///
/// Returns the same errors as [`translate_source`].
pub fn to_loadable(source: &[u8]) -> Result<Vec<u8>, Error> {
    translate_source(source)
}

/// Translates a compiled `Source` value into a stock Luau chunk.
///
/// `source` must start with [`SIGNATURE`]; the returned bytes are the Luau 14
/// serialized chunk with decoded opcodes. The trailing 24-byte trailer is
/// dropped, since it is not part of the Luau container and the VM does not use
/// it. [`to_loadable`] is the same operation under the host-facing name.
///
/// # Errors
///
/// Returns an error if the signature is absent, the chunk is truncated or uses
/// another version, or an instruction byte does not decode to a known opcode.
pub fn translate_source(source: &[u8]) -> Result<Vec<u8>, Error> {
    let Some(chunk) = source.strip_prefix(SIGNATURE.as_slice()) else {
        return Err(Error::NotCompiledSource);
    };
    v14::translate(chunk)
}
