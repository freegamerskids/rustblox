//! The Luau bytecode version 14 container as Roblox ships it.
//!
//! A compiled `Source` is the eight-byte signature from the crate root followed
//! by one of these containers and a 24-byte digest. The container is a normal
//! Luau 14 serialized chunk ([`Luau bytecode format`]) except that every
//! instruction's opcode byte is multiplied by 227 modulo 256. Operands,
//! auxiliary words and every other field are untouched.
//!
//! [`Luau bytecode format`]: https://github.com/luau-lang/luau/blob/master/Common/include/Luau/Bytecode.h

use crate::Error;

/// The only bytecode version this crate translates.
pub const VERSION: u8 = 14;

/// The only type-encoding version this crate translates.
pub const TYPE_VERSION: u8 = 3;

/// The highest opcode value defined by Luau 14.
pub const MAX_OPCODE: u8 = 94;

/// Decodes one stored opcode byte.
///
/// The stored byte is `op * 227 mod 256`; 203 is the multiplicative inverse of
/// 227 modulo 256. Returns the plain Luau opcode.
#[must_use]
pub const fn decode_opcode(stored: u8) -> u8 {
    stored.wrapping_mul(203)
}

/// Encodes one plain Luau opcode byte the way the official compiler stores it.
///
/// This is the inverse of [`decode_opcode`]; it exists for round-trip tests and
/// for producing test vectors, not for runtime translation.
#[must_use]
pub const fn encode_opcode(op: u8) -> u8 {
    op.wrapping_mul(227)
}

/// Returns whether `op` is followed by an auxiliary 32-bit word.
///
/// This mirrors Luau's `getOpLength`: an instruction is either one or two
/// words, and only the opcode decides which. `FASTCALL` (68) is deliberately
/// not here: it carries its skip offset in `C` and is followed directly by the
/// `GETIMPORT`/`MOVE`/`GETUPVAL` it may jump over, not by an auxiliary word.
/// Treating it as two words desynchronizes the walk and leaves the next
/// instruction's opcode encoded.
#[must_use]
pub const fn takes_aux(op: u8) -> bool {
    matches!(
        op,
        7 | 8
            | 12
            | 15
            | 16
            | 20
            | 27..=32
            | 53
            | 55
            | 58
            | 60
            | 66
            | 74
            | 75
            | 77..=80
            | 83..=88
            | 90
            | 91
            | 93
            | 94
    )
}

/// Returns the byte offset and instruction count of a function's code array.
///
/// `function` is one function blob from a [`Container`]. The result is the
/// offset of the first instruction word and the number of words.
///
/// # Errors
///
/// Returns [`Error::Truncated`] if the blob ends before the code array, or
/// [`Error::VarIntOverflow`] if its counts do not fit memory.
pub fn locate_code(function: &[u8]) -> Result<(usize, usize), Error> {
    let mut reader = Reader::new(function);
    // maxstacksize, numparams, numupvalues, isvararg, flags
    reader.skip(5, "function header")?;
    let type_info = reader.varint()?;
    reader.skip_len(type_info, "type information")?;
    let count = reader.varint()?;
    let bytes = count.checked_mul(4).ok_or(Error::VarIntOverflow)?;
    let bytes = usize::try_from(bytes).map_err(|_| Error::VarIntOverflow)?;
    let offset = reader.pos;
    reader.skip(bytes, "function code")?;
    let count = usize::try_from(count).map_err(|_| Error::VarIntOverflow)?;
    Ok((offset, count))
}

/// The highest builtin function id defined by Luau 14 (`LBF_...`).
const MAX_BUILTIN: u8 = 101;

/// A parsed stock function prototype, as far as verification needs it.
struct ProtoLayout {
    maxstack: u8,
    numparams: u8,
    numupvalues: u8,
    code_offset: usize,
    code_count: usize,
    constant_tags: Vec<u8>,
    closure_constants: Vec<u32>,
    protos: Vec<u32>,
}

/// Verifies a stock Luau 14 chunk's structure without executing it.
///
/// The chunk starts at its version byte (a [`Container`] body, without the
/// compiled-source signature and trailer). Verification walks every function:
/// the instruction stream must be framed correctly, every register, constant,
/// upvalue and child-prototype index must be in range, and every jump must
/// land on an instruction boundary. It is what keeps a translated chunk from
/// reaching a VM that does not bounds-check these fields.
///
/// # Errors
///
/// Returns a typed [`Error`] naming the function and instruction that failed.
pub fn verify(chunk: &[u8]) -> Result<(), Error> {
    Container::parse(chunk)?.verify()
}

fn verify_functions(functions: &[&[u8]], strings: usize) -> Result<(), Error> {
    let mut layouts = Vec::with_capacity(functions.len());
    for (index, function) in functions.iter().enumerate() {
        layouts.push(proto_layout(function, index, functions.len(), strings)?);
    }
    for (index, function) in functions.iter().enumerate() {
        verify_proto(function, index, &layouts)?;
    }
    Ok(())
}

