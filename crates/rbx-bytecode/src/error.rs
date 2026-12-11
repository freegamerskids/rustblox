//! Errors produced while parsing or translating a compiled-source chunk.

use std::error::Error as StdError;
use std::fmt;

/// A failure while parsing or translating a Roblox compiled-source chunk.
///
/// Malformed input is always reported; the parser never panics and never
/// reinterprets bytes it does not understand.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The value does not begin with the compiled-source signature.
    NotCompiledSource,
    /// The input ended in the middle of a field, string, or function blob.
    Truncated(&'static str),
    /// A variable-length integer does not fit the parser's counters.
    VarIntOverflow,
    /// The bytecode version is not the supported version 14.
    UnsupportedVersion(u8),
    /// The type-encoding version is not the supported version 3.
    UnsupportedTypeVersion(u8),
    /// A declared length or count is larger than the remaining input.
    LengthOutOfRange {
        /// The field that declared the length.
        field: &'static str,
        /// The declared length.
        declared: u64,
        /// The bytes left in the input.
        remaining: usize,
    },
    /// A function index is out of range.
    FunctionOutOfRange {
        /// The requested index.
        index: usize,
        /// The number of functions in the chunk.
        functions: usize,
    },
    /// The main-function index does not name a function in the chunk.
    MainFunctionOutOfRange {
        /// The declared index.
        main: u32,
        /// The number of functions in the chunk.
        functions: usize,
    },
    /// An instruction byte does not name a known Luau 14 opcode.
    UnknownOpcode {
        /// The byte as stored.
        byte: u8,
        /// The zero-based instruction index within the function.
        instruction: usize,
        /// The zero-based function index within the chunk.
        function: usize,
    },
    /// An instruction that requires an auxiliary word is the last word in its
    /// function.
    MissingAuxiliary {
        /// The decoded opcode.
        opcode: u8,
        /// The zero-based instruction index within the function.
        instruction: usize,
        /// The zero-based function index within the chunk.
        function: usize,
    },
    /// A function's serialized structure is malformed beyond a simple
    /// truncation.
    MalformedFunction {
        /// The zero-based function index within the chunk.
        function: usize,
        /// What is wrong with the function.
        reason: &'static str,
    },
    /// A field outside the instruction stream refers past its table.
    FunctionDataOutOfRange {
        /// The zero-based function index within the chunk.
        function: usize,
        /// The field that holds the reference.
        field: &'static str,
        /// The referenced index.
        value: u32,
        /// The number of entries in the referenced table.
        limit: u32,
    },
    /// An instruction operand refers past the function's registers, constants,
    /// upvalues or child prototypes.
    OperandOutOfRange {
        /// The zero-based function index within the chunk.
        function: usize,
        /// The zero-based instruction index within the function.
        instruction: usize,
        /// The operand field (`A`, `B`, `C`, `D`, `AUX`, or a name).
        field: &'static str,
        /// The referenced index.
        value: u32,
        /// The number of entries in the referenced table.
        limit: u32,
    },
    /// A jump target is outside the instruction stream or splits an
    /// instruction or auxiliary word.
    JumpOutOfRange {
        /// The zero-based function index within the chunk.
        function: usize,
        /// The zero-based instruction index within the function.
        instruction: usize,
        /// The computed target index, in instruction words.
        target: i64,
        /// The number of instruction words in the function.
        instructions: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotCompiledSource => write!(f, "not a compiled source"),
            Self::Truncated(field) => write!(f, "truncated {field}"),
            Self::VarIntOverflow => write!(f, "variable-length integer overflow"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported Luau bytecode version {version}")
            }
            Self::UnsupportedTypeVersion(version) => {
                write!(f, "unsupported Luau type-encoding version {version}")
            }
            Self::LengthOutOfRange {
                field,
                declared,
                remaining,
            } => write!(
                f,
                "{field} declares {declared} bytes but only {remaining} remain"
            ),
            Self::FunctionOutOfRange { index, functions } => write!(
                f,
                "function index {index} is out of range for {functions} functions"
            ),
            Self::MainFunctionOutOfRange { main, functions } => write!(
                f,
                "main function index {main} is out of range for {functions} functions"
            ),
            Self::UnknownOpcode {
                byte,
                instruction,
                function,
            } => write!(
                f,
                "instruction byte 0x{byte:02x} at instruction {instruction} of function {function} is not a Luau 14 opcode"
            ),
            Self::MissingAuxiliary {
                opcode,
                instruction,
                function,
            } => write!(
                f,
                "opcode {opcode} at instruction {instruction} of function {function} is missing its auxiliary word"
            ),
            Self::MalformedFunction { function, reason } => {
                write!(f, "function {function} is malformed: {reason}")
            }
            Self::FunctionDataOutOfRange {
                function,
                field,
                value,
                limit,
            } => write!(
                f,
                "{field} {value} of function {function} is out of range for {limit} entries"
            ),
            Self::OperandOutOfRange {
                function,
                instruction,
                field,
                value,
                limit,
            } => write!(
                f,
                "operand {field} {value} at instruction {instruction} of function {function} is out of range for {limit}"
            ),
            Self::JumpOutOfRange {
                function,
                instruction,
                target,
                instructions,
            } => write!(
                f,
                "jump at instruction {instruction} of function {function} targets {target}, outside the {instructions} instruction words or between them"
            ),
        }
    }
}

impl StdError for Error {}