fn proto_layout(
    function: &[u8],
    index: usize,
    functions: usize,
    strings: usize,
) -> Result<ProtoLayout, Error> {
    let mut reader = Reader::new(function);
    let maxstack = reader.u8("maxstacksize")?;
    let numparams = reader.u8("numparams")?;
    let numupvalues = reader.u8("numupvalues")?;
    reader.u8("isvararg")?;
    let flags = reader.u8("flags")?;
    let type_info = reader.varint()?;
    reader.skip_len(type_info, "type information")?;
    let code_count = reader.varint()?;
    let code_count = usize::try_from(code_count).map_err(|_| Error::VarIntOverflow)?;
    let code_bytes = code_count.checked_mul(4).ok_or(Error::VarIntOverflow)?;
    let code_offset = reader.pos;
    reader.skip(code_bytes, "function code")?;

    let constant_count = reader.varint()?;
    let constant_count = usize::try_from(constant_count).map_err(|_| Error::VarIntOverflow)?;
    let mut constant_tags = Vec::with_capacity(constant_count);
    let mut closure_constants = vec![u32::MAX; constant_count];
    for closure_constant in closure_constants.iter_mut().take(constant_count) {
        let tag = reader.u8("constant tag")?;
        match tag {
            0 => {}
            1 => reader.skip(1, "boolean constant")?,
            2 => reader.skip(8, "number constant")?,
            3 => {
                let name = reader.varint()?;
                // String ids are 1-based; 0 means NULL and is not a valid
                // string constant.
                if name == 0 || name > strings as u64 {
                    return Err(Error::FunctionDataOutOfRange {
                        function: index,
                        field: "string constant",
                        value: u32::try_from(name).unwrap_or(u32::MAX),
                        limit: u32::try_from(strings).unwrap_or(u32::MAX),
                    });
                }
            }
            4 => reader.skip(4, "import constant")?,
            5 | 8 => {
                let count = reader.varint()?;
                let count = usize::try_from(count).map_err(|_| Error::VarIntOverflow)?;
                for _ in 0..count {
                    let key = reader.varint()?;
                    check_data_index(index, "table key constant", key, constant_count)?;
                    if tag == 8 {
                        let value = reader.u32("table constant value")?;
                        if value <= i32::MAX as u32 {
                            check_data_index(
                                index,
                                "table value constant",
                                u64::from(value),
                                constant_count,
                            )?;
                        }
                    }
                }
            }
            6 => {
                let fid = reader.varint()?;
                let fid = check_data_index(index, "closure constant", fid, functions)?;
                *closure_constant = fid as u32;
            }
            7 => reader.skip(16, "vector constant")?,
            9 => {
                return Err(Error::MalformedFunction {
                    function: index,
                    reason: "integer constants are not supported by Luau 14",
                });
            }
            10 => {
                let class_name = reader.varint()?;
                check_data_index(index, "class name constant", class_name, constant_count)?;
                let private_instance = reader.u8("class shape")?;
                let private_static = reader.u8("class shape")?;
                let properties = reader.varint()?;
                let methods = reader.varint()?;
                if properties < u64::from(private_instance) || methods < u64::from(private_static) {
                    return Err(Error::MalformedFunction {
                        function: index,
                        reason: "class shape has more private members than members",
                    });
                }
                let names = (properties - u64::from(private_instance))
                    + (methods - u64::from(private_static));
                let names = usize::try_from(names).map_err(|_| Error::VarIntOverflow)?;
                for _ in 0..names {
                    let member = reader.varint()?;
                    check_data_index(index, "class member constant", member, constant_count)?;
                }
            }
            11 => reader.skip(32, "vector constant")?,
            _ => {
                return Err(Error::MalformedFunction {
                    function: index,
                    reason: "unknown constant tag",
                });
            }
        }
        constant_tags.push(tag);
    }

    let proto_count = reader.varint()?;
    let proto_count = usize::try_from(proto_count).map_err(|_| Error::VarIntOverflow)?;
    let mut protos = Vec::with_capacity(proto_count);
    for _ in 0..proto_count {
        let fid = reader.varint()?;
        let fid = check_data_index(index, "child proto", fid, functions)?;
        protos.push(fid as u32);
    }

    // The stock loader reads the rest of the prototype without bounds checks,
    // so a debug name or feedback slot that refers past its table is a crash,
    // not a load error.
    reader.varint()?; // linedefined
    let debug_name = reader.varint()?;
    check_string_index(index, "debug name", debug_name, strings)?;
    if reader.u8("line information flag")? != 0 {
        if code_count == 0 {
            return Err(Error::MalformedFunction {
                function: index,
                reason: "line information without code",
            });
        }
        let gap = reader.u8("line information gap")?;
        if gap >= 32 {
            return Err(Error::MalformedFunction {
                function: index,
                reason: "line information gap is too large",
            });
        }
        reader.skip(code_count, "line information")?;
        let intervals = ((code_count - 1) >> gap) + 1;
        let bytes = intervals.checked_mul(4).ok_or(Error::VarIntOverflow)?;
        reader.skip(bytes, "line information")?;
    }
    if reader.u8("debug information flag")? != 0 {
        let locals = reader.varint()?;
        let locals = usize::try_from(locals).map_err(|_| Error::VarIntOverflow)?;
        for _ in 0..locals {
            let name = reader.varint()?;
            check_string_index(index, "local name", name, strings)?;
            let start = reader.varint()?;
            let end = reader.varint()?;
            if start > end || end > code_count as u64 {
                return Err(Error::MalformedFunction {
                    function: index,
                    reason: "local variable range is outside the function code",
                });
            }
            if reader.u8("local register")? >= maxstack {
                return Err(Error::MalformedFunction {
                    function: index,
                    reason: "local variable register is outside maxstacksize",
                });
            }
        }
        let upvalues = reader.varint()?;
        if upvalues != u64::from(numupvalues) {
            return Err(Error::MalformedFunction {
                function: index,
                reason: "debug upvalue count does not match numupvalues",
            });
        }
        for _ in 0..upvalues {
            let name = reader.varint()?;
            check_string_index(index, "upvalue name", name, strings)?;
        }
    }
    let feedback = reader.varint()?;
    let feedback = usize::try_from(feedback).map_err(|_| Error::VarIntOverflow)?;
    for _ in 0..feedback {
        match reader.u8("feedback slot")? {
            // LFT_CALLTARGET and LFT_CONSTRUCT each carry one varint payload.
            0 | 1 => {
                reader.varint()?;
            }
            _ => {
                return Err(Error::MalformedFunction {
                    function: index,
                    reason: "unknown feedback slot kind",
                });
            }
        }
    }
    // LPF_INLINABLE adds a serialized u64 cost after the feedback slots.
    if flags & (1 << 3) != 0 {
        reader.varint()?;
    }

    Ok(ProtoLayout {
        maxstack,
        numparams,
        numupvalues,
        code_offset,
        code_count,
        constant_tags,
        closure_constants,
        protos,
    })
}

fn check_data_index(
    function: usize,
    field: &'static str,
    value: u64,
    limit: usize,
) -> Result<usize, Error> {
    let converted = usize::try_from(value).map_err(|_| Error::VarIntOverflow)?;
    if converted >= limit {
        return Err(Error::FunctionDataOutOfRange {
            function,
            field,
            value: u32::try_from(value).unwrap_or(u32::MAX),
            limit: u32::try_from(limit).unwrap_or(u32::MAX),
        });
    }
    Ok(converted)
}

/// Checks a 1-based string-table id; 0 means NULL and is allowed for debug
/// names.
fn check_string_index(
    function: usize,
    field: &'static str,
    value: u64,
    strings: usize,
) -> Result<(), Error> {
    if value > strings as u64 {
        return Err(Error::FunctionDataOutOfRange {
            function,
            field,
            value: u32::try_from(value).unwrap_or(u32::MAX),
            limit: u32::try_from(strings).unwrap_or(u32::MAX),
        });
    }
    Ok(())
}

fn instruction_word(
    function: &[u8],
    layout: &ProtoLayout,
    instruction: usize,
) -> Result<u32, Error> {
    read_u32(function, layout.code_offset + instruction * 4)
}

fn check_register(
    layout: &ProtoLayout,
    function: usize,
    instruction: usize,
    field: &'static str,
    value: u32,
) -> Result<(), Error> {
    if value < u32::from(layout.maxstack) {
        Ok(())
    } else {
        Err(Error::OperandOutOfRange {
            function,
            instruction,
            field,
            value,
            limit: u32::from(layout.maxstack),
        })
    }
}

fn check_constant(
    layout: &ProtoLayout,
    function: usize,
    instruction: usize,
    field: &'static str,
    value: u32,
) -> Result<(), Error> {
    let limit = u32::try_from(layout.constant_tags.len()).unwrap_or(u32::MAX);
    if value < limit {
        Ok(())
    } else {
        Err(Error::OperandOutOfRange {
            function,
            instruction,
            field,
            value,
            limit,
        })
    }
}

fn check_upvalue(
    layout: &ProtoLayout,
    function: usize,
    instruction: usize,
    value: u32,
) -> Result<(), Error> {
    if value < u32::from(layout.numupvalues) {
        Ok(())
    } else {
        Err(Error::OperandOutOfRange {
            function,
            instruction,
            field: "upvalue",
            value,
            limit: u32::from(layout.numupvalues),
        })
    }
}

fn check_jump(
    function: usize,
    instruction: usize,
    target: i64,
    boundaries: &[bool],
) -> Result<(), Error> {
    let valid = usize::try_from(target)
        .ok()
        .and_then(|target| boundaries.get(target))
        .is_some_and(|boundary| *boundary);
    if valid {
        Ok(())
    } else {
        Err(Error::JumpOutOfRange {
            function,
            instruction,
            target,
            instructions: boundaries.len(),
        })
    }
}

fn check_fastcall_target(
    function: &[u8],
    layout: &ProtoLayout,
    function_index: usize,
    instruction: usize,
    skip: u32,
    boundaries: &[bool],
) -> Result<(), Error> {
    // Every fast-call form reserves `C` as the distance from the word after
    // the instruction (including its auxiliary word, if any) to the CALL.
    let target = i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + i64::from(skip);
    check_jump(function_index, instruction, target, boundaries)?;
    let target = usize::try_from(target).unwrap_or(usize::MAX);
    if instruction_word(function, layout, target)? & 0xff != 21 {
        return Err(Error::MalformedFunction {
            function: function_index,
            reason: "fastcall does not target CALL",
        });
    }
    Ok(())
}

fn verify_proto(function: &[u8], index: usize, layouts: &[ProtoLayout]) -> Result<(), Error> {
    let layout = &layouts[index];
    let count = layout.code_count;

    let mut boundaries = vec![false; count];
    let mut instruction = 0;
    while instruction < count {
        boundaries[instruction] = true;
        let op = (instruction_word(function, layout, instruction)? & 0xff) as u8;
        if op > MAX_OPCODE {
            return Err(Error::UnknownOpcode {
                byte: op,
                instruction,
                function: index,
            });
        }
        let step = if takes_aux(op) { 2 } else { 1 };
        if instruction + step > count {
            return Err(Error::MissingAuxiliary {
                opcode: op,
                instruction,
                function: index,
            });
        }
        instruction += step;
    }

    instruction = 0;
    while instruction < count {
        let word = instruction_word(function, layout, instruction)?;
        let op = (word & 0xff) as u8;
        let step = if takes_aux(op) { 2 } else { 1 };
        let aux = if step == 2 {
            instruction_word(function, layout, instruction + 1)?
        } else {
            0
        };
        match op {
            19 | 64 => {
                let captures = verify_closure(
                    function,
                    layout,
                    index,
                    instruction,
                    op,
                    word,
                    step,
                    layouts,
                    count,
                )?;
                instruction += step + captures;
                continue;
            }
            70 => {
                return Err(Error::MalformedFunction {
                    function: index,
                    reason: "CAPTURE outside a closure",
                });
            }
            _ => verify_instruction(
                function,
                layout,
                index,
                instruction,
                op,
                word,
                aux,
                &boundaries,
            )?,
        }
        instruction += step;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn verify_closure(
    function: &[u8],
    layout: &ProtoLayout,
    function_index: usize,
    instruction: usize,
    op: u8,
    word: u32,
    step: usize,
    layouts: &[ProtoLayout],
    count: usize,
) -> Result<usize, Error> {
    let a = (word >> 8) & 0xff;
    check_register(layout, function_index, instruction, "A", a)?;
    let d = usize::from((word >> 16) as u16);
    let child = if op == 19 {
        *layout.protos.get(d).ok_or(Error::OperandOutOfRange {
            function: function_index,
            instruction,
            field: "child proto",
            value: d as u32,
            limit: layout.protos.len() as u32,
        })?
    } else {
        let fid = *layout
            .closure_constants
            .get(d)
            .ok_or(Error::OperandOutOfRange {
                function: function_index,
                instruction,
                field: "closure constant",
                value: d as u32,
                limit: layout.closure_constants.len() as u32,
            })?;
        if fid == u32::MAX {
            return Err(Error::MalformedFunction {
                function: function_index,
                reason: "DUPCLOSURE constant is not a closure",
            });
        }
        fid
    };
    let captures = usize::from(layouts[child as usize].numupvalues);
    for offset in 0..captures {
        let capture = instruction + step + offset;
        if capture >= count {
            return Err(Error::MalformedFunction {
                function: function_index,
                reason: "closure capture sequence is truncated",
            });
        }
        let cword = instruction_word(function, layout, capture)?;
        if cword & 0xff != 70 {
            return Err(Error::MalformedFunction {
                function: function_index,
                reason: "closure is not followed by CAPTURE",
            });
        }
        // LCT_VAL=0 and LCT_REF=1 capture a register; LCT_UPVAL=2 captures
        // one of the current function's upvalues. (Roblox's compiler marks
        // VAL captures with C=0 and REF captures with C=0xFF; the VM ignores
        // C either way.)
        let ca = (cword >> 8) & 0xff;
        let cb = (cword >> 16) & 0xff;
        match ca {
            0 => check_register(layout, function_index, capture, "B", cb)?,
            1 => {
                if op == 64 {
                    return Err(Error::MalformedFunction {
                        function: function_index,
                        reason: "DUPCLOSURE captures by reference",
                    });
                }
                check_register(layout, function_index, capture, "B", cb)?;
            }
            2 => check_upvalue(layout, function_index, capture, cb)?,
            _ => {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "unknown capture type",
                });
            }
        }
    }
    Ok(captures)
}

#[allow(clippy::too_many_arguments)]
fn verify_instruction(
    function: &[u8],
    layout: &ProtoLayout,
    function_index: usize,
    instruction: usize,
    op: u8,
    word: u32,
    aux: u32,
    boundaries: &[bool],
) -> Result<(), Error> {
    let a = (word >> 8) & 0xff;
    let b = (word >> 16) & 0xff;
    let c = (word >> 24) & 0xff;
    let d = word >> 16;
    let d_signed = i64::from((word >> 16) as u16 as i16);
    let e_signed = i64::from((((word >> 8) & 0x00ff_ffff) as i32) << 8 >> 8);
    match op {
        // NOP, BREAK, NATIVECALL, COVERAGE
        0 | 1 | 62 | 69 => {}
        // LOADNIL
        2 => check_register(layout, function_index, instruction, "A", a)?,
        // LOADB: A register, C jump offset
        3 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + i64::from(c),
                boundaries,
            )?;
        }
        // LOADN, LOADK
        4 => check_register(layout, function_index, instruction, "A", a)?,
        5 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_constant(layout, function_index, instruction, "D", d)?;
        }
        // MOVE
        6 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
        }
        // GETGLOBAL, SETGLOBAL
        7 | 8 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_constant(layout, function_index, instruction, "AUX", aux)?;
        }
        // GETUPVAL, SETUPVAL
        9 | 10 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_upvalue(layout, function_index, instruction, b)?;
        }
        // CLOSEUPVALS
        11 => check_register(layout, function_index, instruction, "A", a)?,
        // GETIMPORT: D constant, AUX import path of 1..3 constant indices
        12 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_constant(layout, function_index, instruction, "D", d)?;
            if layout.constant_tags[d as usize] != 4 {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "GETIMPORT does not reference an import constant",
                });
            }
            let path = (aux >> 30) as usize;
            if !(1..=3).contains(&path) {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "GETIMPORT has an invalid import path length",
                });
            }
            for index in 0..path {
                let constant = (aux >> (20 - index * 10)) & 1023;
                check_constant(layout, function_index, instruction, "AUX", constant)?;
            }
        }
        // GETTABLE, SETTABLE
        13 | 14 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "C", c)?;
        }
        // GETTABLEKS, SETTABLEKS
        15 | 16 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_constant(layout, function_index, instruction, "AUX", aux)?;
        }
        // GETTABLEN, SETTABLEN
        17 | 18 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
        }
        // NAMECALL
        20 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_constant(layout, function_index, instruction, "AUX", aux)?;
        }
        // CALL
        21 => {
            check_register(layout, function_index, instruction, "A", a)?;
            if b > 0 {
                check_register(layout, function_index, instruction, "B", a + b - 1)?;
            }
            if c > 1 {
                check_register(layout, function_index, instruction, "C", a + c - 2)?;
            }
        }
        // RETURN
        22 => {
            if b > 1 {
                check_register(layout, function_index, instruction, "A+B", a + b - 2)?;
            }
        }
        // JUMP, JUMPBACK
        23 | 24 => check_jump(
            function_index,
            instruction,
            i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
            boundaries,
        )?,
        // JUMPIF, JUMPIFNOT
        25 | 26 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // JUMPIFEQ, JUMPIFLE, JUMPIFLT, JUMPIFNOTEQ, JUMPIFNOTLE, JUMPIFNOTLT
        27..=32 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "AUX", aux)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // ADD, SUB, MUL, DIV, MOD, POW
        33..=38 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "C", c)?;
        }
        // ADDK, SUBK, MULK, DIVK, MODK, POWK
        39..=44 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_constant(layout, function_index, instruction, "C", c)?;
        }
        // AND, OR
        45 | 46 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "C", c)?;
        }
        // ANDK, ORK
        47 | 48 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_constant(layout, function_index, instruction, "C", c)?;
        }
        // CONCAT
        49 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "C", c)?;
            if b > c {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "CONCAT starts after it ends",
                });
            }
        }
        // NOT, MINUS, LENGTH
        50..=52 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
        }
        // NEWTABLE
        53 => check_register(layout, function_index, instruction, "A", a)?,
        // DUPTABLE
        54 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_constant(layout, function_index, instruction, "D", d)?;
            if !matches!(layout.constant_tags[d as usize], 5 | 8) {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "DUPTABLE does not reference a table constant",
                });
            }
        }
        // SETLIST
        55 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            if c > 1 {
                check_register(layout, function_index, instruction, "B+C", b + c - 2)?;
            }
        }
        // FORNPREP, FORNLOOP: [limit, step, index], the loop variable is the
        // index register
        56 | 57 => {
            check_register(layout, function_index, instruction, "A+2", a + 2)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // FORGLOOP
        58 => {
            let variables = aux & 0xff;
            if variables == 0 {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "FORGLOOP has no variables",
                });
            }
            check_register(
                layout,
                function_index,
                instruction,
                "A+2+variables",
                a + 2 + variables,
            )?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // FORGPREP_INEXT, FORGPREP_NEXT
        59 | 61 => {
            check_register(layout, function_index, instruction, "A+2", a + 2)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // FASTCALL3
        60 => {
            check_register(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "AUX", aux & 0xff)?;
            check_register(
                layout,
                function_index,
                instruction,
                "AUX",
                (aux >> 8) & 0xff,
            )?;
            check_fastcall_target(function, layout, function_index, instruction, c, boundaries)?;
        }
        // GETVARARGS
        63 => {
            check_register(layout, function_index, instruction, "A", a)?;
            if b > 1 {
                check_register(layout, function_index, instruction, "A+B", a + b - 2)?;
            }
        }
        // PREPVARARGS
        65 => {
            if a > u32::from(layout.numparams) {
                return Err(Error::OperandOutOfRange {
                    function: function_index,
                    instruction,
                    field: "PREPVARARGS",
                    value: a,
                    limit: u32::from(layout.numparams),
                });
            }
        }
        // LOADKX
        66 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_constant(layout, function_index, instruction, "AUX", aux)?;
        }
        // JUMPX
        67 => check_jump(
            function_index,
            instruction,
            i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + e_signed,
            boundaries,
        )?,
        // FASTCALL
        68 => {
            if a > u32::from(MAX_BUILTIN) {
                return Err(Error::OperandOutOfRange {
                    function: function_index,
                    instruction,
                    field: "builtin",
                    value: a,
                    limit: u32::from(MAX_BUILTIN) + 1,
                });
            }
            check_fastcall_target(function, layout, function_index, instruction, c, boundaries)?;
            let next = instruction + 1;
            if next >= boundaries.len() || !boundaries[next] {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "FASTCALL is not followed by an instruction",
                });
            }
            let next_op = instruction_word(function, layout, next)? & 0xff;
            if !matches!(next_op, 6 | 9 | 12) {
                return Err(Error::MalformedFunction {
                    function: function_index,
                    reason: "FASTCALL is not followed by GETIMPORT, MOVE or GETUPVAL",
                });
            }
        }
        // SUBRK, DIVRK: B is the constant, C the source register
        71 | 72 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_constant(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "C", c)?;
        }
        // FASTCALL1
        73 => {
            if a > u32::from(MAX_BUILTIN) {
                return Err(Error::OperandOutOfRange {
                    function: function_index,
                    instruction,
                    field: "builtin",
                    value: a,
                    limit: u32::from(MAX_BUILTIN) + 1,
                });
            }
            check_register(layout, function_index, instruction, "B", b)?;
            check_fastcall_target(function, layout, function_index, instruction, c, boundaries)?;
        }
        // FASTCALL2
        74 => {
            check_register(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "AUX", aux & 0xff)?;
            check_fastcall_target(function, layout, function_index, instruction, c, boundaries)?;
        }
        // FASTCALL2K
        75 => {
            check_register(layout, function_index, instruction, "B", b)?;
            check_constant(layout, function_index, instruction, "AUX", aux)?;
            check_fastcall_target(function, layout, function_index, instruction, c, boundaries)?;
        }
        // FORGPREP
        76 => {
            check_register(layout, function_index, instruction, "A+2", a + 2)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // JUMPXEQKNIL, JUMPXEQKB
        77 | 78 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // JUMPXEQKN, JUMPXEQKS
        79 | 80 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_constant(
                layout,
                function_index,
                instruction,
                "AUX",
                aux & 0x00ff_ffff,
            )?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // IDIV
        81 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_register(layout, function_index, instruction, "C", c)?;
        }
        // IDIVK
        82 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_constant(layout, function_index, instruction, "C", c)?;
        }
        // GETUDATAKS, SETUDATAKS, NAMECALLUDATA
        83..=85 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_constant(layout, function_index, instruction, "AUX", aux & 0xffff)?;
        }
        // NEWCLASSMEMBER
        86 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "C", c)?;
        }
        // CALLFB
        87 => {
            check_register(layout, function_index, instruction, "A", a)?;
            if b > 0 {
                check_register(layout, function_index, instruction, "B", a + b - 1)?;
            }
            if c > 1 {
                check_register(layout, function_index, instruction, "C", a + c - 2)?;
            }
        }
        // CMPPROTO
        88 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_jump(
                function_index,
                instruction,
                i64::try_from(instruction).unwrap_or(i64::MAX) + 1 + d_signed,
                boundaries,
            )?;
        }
        // FASTPCALL
        89 => {
            if a > 1 {
                return Err(Error::OperandOutOfRange {
                    function: function_index,
                    instruction,
                    field: "protected function",
                    value: a,
                    limit: 2,
                });
            }
            check_fastcall_target(function, layout, function_index, instruction, c, boundaries)?;
        }
        // NEWCLASS
        90 => {
            check_register(layout, function_index, instruction, "A", a)?;
            if b != 0xff {
                check_register(layout, function_index, instruction, "B", b)?;
            }
            check_constant(layout, function_index, instruction, "AUX", aux)?;
        }
        // CONSTRUCT
        91 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
        }
        // FINCONSTRUCT
        92 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_fastcall_target(function, layout, function_index, instruction, c, boundaries)?;
        }
        // GETPRIVATEFIELD, SETPRIVATEFIELD
        93 | 94 => {
            check_register(layout, function_index, instruction, "A", a)?;
            check_register(layout, function_index, instruction, "B", b)?;
            check_upvalue(layout, function_index, instruction, c)?;
        }
        _ => {
            return Err(Error::UnknownOpcode {
                byte: op,
                instruction,
                function: function_index,
            });
        }
    }
    Ok(())
}

/// One parsed Luau 14 compiled-source container.
///
/// Parsing validates the version fields, the string table, the userdata type
/// mapping and the function framing. It deliberately does not parse constants
/// or debug data: translation only needs the function blobs.
#[derive(Debug, Clone)]
pub struct Container<'a> {
    bytes: &'a [u8],
    version: u8,
    type_version: u8,
    strings: Vec<&'a [u8]>,
    userdata: Vec<(u8, u32)>,
    functions: Vec<&'a [u8]>,
    function_offsets: Vec<usize>,
    main: u32,
    header_end: usize,
    end: usize,
}

impl<'a> Container<'a> {
    /// Parses a container that starts at its version byte, without the
    /// compiled-source signature and without the trailing digest.
    ///
    /// # Errors
    ///
    /// Returns an error if the version is not 14, the type version is not 3, a
    /// count or length runs past the input, or framing is otherwise invalid.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes);
        let version = reader.u8("bytecode version")?;
        if version != VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let type_version = reader.u8("type-encoding version")?;
        if type_version != TYPE_VERSION {
            return Err(Error::UnsupportedTypeVersion(type_version));
        }

        let string_count = reader.varint()?;
        reader.check_count(string_count, "string table")?;
        let mut strings =
            Vec::with_capacity(usize::try_from(string_count).map_err(|_| Error::VarIntOverflow)?);
        for _ in 0..string_count {
            let length = reader.varint()?;
            strings.push(reader.slice(length, "string table entry")?);
        }

        let mut userdata = Vec::new();
        loop {
            let index = reader.u8("userdata type mapping")?;
            if index == 0 {
                break;
            }
            let name = reader.varint()?;
            let name = u32::try_from(name).map_err(|_| Error::VarIntOverflow)?;
            userdata.push((index, name));
        }

        let header_end = reader.pos;
        let function_count = reader.varint()?;
        reader.check_count(function_count, "function table")?;
        let mut functions =
            Vec::with_capacity(usize::try_from(function_count).map_err(|_| Error::VarIntOverflow)?);
        let mut function_offsets = Vec::with_capacity(functions.capacity());
        for _ in 0..function_count {
            let length = reader.varint()?;
            function_offsets.push(reader.pos);
            functions.push(reader.slice(length, "function")?);
        }
        let main = reader.varint()?;
        let main = u32::try_from(main).map_err(|_| Error::VarIntOverflow)?;
        let main_index = usize::try_from(main).map_err(|_| Error::VarIntOverflow)?;
        if main_index >= functions.len() {
            return Err(Error::MainFunctionOutOfRange {
                main,
                functions: functions.len(),
            });
        }
        let end = reader.pos;

        Ok(Self {
            bytes,
            version,
            type_version,
            strings,
            userdata,
            functions,
            function_offsets,
            main,
            header_end,
            end,
        })
    }

    /// The bytecode version (always 14).
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// The type-encoding version (always 3).
    #[must_use]
    pub const fn type_version(&self) -> u8 {
        self.type_version
    }

    /// The chunk's string table.
    #[must_use]
    pub fn strings(&self) -> &[&'a [u8]] {
        &self.strings
    }

    /// The userdata type mapping entries: `(type index, string-table name)`.
    #[must_use]
    pub fn userdata(&self) -> &[(u8, u32)] {
        &self.userdata
    }

    /// The function blobs in serialization order.
    #[must_use]
    pub fn functions(&self) -> &[&'a [u8]] {
        &self.functions
    }

    /// The index of the main function.
    #[must_use]
    pub const fn main(&self) -> u32 {
        self.main
    }

    /// The absolute byte offset and instruction count of a function's code.
    ///
    /// The offset indexes into the container bytes, not into the function
    /// blob. This is mainly useful for diagnostics and tests that need to
    /// inspect or corrupt one instruction.
    ///
    /// # Errors
    ///
    /// Returns [`Error::FunctionOutOfRange`] if `index` names no function, and
    /// the same framing errors as [`locate_code`].
    pub fn function_code(&self, index: usize) -> Result<(usize, usize), Error> {
        let function = *self.functions.get(index).ok_or(Error::FunctionOutOfRange {
            index,
            functions: self.functions.len(),
        })?;
        let offset = self.function_offsets[index];
        let (relative, count) = locate_code(function)?;
        Ok((offset + relative, count))
    }

    /// The bytes after the main-function index.
    ///
    /// In every measured 0.750 content pack this is exactly 24 bytes; a stock
    /// Luau chunk has none.
    #[must_use]
    pub fn trailer(&self) -> &'a [u8] {
        &self.bytes[self.end..]
    }

    /// Translates this container into a stock Luau 14 chunk.
    ///
    /// Opcode bytes are decoded in place and the trailer is dropped. All other
    /// bytes, including string table ordering, constants, debug data and
    /// auxiliary words, are preserved exactly.
    ///
    /// # Errors
    ///
    /// Returns an error if a function blob is malformed, an auxiliary word is
    /// missing, or an opcode byte does not decode to a known opcode.
    pub fn translate(&self) -> Result<Vec<u8>, Error> {
        self.rewrite(Direction::Decode)
    }

    /// Encodes a stock Luau 14 chunk the way the official compiler stores it.
    ///
    /// This is the inverse of [`Container::translate`]. It exists so the
    /// translation can be tested against a stock compiler without storing any
    /// Roblox bytes, and for producing test vectors.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Container::translate`], and rejects an
    /// instruction byte above [`MAX_OPCODE`].
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.rewrite(Direction::Encode)
    }

    /// Verifies this container as stock Luau 14 bytecode.
    ///
    /// Every function's instruction stream and operand tables are checked; see
    /// [`verify`]. Translation runs this automatically, so a translated chunk
    /// that reaches a host has already passed it.
    ///
    /// # Errors
    ///
    /// Returns the first structural problem found.
    pub fn verify(&self) -> Result<(), Error> {
        verify_functions(&self.functions, self.strings.len())
    }

    fn rewrite(&self, direction: Direction) -> Result<Vec<u8>, Error> {
        let mut patched = Vec::with_capacity(self.functions.len());
        for (index, function) in self.functions.iter().enumerate() {
            patched.push(rewrite_function(function, index, direction)?);
        }

        // A decoded chunk is about to be handed to a VM that does not
        // bounds-check registers, constants, prototypes or jumps, so it must
        // be structurally sound before it leaves this crate.
        if matches!(direction, Direction::Decode) {
            let functions: Vec<&[u8]> = patched.iter().map(Vec::as_slice).collect();
            verify_functions(&functions, self.strings.len())?;
        }

        let mut out = Vec::with_capacity(self.bytes.len());
        out.extend_from_slice(&self.bytes[..self.header_end]);
        write_varint(&mut out, self.functions.len() as u64);
        for function in &patched {
            write_varint(&mut out, function.len() as u64);
            out.extend_from_slice(function);
        }
        write_varint(&mut out, u64::from(self.main));
        Ok(out)
    }
}

/// Translates a container that starts at its version byte.
///
/// Shorthand for [`Container::parse`] followed by [`Container::translate`].
///
/// # Errors
///
/// See [`Container::parse`] and [`Container::translate`].
pub fn translate(chunk: &[u8]) -> Result<Vec<u8>, Error> {
    Container::parse(chunk)?.translate()
}

/// Encodes a stock chunk as the official compiler stores it.
///
/// Shorthand for [`Container::parse`] followed by [`Container::encode`].
///
/// # Errors
///
/// See [`Container::parse`] and [`Container::encode`].
pub fn encode(chunk: &[u8]) -> Result<Vec<u8>, Error> {
    Container::parse(chunk)?.encode()
}

#[derive(Debug, Clone, Copy)]
enum Direction {
    Decode,
    Encode,
}

fn rewrite_function(
    function: &[u8],
    function_index: usize,
    direction: Direction,
) -> Result<Vec<u8>, Error> {
    let (offset, count) = locate_code(function)?;
    let mut out = function.to_vec();
    let mut instruction = 0;
    while instruction < count {
        let word_offset = offset + instruction * 4;
        let word = read_u32(&out, word_offset)?;
        let stored = (word & 0xff) as u8;
        let op = match direction {
            Direction::Decode => {
                let op = decode_opcode(stored);
                if op > MAX_OPCODE {
                    return Err(Error::UnknownOpcode {
                        byte: stored,
                        instruction,
                        function: function_index,
                    });
                }
                op
            }
            Direction::Encode => {
                if stored > MAX_OPCODE {
                    return Err(Error::UnknownOpcode {
                        byte: stored,
                        instruction,
                        function: function_index,
                    });
                }
                stored
            }
        };
        let replacement = match direction {
            Direction::Decode => op,
            Direction::Encode => encode_opcode(op),
        };
        let rewritten = (word & 0xffff_ff00) | u32::from(replacement);
        out[word_offset..word_offset + 4].copy_from_slice(&rewritten.to_le_bytes());

        let step = if takes_aux(op) { 2 } else { 1 };
        if instruction + step > count {
            return Err(Error::MissingAuxiliary {
                opcode: op,
                instruction,
                function: function_index,
            });
        }
        instruction += step;
    }
    Ok(out)
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    let end = offset.checked_add(4).ok_or(Error::VarIntOverflow)?;
    let slice = bytes
        .get(offset..end)
        .ok_or(Error::Truncated("instruction"))?;
    let mut word = [0u8; 4];
    word.copy_from_slice(slice);
    Ok(u32::from_le_bytes(word))
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn u8(&mut self, field: &'static str) -> Result<u8, Error> {
        let byte = *self.bytes.get(self.pos).ok_or(Error::Truncated(field))?;
        self.pos += 1;
        Ok(byte)
    }

    fn u32(&mut self, field: &'static str) -> Result<u32, Error> {
        let end = self.pos.checked_add(4).ok_or(Error::VarIntOverflow)?;
        let bytes = self
            .bytes
            .get(self.pos..end)
            .ok_or(Error::Truncated(field))?;
        let mut word = [0u8; 4];
        word.copy_from_slice(bytes);
        self.pos = end;
        Ok(u32::from_le_bytes(word))
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = self.u8("variable-length integer")?;
            if shift >= 64 {
                return Err(Error::VarIntOverflow);
            }
            let payload = u64::from(byte & 0x7f);
            if shift == 63 && payload > 1 {
                return Err(Error::VarIntOverflow);
            }
            value |= payload << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift = shift.checked_add(7).ok_or(Error::VarIntOverflow)?;
        }
    }

    fn skip(&mut self, length: usize, field: &'static str) -> Result<(), Error> {
        let end = self.pos.checked_add(length).ok_or(Error::VarIntOverflow)?;
        if end > self.bytes.len() {
            return Err(Error::Truncated(field));
        }
        self.pos = end;
        Ok(())
    }

    fn skip_len(&mut self, length: u64, field: &'static str) -> Result<(), Error> {
        let length = usize::try_from(length).map_err(|_| Error::VarIntOverflow)?;
        self.skip(length, field)
    }

    fn slice(&mut self, length: u64, field: &'static str) -> Result<&'a [u8], Error> {
        let remaining = self.bytes.len() - self.pos;
        let length_usize = usize::try_from(length).map_err(|_| Error::VarIntOverflow)?;
        // Report an out-of-range length before trying to form a slice.
        if length_usize > remaining {
            return Err(Error::LengthOutOfRange {
                field,
                declared: length,
                remaining,
            });
        }
        let end = self.pos + length_usize;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn check_count(&self, count: u64, field: &'static str) -> Result<(), Error> {
        let remaining = self.bytes.len() - self.pos;
        // Every entry needs at least one byte, so a larger count cannot fit.
        if count > remaining as u64 {
            return Err(Error::LengthOutOfRange {
                field,
                declared: count,
                remaining,
            });
        }
        Ok(())
    }
}
