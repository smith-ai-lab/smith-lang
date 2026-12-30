//! Zero-dependency WebAssembly binary decoder and structural validator.
//!
//! Decodes core WebAssembly 1.0 modules plus the sign-extension,
//! non-trapping float-to-int saturating truncation, and bulk-memory
//! proposals. Every input error returns `Err(DecodeError)` and never panics.

use std::collections::HashSet;
use std::fmt;

/// Magic header for a core WebAssembly binary module (`\0asm`).
pub const WASM_MAGIC: [u8; 4] = [0x00, 0x61, 0x73, 0x6D];

/// Binary format version 1 for core WebAssembly modules.
pub const WASM_VERSION: [u8; 4] = [0x01, 0x00, 0x00, 0x00];

/// Maximum number of 64 KiB pages allowed in a 32-bit WebAssembly memory.
const MAX_MEMORY_PAGES: u32 = 65_536;

/// Error returned when decoding or validating a WebAssembly binary fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    /// Byte offset in the input slice where the error occurred (0 for
    /// module-level validation errors).
    pub offset: usize,
    /// Human-readable description of the error.
    pub message: String,
}

impl DecodeError {
    pub fn new(offset: usize, message: impl Into<String>) -> Self {
        Self {
            offset,
            message: message.into(),
        }
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "wasm decode error at byte {}: {}",
            self.offset, self.message
        )
    }
}

impl std::error::Error for DecodeError {}

/// WebAssembly value type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValType {
    I32,
    I64,
    F32,
    F64,
    FuncRef,
    ExternRef,
}

/// WebAssembly reference type (used by tables, elements, and `ref.null`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefType {
    FuncRef,
    ExternRef,
}

/// Function signature in the Type section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuncType {
    pub params: Vec<ValType>,
    pub results: Vec<ValType>,
}

/// Resizable limits for tables and linear memories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub min: u32,
    pub max: Option<u32>,
}

/// Table type (element reference type and size limits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableType {
    pub elem_type: RefType,
    pub limits: Limits,
}

/// Global variable type (value type and mutability).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlobalType {
    pub val_type: ValType,
    pub mutable: bool,
}

/// Descriptor of an imported entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportDesc {
    Func(u32),
    Table(TableType),
    Memory(Limits),
    Global(GlobalType),
}

/// Entry in the Import section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub module: String,
    pub name: String,
    pub desc: ImportDesc,
}

/// Global variable definition in the Global section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Global {
    pub ty: GlobalType,
    pub init: Vec<Instr>,
}

/// Kind of an exported entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    Func,
    Table,
    Memory,
    Global,
}

/// Entry in the Export section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    pub name: String,
    pub kind: ExportKind,
    pub index: u32,
}

/// Element segment mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElemMode {
    Active { table_idx: u32, offset: Vec<Instr> },
    Passive,
    Declarative,
}

/// Element segment payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElemItems {
    FuncIndices(Vec<u32>),
    Exprs(Vec<Vec<Instr>>),
}

/// Entry in the Element section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElemSegment {
    pub elem_type: RefType,
    pub mode: ElemMode,
    pub items: ElemItems,
}

/// Run-length encoded local variable declaration in a function body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDecl {
    pub count: u32,
    pub val_type: ValType,
}

/// Decoded function body in the Code section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuncBody {
    pub locals: Vec<LocalDecl>,
    pub body: Vec<Instr>,
}

/// Data segment mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataMode {
    Active { mem_idx: u32, offset: Vec<Instr> },
    Passive,
}

/// Entry in the Data section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataSegment {
    pub mode: DataMode,
    pub bytes: Vec<u8>,
}

/// Custom section (`id == 0`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomSection {
    pub name: String,
    pub data: Vec<u8>,
}

/// Block result type for `block`, `loop`, and `if`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockType {
    Empty,
    ValType(ValType),
    TypeIdx(u32),
}

/// Memory immediate (`align` as log2 alignment, `offset` in bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemArg {
    pub align: u32,
    pub offset: u32,
}

/// Decoded WebAssembly instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Instr {
    // Control instructions
    Unreachable,
    Nop,
    Block(BlockType),
    Loop(BlockType),
    If(BlockType),
    Else,
    End,
    Br(u32),
    BrIf(u32),
    BrTable { targets: Vec<u32>, default: u32 },
    Return,
    Call(u32),
    CallIndirect { type_idx: u32, table_idx: u32 },

    // Parametric instructions
    Drop,
    Select,
    SelectTyped(Vec<ValType>),

    // Variable instructions
    LocalGet(u32),
    LocalSet(u32),
    LocalTee(u32),
    GlobalGet(u32),
    GlobalSet(u32),

    // Table instructions
    TableGet(u32),
    TableSet(u32),

    // Memory load/store instructions
    I32Load(MemArg),
    I64Load(MemArg),
    F32Load(MemArg),
    F64Load(MemArg),
    I32Load8S(MemArg),
    I32Load8U(MemArg),
    I32Load16S(MemArg),
    I32Load16U(MemArg),
    I64Load8S(MemArg),
    I64Load8U(MemArg),
    I64Load16S(MemArg),
    I64Load16U(MemArg),
    I64Load32S(MemArg),
    I64Load32U(MemArg),
    I32Store(MemArg),
    I64Store(MemArg),
    F32Store(MemArg),
    F64Store(MemArg),
    I32Store8(MemArg),
    I32Store16(MemArg),
    I64Store8(MemArg),
    I64Store16(MemArg),
    I64Store32(MemArg),
    MemorySize(u32),
    MemoryGrow(u32),

    // Constants (floats stored as raw IEEE-754 bits to preserve NaN payloads)
    I32Const(i32),
    I64Const(i64),
    F32Const(u32),
    F64Const(u64),

    // Numeric comparisons
    I32Eqz,
    I32Eq,
    I32Ne,
    I32LtS,
    I32LtU,
    I32GtS,
    I32GtU,
    I32LeS,
    I32LeU,
    I32GeS,
    I32GeU,
    I64Eqz,
    I64Eq,
    I64Ne,
    I64LtS,
    I64LtU,
    I64GtS,
    I64GtU,
    I64LeS,
    I64LeU,
    I64GeS,
    I64GeU,
    F32Eq,
    F32Ne,
    F32Lt,
    F32Gt,
    F32Le,
    F32Ge,
    F64Eq,
    F64Ne,
    F64Lt,
    F64Gt,
    F64Le,
    F64Ge,

    // i32 arithmetic & bitwise
    I32Clz,
    I32Ctz,
    I32Popcnt,
    I32Add,
    I32Sub,
    I32Mul,
    I32DivS,
    I32DivU,
    I32RemS,
    I32RemU,
    I32And,
    I32Or,
    I32Xor,
    I32Shl,
    I32ShrS,
    I32ShrU,
    I32Rotl,
    I32Rotr,

    // i64 arithmetic & bitwise
    I64Clz,
    I64Ctz,
    I64Popcnt,
    I64Add,
    I64Sub,
    I64Mul,
    I64DivS,
    I64DivU,
    I64RemS,
    I64RemU,
    I64And,
    I64Or,
    I64Xor,
    I64Shl,
    I64ShrS,
    I64ShrU,
    I64Rotl,
    I64Rotr,

    // f32 arithmetic
    F32Abs,
    F32Neg,
    F32Ceil,
    F32Floor,
    F32Trunc,
    F32Nearest,
    F32Sqrt,
    F32Add,
    F32Sub,
    F32Mul,
    F32Div,
    F32Min,
    F32Max,
    F32Copysign,

    // f64 arithmetic
    F64Abs,
    F64Neg,
    F64Ceil,
    F64Floor,
    F64Trunc,
    F64Nearest,
    F64Sqrt,
    F64Add,
    F64Sub,
    F64Mul,
    F64Div,
    F64Min,
    F64Max,
    F64Copysign,

    // Conversions and reinterpretations
    I32WrapI64,
    I32TruncF32S,
    I32TruncF32U,
    I32TruncF64S,
    I32TruncF64U,
    I64ExtendI32S,
    I64ExtendI32U,
    I64TruncF32S,
    I64TruncF32U,
    I64TruncF64S,
    I64TruncF64U,
    F32ConvertI32S,
    F32ConvertI32U,
    F32ConvertI64S,
    F32ConvertI64U,
    F32DemoteF64,
    F64ConvertI32S,
    F64ConvertI32U,
    F64ConvertI64S,
    F64ConvertI64U,
    F64PromoteF32,
    I32ReinterpretF32,
    I64ReinterpretF64,
    F32ReinterpretI32,
    F64ReinterpretI64,

    // Sign-extension instructions (0xC0..=0xC4)
    I32Extend8S,
    I32Extend16S,
    I64Extend8S,
    I64Extend16S,
    I64Extend32S,

    // Reference instructions (0xD0..=0xD2)
    RefNull(RefType),
    RefIsNull,
    RefFunc(u32),

    // 0xFC saturating float-to-int truncations
    I32TruncSatF32S,
    I32TruncSatF32U,
    I32TruncSatF64S,
    I32TruncSatF64U,
    I64TruncSatF32S,
    I64TruncSatF32U,
    I64TruncSatF64S,
    I64TruncSatF64U,

    // 0xFC bulk-memory and table instructions
    MemoryInit { data_idx: u32, mem_idx: u32 },
    DataDrop(u32),
    MemoryCopy { dst_mem: u32, src_mem: u32 },
    MemoryFill(u32),
    TableInit { elem_idx: u32, table_idx: u32 },
    ElemDrop(u32),
    TableCopy { dst_table: u32, src_table: u32 },
    TableGrow(u32),
    TableSize(u32),
    TableFill(u32),
}

/// Decoded core WebAssembly module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WasmModule {
    pub types: Vec<FuncType>,
    pub imports: Vec<Import>,
    pub functions: Vec<u32>,
    pub tables: Vec<TableType>,
    pub memories: Vec<Limits>,
    pub globals: Vec<Global>,
    pub exports: Vec<Export>,
    pub start: Option<u32>,
    pub elements: Vec<ElemSegment>,
    pub data_count: Option<u32>,
    pub codes: Vec<FuncBody>,
    pub data: Vec<DataSegment>,
    pub custom_sections: Vec<CustomSection>,
}

/// Bounds-checked binary cursor over a byte slice.
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    base_offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], base_offset: usize) -> Self {
        Self {
            bytes,
            pos: 0,
            base_offset,
        }
    }

    fn offset(&self) -> usize {
        self.base_offset + self.pos
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn err(&self, message: impl Into<String>) -> DecodeError {
        DecodeError::new(self.offset(), message)
    }

    fn read_byte(&mut self) -> Result<u8, DecodeError> {
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(self.err("unexpected end of input"));
        };
        self.pos += 1;
        Ok(b)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| self.err("length overflow"))?;
        if end > self.bytes.len() {
            return Err(self.err(format!(
                "unexpected end of input: needed {len} bytes, only {} remaining",
                self.remaining()
            )));
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn sub_reader(&mut self, len: usize) -> Result<Reader<'a>, DecodeError> {
        let start = self.offset();
        let slice = self.read_bytes(len)?;
        Ok(Reader::new(slice, start))
    }

    fn read_u32_leb(&mut self) -> Result<u32, DecodeError> {
        let mut result: u32 = 0;
        let mut shift: u32 = 0;
        for i in 0..5 {
            let byte = self.read_byte()?;
            if i == 4 {
                if byte & 0x80 != 0 {
                    return Err(self.err("u32 LEB128 exceeds 5 bytes"));
                }
                if byte & 0xF0 != 0 {
                    return Err(self.err("u32 LEB128 overflows 32 bits"));
                }
            }
            result |= u32::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(self.err("u32 LEB128 exceeds 5 bytes"))
    }

    #[allow(dead_code)]
    fn read_u64_leb(&mut self) -> Result<u64, DecodeError> {
        let mut result: u64 = 0;
        let mut shift: u32 = 0;
        for i in 0..10 {
            let byte = self.read_byte()?;
            if i == 9 {
                if byte & 0x80 != 0 {
                    return Err(self.err("u64 LEB128 exceeds 10 bytes"));
                }
                if byte & 0xFE != 0 {
                    return Err(self.err("u64 LEB128 overflows 64 bits"));
                }
            }
            result |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(self.err("u64 LEB128 exceeds 10 bytes"))
    }

    fn read_i32_leb(&mut self) -> Result<i32, DecodeError> {
        let mut result: u32 = 0;
        let mut shift: u32 = 0;
        for i in 0..5 {
            let byte = self.read_byte()?;
            if i == 4 {
                if byte & 0x80 != 0 {
                    return Err(self.err("i32 LEB128 exceeds 5 bytes"));
                }
                let sign_bit = byte & 0x08;
                let upper = byte & 0x70;
                if (sign_bit == 0 && upper != 0) || (sign_bit != 0 && upper != 0x70) {
                    return Err(self.err("i32 LEB128 overflows 32 bits"));
                }
            }
            result |= u32::from(byte & 0x7F) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 32 && (byte & 0x40) != 0 {
                    result |= !0u32 << shift;
                }
                return Ok(result as i32);
            }
        }
        Err(self.err("i32 LEB128 exceeds 5 bytes"))
    }

    fn read_i64_leb(&mut self) -> Result<i64, DecodeError> {
        let mut result: u64 = 0;
        let mut shift: u32 = 0;
        for i in 0..10 {
            let byte = self.read_byte()?;
            if i == 9 {
                if byte & 0x80 != 0 {
                    return Err(self.err("i64 LEB128 exceeds 10 bytes"));
                }
                if byte != 0x00 && byte != 0x7F {
                    return Err(self.err("i64 LEB128 overflows 64 bits"));
                }
            }
            result |= u64::from(byte & 0x7F) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 64 && (byte & 0x40) != 0 {
                    result |= !0u64 << shift;
                }
                return Ok(result as i64);
            }
        }
        Err(self.err("i64 LEB128 exceeds 10 bytes"))
    }

    fn read_s33_leb(&mut self) -> Result<i64, DecodeError> {
        let mut result: i64 = 0;
        let mut shift: u32 = 0;
        for i in 0..5 {
            let byte = self.read_byte()?;
            if i == 4 {
                if byte & 0x80 != 0 {
                    return Err(self.err("s33 LEB128 exceeds 5 bytes"));
                }
                let sign_bit = byte & 0x10;
                let upper = byte & 0x60;
                if (sign_bit == 0 && upper != 0) || (sign_bit != 0 && upper != 0x60) {
                    return Err(self.err("s33 LEB128 overflows 33 bits"));
                }
            }
            result |= i64::from(byte & 0x7F) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 64 && (byte & 0x40) != 0 {
                    result |= !0i64 << shift;
                }
                return Ok(result);
            }
        }
        Err(self.err("s33 LEB128 exceeds 5 bytes"))
    }

    fn read_u32_le(&mut self) -> Result<u32, DecodeError> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64_le(&mut self) -> Result<u64, DecodeError> {
        let bytes = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn read_name(&mut self) -> Result<String, DecodeError> {
        let start = self.offset();
        let len = self.read_u32_leb()? as usize;
        let bytes = self.read_bytes(len)?;
        let text = std::str::from_utf8(bytes)
            .map_err(|_| DecodeError::new(start, "invalid UTF-8 in name"))?;
        Ok(text.to_string())
    }

    fn read_val_type(&mut self) -> Result<ValType, DecodeError> {
        let at = self.offset();
        match self.read_byte()? {
            0x7F => Ok(ValType::I32),
            0x7E => Ok(ValType::I64),
            0x7D => Ok(ValType::F32),
            0x7C => Ok(ValType::F64),
            0x70 => Ok(ValType::FuncRef),
            0x6F => Ok(ValType::ExternRef),
            other => Err(DecodeError::new(
                at,
                format!("unknown value type byte 0x{other:02X}"),
            )),
        }
    }

    fn read_ref_type(&mut self) -> Result<RefType, DecodeError> {
        let at = self.offset();
        match self.read_byte()? {
            0x70 => Ok(RefType::FuncRef),
            0x6F => Ok(RefType::ExternRef),
            other => Err(DecodeError::new(
                at,
                format!("unknown reference type byte 0x{other:02X}"),
            )),
        }
    }

    fn read_limits(&mut self) -> Result<Limits, DecodeError> {
        let at = self.offset();
        let flags = self.read_byte()?;
        match flags {
            0x00 => {
                let min = self.read_u32_leb()?;
                Ok(Limits { min, max: None })
            }
            0x01 => {
                let min = self.read_u32_leb()?;
                let max = self.read_u32_leb()?;
                if max < min {
                    return Err(DecodeError::new(
                        at,
                        format!("limits max ({max}) is less than min ({min})"),
                    ));
                }
                Ok(Limits {
                    min,
                    max: Some(max),
                })
            }
            other => Err(DecodeError::new(
                at,
                format!("invalid limits flag byte 0x{other:02X}"),
            )),
        }
    }

    fn read_table_type(&mut self) -> Result<TableType, DecodeError> {
        let elem_type = self.read_ref_type()?;
        let limits = self.read_limits()?;
        Ok(TableType { elem_type, limits })
    }

    fn read_global_type(&mut self) -> Result<GlobalType, DecodeError> {
        let val_type = self.read_val_type()?;
        let at = self.offset();
        let mutable = match self.read_byte()? {
            0x00 => false,
            0x01 => true,
            other => {
                return Err(DecodeError::new(
                    at,
                    format!("invalid global mutability byte 0x{other:02X}"),
                ));
            }
        };
        Ok(GlobalType { val_type, mutable })
    }

    fn read_block_type(&mut self) -> Result<BlockType, DecodeError> {
        let at = self.offset();
        let Some(&first) = self.bytes.get(self.pos) else {
            return Err(self.err("unexpected end of input reading block type"));
        };
        match first {
            0x40 => {
                self.pos += 1;
                Ok(BlockType::Empty)
            }
            0x7F => {
                self.pos += 1;
                Ok(BlockType::ValType(ValType::I32))
            }
            0x7E => {
                self.pos += 1;
                Ok(BlockType::ValType(ValType::I64))
            }
            0x7D => {
                self.pos += 1;
                Ok(BlockType::ValType(ValType::F32))
            }
            0x7C => {
                self.pos += 1;
                Ok(BlockType::ValType(ValType::F64))
            }
            0x70 => {
                self.pos += 1;
                Ok(BlockType::ValType(ValType::FuncRef))
            }
            0x6F => {
                self.pos += 1;
                Ok(BlockType::ValType(ValType::ExternRef))
            }
            _ => {
                let idx = self.read_s33_leb()?;
                if idx < 0 {
                    return Err(DecodeError::new(
                        at,
                        format!("invalid negative block type index {idx}"),
                    ));
                }
                let idx = u32::try_from(idx).map_err(|_| {
                    DecodeError::new(at, format!("block type index {idx} exceeds u32"))
                })?;
                Ok(BlockType::TypeIdx(idx))
            }
        }
    }

    fn read_mem_arg(&mut self) -> Result<MemArg, DecodeError> {
        let align = self.read_u32_leb()?;
        let offset = self.read_u32_leb()?;
        Ok(MemArg { align, offset })
    }

    fn read_zero_byte(&mut self, context: &str) -> Result<u32, DecodeError> {
        let at = self.offset();
        let b = self.read_byte()?;
        if b != 0x00 {
            return Err(DecodeError::new(
                at,
                format!("expected 0x00 reserved byte for {context}, got 0x{b:02X}"),
            ));
        }
        Ok(0)
    }

    fn read_expr(&mut self) -> Result<Vec<Instr>, DecodeError> {
        let mut instrs = Vec::new();
        let mut depth: usize = 0;
        loop {
            let instr = self.read_instr()?;
            match instr {
                Instr::Block(_) | Instr::Loop(_) | Instr::If(_) => {
                    depth += 1;
                    instrs.push(instr);
                }
                Instr::End => {
                    instrs.push(Instr::End);
                    if depth == 0 {
                        return Ok(instrs);
                    }
                    depth -= 1;
                }
                other => instrs.push(other),
            }
        }
    }

    fn read_instr(&mut self) -> Result<Instr, DecodeError> {
        let at = self.offset();
        let op = self.read_byte()?;
        match op {
            // Control
            0x00 => Ok(Instr::Unreachable),
            0x01 => Ok(Instr::Nop),
            0x02 => Ok(Instr::Block(self.read_block_type()?)),
            0x03 => Ok(Instr::Loop(self.read_block_type()?)),
            0x04 => Ok(Instr::If(self.read_block_type()?)),
            0x05 => Ok(Instr::Else),
            0x0B => Ok(Instr::End),
            0x0C => Ok(Instr::Br(self.read_u32_leb()?)),
            0x0D => Ok(Instr::BrIf(self.read_u32_leb()?)),
            0x0E => {
                let count = self.read_u32_leb()? as usize;
                let mut targets = Vec::with_capacity(count.min(self.remaining()));
                for _ in 0..count {
                    targets.push(self.read_u32_leb()?);
                }
                let default = self.read_u32_leb()?;
                Ok(Instr::BrTable { targets, default })
            }
            0x0F => Ok(Instr::Return),
            0x10 => Ok(Instr::Call(self.read_u32_leb()?)),
            0x11 => {
                let type_idx = self.read_u32_leb()?;
                let table_idx = self.read_u32_leb()?;
                Ok(Instr::CallIndirect {
                    type_idx,
                    table_idx,
                })
            }

            // Parametric
            0x1A => Ok(Instr::Drop),
            0x1B => Ok(Instr::Select),
            0x1C => {
                let count = self.read_u32_leb()? as usize;
                let mut types = Vec::with_capacity(count.min(self.remaining()));
                for _ in 0..count {
                    types.push(self.read_val_type()?);
                }
                Ok(Instr::SelectTyped(types))
            }

            // Variable
            0x20 => Ok(Instr::LocalGet(self.read_u32_leb()?)),
            0x21 => Ok(Instr::LocalSet(self.read_u32_leb()?)),
            0x22 => Ok(Instr::LocalTee(self.read_u32_leb()?)),
            0x23 => Ok(Instr::GlobalGet(self.read_u32_leb()?)),
            0x24 => Ok(Instr::GlobalSet(self.read_u32_leb()?)),

            // Table
            0x25 => Ok(Instr::TableGet(self.read_u32_leb()?)),
            0x26 => Ok(Instr::TableSet(self.read_u32_leb()?)),

            // Memory
            0x28 => Ok(Instr::I32Load(self.read_mem_arg()?)),
            0x29 => Ok(Instr::I64Load(self.read_mem_arg()?)),
            0x2A => Ok(Instr::F32Load(self.read_mem_arg()?)),
            0x2B => Ok(Instr::F64Load(self.read_mem_arg()?)),
            0x2C => Ok(Instr::I32Load8S(self.read_mem_arg()?)),
            0x2D => Ok(Instr::I32Load8U(self.read_mem_arg()?)),
            0x2E => Ok(Instr::I32Load16S(self.read_mem_arg()?)),
            0x2F => Ok(Instr::I32Load16U(self.read_mem_arg()?)),
            0x30 => Ok(Instr::I64Load8S(self.read_mem_arg()?)),
            0x31 => Ok(Instr::I64Load8U(self.read_mem_arg()?)),
            0x32 => Ok(Instr::I64Load16S(self.read_mem_arg()?)),
            0x33 => Ok(Instr::I64Load16U(self.read_mem_arg()?)),
            0x34 => Ok(Instr::I64Load32S(self.read_mem_arg()?)),
            0x35 => Ok(Instr::I64Load32U(self.read_mem_arg()?)),
            0x36 => Ok(Instr::I32Store(self.read_mem_arg()?)),
            0x37 => Ok(Instr::I64Store(self.read_mem_arg()?)),
            0x38 => Ok(Instr::F32Store(self.read_mem_arg()?)),
            0x39 => Ok(Instr::F64Store(self.read_mem_arg()?)),
            0x3A => Ok(Instr::I32Store8(self.read_mem_arg()?)),
            0x3B => Ok(Instr::I32Store16(self.read_mem_arg()?)),
            0x3C => Ok(Instr::I64Store8(self.read_mem_arg()?)),
            0x3D => Ok(Instr::I64Store16(self.read_mem_arg()?)),
            0x3E => Ok(Instr::I64Store32(self.read_mem_arg()?)),
            0x3F => Ok(Instr::MemorySize(self.read_zero_byte("memory.size")?)),
            0x40 => Ok(Instr::MemoryGrow(self.read_zero_byte("memory.grow")?)),

            // Constants
            0x41 => Ok(Instr::I32Const(self.read_i32_leb()?)),
            0x42 => Ok(Instr::I64Const(self.read_i64_leb()?)),
            0x43 => Ok(Instr::F32Const(self.read_u32_le()?)),
            0x44 => Ok(Instr::F64Const(self.read_u64_le()?)),

            // Numeric comparisons
            0x45 => Ok(Instr::I32Eqz),
            0x46 => Ok(Instr::I32Eq),
            0x47 => Ok(Instr::I32Ne),
            0x48 => Ok(Instr::I32LtS),
            0x49 => Ok(Instr::I32LtU),
            0x4A => Ok(Instr::I32GtS),
            0x4B => Ok(Instr::I32GtU),
            0x4C => Ok(Instr::I32LeS),
            0x4D => Ok(Instr::I32LeU),
            0x4E => Ok(Instr::I32GeS),
            0x4F => Ok(Instr::I32GeU),
            0x50 => Ok(Instr::I64Eqz),
            0x51 => Ok(Instr::I64Eq),
            0x52 => Ok(Instr::I64Ne),
            0x53 => Ok(Instr::I64LtS),
            0x54 => Ok(Instr::I64LtU),
            0x55 => Ok(Instr::I64GtS),
            0x56 => Ok(Instr::I64GtU),
            0x57 => Ok(Instr::I64LeS),
            0x58 => Ok(Instr::I64LeU),
            0x59 => Ok(Instr::I64GeS),
            0x5A => Ok(Instr::I64GeU),
            0x5B => Ok(Instr::F32Eq),
            0x5C => Ok(Instr::F32Ne),
            0x5D => Ok(Instr::F32Lt),
            0x5E => Ok(Instr::F32Gt),
            0x5F => Ok(Instr::F32Le),
            0x60 => Ok(Instr::F32Ge),
            0x61 => Ok(Instr::F64Eq),
            0x62 => Ok(Instr::F64Ne),
            0x63 => Ok(Instr::F64Lt),
            0x64 => Ok(Instr::F64Gt),
            0x65 => Ok(Instr::F64Le),
            0x66 => Ok(Instr::F64Ge),

            // i32 arithmetic & bitwise
            0x67 => Ok(Instr::I32Clz),
            0x68 => Ok(Instr::I32Ctz),
            0x69 => Ok(Instr::I32Popcnt),
            0x6A => Ok(Instr::I32Add),
            0x6B => Ok(Instr::I32Sub),
            0x6C => Ok(Instr::I32Mul),
            0x6D => Ok(Instr::I32DivS),
            0x6E => Ok(Instr::I32DivU),
            0x6F => Ok(Instr::I32RemS),
            0x70 => Ok(Instr::I32RemU),
            0x71 => Ok(Instr::I32And),
            0x72 => Ok(Instr::I32Or),
            0x73 => Ok(Instr::I32Xor),
            0x74 => Ok(Instr::I32Shl),
            0x75 => Ok(Instr::I32ShrS),
            0x76 => Ok(Instr::I32ShrU),
            0x77 => Ok(Instr::I32Rotl),
            0x78 => Ok(Instr::I32Rotr),

            // i64 arithmetic & bitwise
            0x79 => Ok(Instr::I64Clz),
            0x7A => Ok(Instr::I64Ctz),
            0x7B => Ok(Instr::I64Popcnt),
            0x7C => Ok(Instr::I64Add),
            0x7D => Ok(Instr::I64Sub),
            0x7E => Ok(Instr::I64Mul),
            0x7F => Ok(Instr::I64DivS),
            0x80 => Ok(Instr::I64DivU),
            0x81 => Ok(Instr::I64RemS),
            0x82 => Ok(Instr::I64RemU),
            0x83 => Ok(Instr::I64And),
            0x84 => Ok(Instr::I64Or),
            0x85 => Ok(Instr::I64Xor),
            0x86 => Ok(Instr::I64Shl),
            0x87 => Ok(Instr::I64ShrS),
            0x88 => Ok(Instr::I64ShrU),
            0x89 => Ok(Instr::I64Rotl),
            0x8A => Ok(Instr::I64Rotr),

            // f32 arithmetic
            0x8B => Ok(Instr::F32Abs),
            0x8C => Ok(Instr::F32Neg),
            0x8D => Ok(Instr::F32Ceil),
            0x8E => Ok(Instr::F32Floor),
            0x8F => Ok(Instr::F32Trunc),
            0x90 => Ok(Instr::F32Nearest),
            0x91 => Ok(Instr::F32Sqrt),
            0x92 => Ok(Instr::F32Add),
            0x93 => Ok(Instr::F32Sub),
            0x94 => Ok(Instr::F32Mul),
            0x95 => Ok(Instr::F32Div),
            0x96 => Ok(Instr::F32Min),
            0x97 => Ok(Instr::F32Max),
            0x98 => Ok(Instr::F32Copysign),

            // f64 arithmetic
            0x99 => Ok(Instr::F64Abs),
            0x9A => Ok(Instr::F64Neg),
            0x9B => Ok(Instr::F64Ceil),
            0x9C => Ok(Instr::F64Floor),
            0x9D => Ok(Instr::F64Trunc),
            0x9E => Ok(Instr::F64Nearest),
            0x9F => Ok(Instr::F64Sqrt),
            0xA0 => Ok(Instr::F64Add),
            0xA1 => Ok(Instr::F64Sub),
            0xA2 => Ok(Instr::F64Mul),
            0xA3 => Ok(Instr::F64Div),
            0xA4 => Ok(Instr::F64Min),
            0xA5 => Ok(Instr::F64Max),
            0xA6 => Ok(Instr::F64Copysign),

            // Conversions & reinterpretations
            0xA7 => Ok(Instr::I32WrapI64),
            0xA8 => Ok(Instr::I32TruncF32S),
            0xA9 => Ok(Instr::I32TruncF32U),
            0xAA => Ok(Instr::I32TruncF64S),
            0xAB => Ok(Instr::I32TruncF64U),
            0xAC => Ok(Instr::I64ExtendI32S),
            0xAD => Ok(Instr::I64ExtendI32U),
            0xAE => Ok(Instr::I64TruncF32S),
            0xAF => Ok(Instr::I64TruncF32U),
            0xB0 => Ok(Instr::I64TruncF64S),
            0xB1 => Ok(Instr::I64TruncF64U),
            0xB2 => Ok(Instr::F32ConvertI32S),
            0xB3 => Ok(Instr::F32ConvertI32U),
            0xB4 => Ok(Instr::F32ConvertI64S),
            0xB5 => Ok(Instr::F32ConvertI64U),
            0xB6 => Ok(Instr::F32DemoteF64),
            0xB7 => Ok(Instr::F64ConvertI32S),
            0xB8 => Ok(Instr::F64ConvertI32U),
            0xB9 => Ok(Instr::F64ConvertI64S),
            0xBA => Ok(Instr::F64ConvertI64U),
            0xBB => Ok(Instr::F64PromoteF32),
            0xBC => Ok(Instr::I32ReinterpretF32),
            0xBD => Ok(Instr::I64ReinterpretF64),
            0xBE => Ok(Instr::F32ReinterpretI32),
            0xBF => Ok(Instr::F64ReinterpretI64),

            // Sign-extension
            0xC0 => Ok(Instr::I32Extend8S),
            0xC1 => Ok(Instr::I32Extend16S),
            0xC2 => Ok(Instr::I64Extend8S),
            0xC3 => Ok(Instr::I64Extend16S),
            0xC4 => Ok(Instr::I64Extend32S),

            // Reference instructions
            0xD0 => Ok(Instr::RefNull(self.read_ref_type()?)),
            0xD1 => Ok(Instr::RefIsNull),
            0xD2 => Ok(Instr::RefFunc(self.read_u32_leb()?)),

            // 0xFC prefix (saturating truncations, bulk memory, table ops)
            0xFC => {
                let sub = self.read_u32_leb()?;
                match sub {
                    0 => Ok(Instr::I32TruncSatF32S),
                    1 => Ok(Instr::I32TruncSatF32U),
                    2 => Ok(Instr::I32TruncSatF64S),
                    3 => Ok(Instr::I32TruncSatF64U),
                    4 => Ok(Instr::I64TruncSatF32S),
                    5 => Ok(Instr::I64TruncSatF32U),
                    6 => Ok(Instr::I64TruncSatF64S),
                    7 => Ok(Instr::I64TruncSatF64U),
                    8 => {
                        let data_idx = self.read_u32_leb()?;
                        let mem_idx = self.read_zero_byte("memory.init")?;
                        Ok(Instr::MemoryInit { data_idx, mem_idx })
                    }
                    9 => Ok(Instr::DataDrop(self.read_u32_leb()?)),
                    10 => {
                        let dst_mem = self.read_zero_byte("memory.copy dst")?;
                        let src_mem = self.read_zero_byte("memory.copy src")?;
                        Ok(Instr::MemoryCopy { dst_mem, src_mem })
                    }
                    11 => Ok(Instr::MemoryFill(self.read_zero_byte("memory.fill")?)),
                    12 => {
                        let elem_idx = self.read_u32_leb()?;
                        let table_idx = self.read_u32_leb()?;
                        Ok(Instr::TableInit {
                            elem_idx,
                            table_idx,
                        })
                    }
                    13 => Ok(Instr::ElemDrop(self.read_u32_leb()?)),
                    14 => {
                        let dst_table = self.read_u32_leb()?;
                        let src_table = self.read_u32_leb()?;
                        Ok(Instr::TableCopy {
                            dst_table,
                            src_table,
                        })
                    }
                    15 => Ok(Instr::TableGrow(self.read_u32_leb()?)),
                    16 => Ok(Instr::TableSize(self.read_u32_leb()?)),
                    17 => Ok(Instr::TableFill(self.read_u32_leb()?)),
                    other => Err(DecodeError::new(
                        at,
                        format!("unknown 0xFC sub-opcode {other}"),
                    )),
                }
            }

            other => Err(DecodeError::new(
                at,
                format!("unknown opcode 0x{other:02X}"),
            )),
        }
    }
}

/// Canonical section ordering rank for non-custom WebAssembly sections.
/// DataCount (12) sits between Element (9) and Code (10).
fn section_order(id: u8) -> Option<u8> {
    match id {
        1 => Some(1),   // Type
        2 => Some(2),   // Import
        3 => Some(3),   // Function
        4 => Some(4),   // Table
        5 => Some(5),   // Memory
        6 => Some(6),   // Global
        7 => Some(7),   // Export
        8 => Some(8),   // Start
        9 => Some(9),   // Element
        12 => Some(10), // DataCount
        10 => Some(11), // Code
        11 => Some(12), // Data
        _ => None,
    }
}

/// Decodes and structurally validates a core WebAssembly binary module.
pub fn decode_module(bytes: &[u8]) -> Result<WasmModule, DecodeError> {
    let mut reader = Reader::new(bytes, 0);

    // Header: magic (\0asm) + version (1).
    let magic = reader
        .read_bytes(4)
        .map_err(|_| DecodeError::new(0, "truncated header: missing magic bytes"))?;
    if magic != WASM_MAGIC {
        return Err(DecodeError::new(
            0,
            format!("invalid magic bytes: expected \\0asm, got {magic:02X?}"),
        ));
    }
    let version = reader
        .read_bytes(4)
        .map_err(|_| DecodeError::new(4, "truncated header: missing version bytes"))?;
    if version != WASM_VERSION {
        return Err(DecodeError::new(
            4,
            format!("unsupported binary version: expected 1, got {version:02X?}"),
        ));
    }

    let mut module = WasmModule::default();
    let mut last_order: u8 = 0;

    while !reader.is_eof() {
        let sec_at = reader.offset();
        let id = reader.read_byte()?;
        let size = reader.read_u32_leb()? as usize;
        let mut sec = reader.sub_reader(size)?;

        if id == 0 {
            let name = sec.read_name()?;
            let data = sec.read_bytes(sec.remaining())?.to_vec();
            module.custom_sections.push(CustomSection { name, data });
            continue;
        }

        let order = section_order(id)
            .ok_or_else(|| DecodeError::new(sec_at, format!("unknown section id {id}")))?;
        if order <= last_order {
            return Err(DecodeError::new(
                sec_at,
                format!("section id {id} is out of order or duplicated"),
            ));
        }
        last_order = order;

        match id {
            1 => decode_type_section(&mut sec, &mut module)?,
            2 => decode_import_section(&mut sec, &mut module)?,
            3 => decode_function_section(&mut sec, &mut module)?,
            4 => decode_table_section(&mut sec, &mut module)?,
            5 => decode_memory_section(&mut sec, &mut module)?,
            6 => decode_global_section(&mut sec, &mut module)?,
            7 => decode_export_section(&mut sec, &mut module)?,
            8 => decode_start_section(&mut sec, &mut module)?,
            9 => decode_element_section(&mut sec, &mut module)?,
            12 => decode_data_count_section(&mut sec, &mut module)?,
            10 => decode_code_section(&mut sec, &mut module)?,
            11 => decode_data_section(&mut sec, &mut module)?,
            _ => unreachable!(),
        }

        if !sec.is_eof() {
            return Err(sec.err(format!(
                "trailing {} byte(s) in section id {id}",
                sec.remaining()
            )));
        }
    }

    validate_module(&module)?;
    Ok(module)
}

fn decode_type_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.types.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        let at = sec.offset();
        let tag = sec.read_byte()?;
        if tag != 0x60 {
            return Err(DecodeError::new(
                at,
                format!("expected func type tag 0x60, got 0x{tag:02X}"),
            ));
        }
        let param_count = sec.read_u32_leb()? as usize;
        let mut params = Vec::with_capacity(param_count.min(sec.remaining()));
        for _ in 0..param_count {
            params.push(sec.read_val_type()?);
        }
        let result_count = sec.read_u32_leb()? as usize;
        let mut results = Vec::with_capacity(result_count.min(sec.remaining()));
        for _ in 0..result_count {
            results.push(sec.read_val_type()?);
        }
        module.types.push(FuncType { params, results });
    }
    Ok(())
}

fn decode_import_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.imports.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        let module_name = sec.read_name()?;
        let name = sec.read_name()?;
        let at = sec.offset();
        let kind = sec.read_byte()?;
        let desc = match kind {
            0x00 => ImportDesc::Func(sec.read_u32_leb()?),
            0x01 => ImportDesc::Table(sec.read_table_type()?),
            0x02 => ImportDesc::Memory(sec.read_limits()?),
            0x03 => ImportDesc::Global(sec.read_global_type()?),
            other => {
                return Err(DecodeError::new(
                    at,
                    format!("unknown import descriptor kind 0x{other:02X}"),
                ));
            }
        };
        module.imports.push(Import {
            module: module_name,
            name,
            desc,
        });
    }
    Ok(())
}

fn decode_function_section(
    sec: &mut Reader<'_>,
    module: &mut WasmModule,
) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.functions.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        module.functions.push(sec.read_u32_leb()?);
    }
    Ok(())
}

fn decode_table_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.tables.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        module.tables.push(sec.read_table_type()?);
    }
    Ok(())
}

fn decode_memory_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.memories.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        module.memories.push(sec.read_limits()?);
    }
    Ok(())
}

fn decode_global_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.globals.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        let ty = sec.read_global_type()?;
        let init = sec.read_expr()?;
        module.globals.push(Global { ty, init });
    }
    Ok(())
}

fn decode_export_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.exports.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        let name = sec.read_name()?;
        let at = sec.offset();
        let kind = match sec.read_byte()? {
            0x00 => ExportKind::Func,
            0x01 => ExportKind::Table,
            0x02 => ExportKind::Memory,
            0x03 => ExportKind::Global,
            other => {
                return Err(DecodeError::new(
                    at,
                    format!("unknown export kind 0x{other:02X}"),
                ));
            }
        };
        let index = sec.read_u32_leb()?;
        module.exports.push(Export { name, kind, index });
    }
    Ok(())
}

fn decode_start_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let idx = sec.read_u32_leb()?;
    module.start = Some(idx);
    Ok(())
}

fn read_elem_kind(sec: &mut Reader<'_>) -> Result<RefType, DecodeError> {
    let at = sec.offset();
    let b = sec.read_byte()?;
    if b != 0x00 {
        return Err(DecodeError::new(
            at,
            format!("invalid element kind byte 0x{b:02X}, expected 0x00"),
        ));
    }
    Ok(RefType::FuncRef)
}

fn read_func_indices(sec: &mut Reader<'_>) -> Result<Vec<u32>, DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    let mut out = Vec::with_capacity(count.min(sec.remaining()));
    for _ in 0..count {
        out.push(sec.read_u32_leb()?);
    }
    Ok(out)
}

fn read_elem_exprs(sec: &mut Reader<'_>) -> Result<Vec<Vec<Instr>>, DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    let mut out = Vec::with_capacity(count.min(sec.remaining()));
    for _ in 0..count {
        out.push(sec.read_expr()?);
    }
    Ok(out)
}

fn decode_element_section(
    sec: &mut Reader<'_>,
    module: &mut WasmModule,
) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.elements.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        let at = sec.offset();
        let flags = sec.read_u32_leb()?;
        let seg = match flags {
            0 => {
                let offset = sec.read_expr()?;
                let indices = read_func_indices(sec)?;
                ElemSegment {
                    elem_type: RefType::FuncRef,
                    mode: ElemMode::Active {
                        table_idx: 0,
                        offset,
                    },
                    items: ElemItems::FuncIndices(indices),
                }
            }
            1 => {
                let elem_type = read_elem_kind(sec)?;
                let indices = read_func_indices(sec)?;
                ElemSegment {
                    elem_type,
                    mode: ElemMode::Passive,
                    items: ElemItems::FuncIndices(indices),
                }
            }
            2 => {
                let table_idx = sec.read_u32_leb()?;
                let offset = sec.read_expr()?;
                let elem_type = read_elem_kind(sec)?;
                let indices = read_func_indices(sec)?;
                ElemSegment {
                    elem_type,
                    mode: ElemMode::Active { table_idx, offset },
                    items: ElemItems::FuncIndices(indices),
                }
            }
            3 => {
                let elem_type = read_elem_kind(sec)?;
                let indices = read_func_indices(sec)?;
                ElemSegment {
                    elem_type,
                    mode: ElemMode::Declarative,
                    items: ElemItems::FuncIndices(indices),
                }
            }
            4 => {
                let offset = sec.read_expr()?;
                let exprs = read_elem_exprs(sec)?;
                ElemSegment {
                    elem_type: RefType::FuncRef,
                    mode: ElemMode::Active {
                        table_idx: 0,
                        offset,
                    },
                    items: ElemItems::Exprs(exprs),
                }
            }
            5 => {
                let elem_type = sec.read_ref_type()?;
                let exprs = read_elem_exprs(sec)?;
                ElemSegment {
                    elem_type,
                    mode: ElemMode::Passive,
                    items: ElemItems::Exprs(exprs),
                }
            }
            6 => {
                let table_idx = sec.read_u32_leb()?;
                let offset = sec.read_expr()?;
                let elem_type = sec.read_ref_type()?;
                let exprs = read_elem_exprs(sec)?;
                ElemSegment {
                    elem_type,
                    mode: ElemMode::Active { table_idx, offset },
                    items: ElemItems::Exprs(exprs),
                }
            }
            7 => {
                let elem_type = sec.read_ref_type()?;
                let exprs = read_elem_exprs(sec)?;
                ElemSegment {
                    elem_type,
                    mode: ElemMode::Declarative,
                    items: ElemItems::Exprs(exprs),
                }
            }
            other => {
                return Err(DecodeError::new(
                    at,
                    format!("unknown element segment flags {other}"),
                ));
            }
        };
        module.elements.push(seg);
    }
    Ok(())
}

fn decode_data_count_section(
    sec: &mut Reader<'_>,
    module: &mut WasmModule,
) -> Result<(), DecodeError> {
    module.data_count = Some(sec.read_u32_leb()?);
    Ok(())
}

fn decode_code_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.codes.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        let body_size = sec.read_u32_leb()? as usize;
        let mut body_reader = sec.sub_reader(body_size)?;
        let local_decl_count = body_reader.read_u32_leb()? as usize;
        let mut locals = Vec::with_capacity(local_decl_count.min(body_reader.remaining()));
        let mut total_locals: u32 = 0;
        for _ in 0..local_decl_count {
            let n = body_reader.read_u32_leb()?;
            let val_type = body_reader.read_val_type()?;
            total_locals = total_locals
                .checked_add(n)
                .ok_or_else(|| body_reader.err("local variable count overflows u32"))?;
            locals.push(LocalDecl { count: n, val_type });
        }
        let body = body_reader.read_expr()?;
        if !body_reader.is_eof() {
            return Err(body_reader.err(format!(
                "trailing {} byte(s) after function end",
                body_reader.remaining()
            )));
        }
        module.codes.push(FuncBody { locals, body });
    }
    Ok(())
}

fn decode_data_section(sec: &mut Reader<'_>, module: &mut WasmModule) -> Result<(), DecodeError> {
    let count = sec.read_u32_leb()? as usize;
    module.data.reserve(count.min(sec.remaining()));
    for _ in 0..count {
        let at = sec.offset();
        let flags = sec.read_u32_leb()?;
        let mode = match flags {
            0 => {
                let offset = sec.read_expr()?;
                DataMode::Active { mem_idx: 0, offset }
            }
            1 => DataMode::Passive,
            2 => {
                let mem_idx = sec.read_u32_leb()?;
                let offset = sec.read_expr()?;
                DataMode::Active { mem_idx, offset }
            }
            other => {
                return Err(DecodeError::new(
                    at,
                    format!("unknown data segment flags {other}"),
                ));
            }
        };
        let byte_len = sec.read_u32_leb()? as usize;
        let bytes = sec.read_bytes(byte_len)?.to_vec();
        module.data.push(DataSegment { mode, bytes });
    }
    Ok(())
}

/// Structurally validates a decoded WebAssembly module:
/// - Function section count matches Code section count.
/// - DataCount section (if present) matches Data section count.
/// - All type, function, table, memory, global, local, label, elem, and data
///   indices are in bounds.
/// - Export names are unique and refer to valid indices.
/// - `block`/`loop`/`if`/`else`/`end` nesting is well-formed.
pub fn validate_module(module: &WasmModule) -> Result<(), DecodeError> {
    if module.functions.len() != module.codes.len() {
        return Err(DecodeError::new(
            0,
            format!(
                "function section count ({}) does not match code section count ({})",
                module.functions.len(),
                module.codes.len()
            ),
        ));
    }

    if let Some(expected_data) = module.data_count
        && expected_data as usize != module.data.len()
    {
        return Err(DecodeError::new(
            0,
            format!(
                "data count section ({expected_data}) does not match data section length ({})",
                module.data.len()
            ),
        ));
    }

    // Collect imported entity counts and validate import descriptors.
    let mut imported_funcs: Vec<u32> = Vec::new();
    let mut imported_tables: u32 = 0;
    let mut imported_memories: u32 = 0;
    let mut imported_globals: Vec<GlobalType> = Vec::new();

    for (i, imp) in module.imports.iter().enumerate() {
        match imp.desc {
            ImportDesc::Func(type_idx) => {
                if type_idx as usize >= module.types.len() {
                    return Err(DecodeError::new(
                        0,
                        format!(
                            "import #{i} (`{}.{}`) references out-of-bounds type index {type_idx}",
                            imp.module, imp.name
                        ),
                    ));
                }
                imported_funcs.push(type_idx);
            }
            ImportDesc::Table(tt) => {
                validate_limits(tt.limits, None, "imported table")?;
                imported_tables += 1;
            }
            ImportDesc::Memory(limits) => {
                validate_limits(limits, Some(MAX_MEMORY_PAGES), "imported memory")?;
                imported_memories += 1;
            }
            ImportDesc::Global(gt) => {
                imported_globals.push(gt);
            }
        }
    }

    for (i, &type_idx) in module.functions.iter().enumerate() {
        if type_idx as usize >= module.types.len() {
            return Err(DecodeError::new(
                0,
                format!("function #{i} references out-of-bounds type index {type_idx}"),
            ));
        }
    }

    for (i, tt) in module.tables.iter().enumerate() {
        validate_limits(tt.limits, None, &format!("table #{i}"))?;
    }

    for (i, &limits) in module.memories.iter().enumerate() {
        validate_limits(limits, Some(MAX_MEMORY_PAGES), &format!("memory #{i}"))?;
    }

    let total_funcs = imported_funcs.len() + module.functions.len();
    let total_tables = imported_tables as usize + module.tables.len();
    let total_memories = imported_memories as usize + module.memories.len();
    let mut all_globals = imported_globals;
    for g in &module.globals {
        all_globals.push(g.ty);
    }
    let total_globals = all_globals.len();

    // Validate exports.
    let mut export_names = HashSet::new();
    for exp in &module.exports {
        if !export_names.insert(exp.name.as_str()) {
            return Err(DecodeError::new(
                0,
                format!("duplicate export name `{}`", exp.name),
            ));
        }
        let (limit, kind_name) = match exp.kind {
            ExportKind::Func => (total_funcs, "function"),
            ExportKind::Table => (total_tables, "table"),
            ExportKind::Memory => (total_memories, "memory"),
            ExportKind::Global => (total_globals, "global"),
        };
        if exp.index as usize >= limit {
            return Err(DecodeError::new(
                0,
                format!(
                    "export `{}` references out-of-bounds {kind_name} index {} (count: {limit})",
                    exp.name, exp.index
                ),
            ));
        }
    }

    // Validate start function.
    if let Some(start_idx) = module.start {
        if start_idx as usize >= total_funcs {
            return Err(DecodeError::new(
                0,
                format!("start function index {start_idx} out of bounds (count: {total_funcs})"),
            ));
        }
        let type_idx = if (start_idx as usize) < imported_funcs.len() {
            imported_funcs[start_idx as usize]
        } else {
            module.functions[start_idx as usize - imported_funcs.len()]
        };
        let sig = &module.types[type_idx as usize];
        if !sig.params.is_empty() || !sig.results.is_empty() {
            return Err(DecodeError::new(
                0,
                "start function must take no parameters and return no results",
            ));
        }
    }

    // Validate global init expressions.
    for (i, g) in module.globals.iter().enumerate() {
        validate_const_expr(
            &g.init,
            total_funcs,
            total_globals,
            &format!("global #{i} init"),
        )?;
    }

    // Validate element segments.
    for (i, seg) in module.elements.iter().enumerate() {
        if let ElemMode::Active { table_idx, offset } = &seg.mode {
            if *table_idx as usize >= total_tables {
                return Err(DecodeError::new(
                    0,
                    format!(
                        "element segment #{i} references out-of-bounds table index {table_idx}"
                    ),
                ));
            }
            validate_const_expr(
                offset,
                total_funcs,
                total_globals,
                &format!("element segment #{i} offset"),
            )?;
        }
        match &seg.items {
            ElemItems::FuncIndices(indices) => {
                for &f in indices {
                    if f as usize >= total_funcs {
                        return Err(DecodeError::new(
                            0,
                            format!(
                                "element segment #{i} references out-of-bounds function index {f}"
                            ),
                        ));
                    }
                }
            }
            ElemItems::Exprs(exprs) => {
                for expr in exprs {
                    validate_const_expr(
                        expr,
                        total_funcs,
                        total_globals,
                        &format!("element segment #{i} item"),
                    )?;
                }
            }
        }
    }

    // Validate data segments.
    for (i, seg) in module.data.iter().enumerate() {
        if let DataMode::Active { mem_idx, offset } = &seg.mode {
            if *mem_idx as usize >= total_memories {
                return Err(DecodeError::new(
                    0,
                    format!("data segment #{i} references out-of-bounds memory index {mem_idx}"),
                ));
            }
            validate_const_expr(
                offset,
                total_funcs,
                total_globals,
                &format!("data segment #{i} offset"),
            )?;
        }
    }

    // Validate function bodies.
    for (i, body) in module.codes.iter().enumerate() {
        let type_idx = module.functions[i] as usize;
        let param_count = module.types[type_idx].params.len();
        let mut total_locals = param_count;
        for decl in &body.locals {
            total_locals = total_locals
                .checked_add(decl.count as usize)
                .ok_or_else(|| {
                    DecodeError::new(0, format!("function #{i} local count overflow"))
                })?;
        }

        validate_body(
            i,
            &body.body,
            module,
            total_funcs,
            total_tables,
            total_memories,
            &all_globals,
            total_locals,
        )?;
    }

    Ok(())
}

fn validate_limits(limits: Limits, hard_max: Option<u32>, what: &str) -> Result<(), DecodeError> {
    if let Some(max) = limits.max {
        if max < limits.min {
            return Err(DecodeError::new(
                0,
                format!("{what} max ({max}) is less than min ({})", limits.min),
            ));
        }
        if let Some(cap) = hard_max
            && max > cap
        {
            return Err(DecodeError::new(
                0,
                format!("{what} max ({max}) exceeds limit ({cap})"),
            ));
        }
    }
    if let Some(cap) = hard_max
        && limits.min > cap
    {
        return Err(DecodeError::new(
            0,
            format!("{what} min ({}) exceeds limit ({cap})", limits.min),
        ));
    }
    Ok(())
}

fn validate_const_expr(
    expr: &[Instr],
    total_funcs: usize,
    total_globals: usize,
    context: &str,
) -> Result<(), DecodeError> {
    let Some(Instr::End) = expr.last() else {
        return Err(DecodeError::new(
            0,
            format!("{context} must end with `end`"),
        ));
    };
    for instr in &expr[..expr.len() - 1] {
        match *instr {
            Instr::I32Const(_)
            | Instr::I64Const(_)
            | Instr::F32Const(_)
            | Instr::F64Const(_)
            | Instr::RefNull(_) => {}
            Instr::RefFunc(f) => {
                if f as usize >= total_funcs {
                    return Err(DecodeError::new(
                        0,
                        format!("{context} references out-of-bounds function {f}"),
                    ));
                }
            }
            Instr::GlobalGet(g) => {
                if g as usize >= total_globals {
                    return Err(DecodeError::new(
                        0,
                        format!("{context} references out-of-bounds global {g}"),
                    ));
                }
            }
            _ => {
                return Err(DecodeError::new(
                    0,
                    format!("{context} contains non-constant instruction {instr:?}"),
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlFrame {
    Function,
    Block,
    Loop,
    If { seen_else: bool },
}

#[allow(clippy::too_many_arguments)]
fn validate_body(
    func_idx: usize,
    body: &[Instr],
    module: &WasmModule,
    total_funcs: usize,
    total_tables: usize,
    total_memories: usize,
    all_globals: &[GlobalType],
    total_locals: usize,
) -> Result<(), DecodeError> {
    let mut stack = vec![ControlFrame::Function];

    for (pos, instr) in body.iter().enumerate() {
        if stack.is_empty() {
            return Err(DecodeError::new(
                0,
                format!("function #{func_idx} has instruction after closing `end`"),
            ));
        }
        let depth = stack.len() - 1;

        match instr {
            Instr::Block(bt) => {
                validate_block_type(*bt, module.types.len(), func_idx)?;
                stack.push(ControlFrame::Block);
            }
            Instr::Loop(bt) => {
                validate_block_type(*bt, module.types.len(), func_idx)?;
                stack.push(ControlFrame::Loop);
            }
            Instr::If(bt) => {
                validate_block_type(*bt, module.types.len(), func_idx)?;
                stack.push(ControlFrame::If { seen_else: false });
            }
            Instr::Else => match stack.last_mut() {
                Some(ControlFrame::If { seen_else }) if !*seen_else => {
                    *seen_else = true;
                }
                _ => {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} has unexpected `else` at instr #{pos}"),
                    ));
                }
            },
            Instr::End => {
                stack.pop();
            }
            Instr::Br(d) | Instr::BrIf(d) => {
                if *d as usize > depth {
                    return Err(DecodeError::new(
                        0,
                        format!(
                            "function #{func_idx} branch depth {d} exceeds nesting depth {depth}"
                        ),
                    ));
                }
            }
            Instr::BrTable { targets, default } => {
                for &d in targets.iter().chain(std::iter::once(default)) {
                    if d as usize > depth {
                        return Err(DecodeError::new(
                            0,
                            format!(
                                "function #{func_idx} br_table depth {d} exceeds nesting depth {depth}"
                            ),
                        ));
                    }
                }
            }
            Instr::Call(f) | Instr::RefFunc(f) => {
                if *f as usize >= total_funcs {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} references out-of-bounds function index {f}"),
                    ));
                }
            }
            Instr::CallIndirect {
                type_idx,
                table_idx,
            } => {
                if *type_idx as usize >= module.types.len() {
                    return Err(DecodeError::new(
                        0,
                        format!(
                            "function #{func_idx} call_indirect type index {type_idx} out of bounds"
                        ),
                    ));
                }
                if *table_idx as usize >= total_tables {
                    return Err(DecodeError::new(
                        0,
                        format!(
                            "function #{func_idx} call_indirect table index {table_idx} out of bounds"
                        ),
                    ));
                }
            }
            Instr::LocalGet(l) | Instr::LocalSet(l) | Instr::LocalTee(l) => {
                if *l as usize >= total_locals {
                    return Err(DecodeError::new(
                        0,
                        format!(
                            "function #{func_idx} local index {l} out of bounds (count: {total_locals})"
                        ),
                    ));
                }
            }
            Instr::GlobalGet(g) => {
                if *g as usize >= all_globals.len() {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} global.get index {g} out of bounds"),
                    ));
                }
            }
            Instr::GlobalSet(g) => {
                let Some(gt) = all_globals.get(*g as usize) else {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} global.set index {g} out of bounds"),
                    ));
                };
                if !gt.mutable {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} writes immutable global {g}"),
                    ));
                }
            }
            Instr::TableGet(t)
            | Instr::TableSet(t)
            | Instr::TableGrow(t)
            | Instr::TableSize(t)
            | Instr::TableFill(t) => {
                if *t as usize >= total_tables {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} table index {t} out of bounds"),
                    ));
                }
            }
            Instr::TableCopy {
                dst_table,
                src_table,
            } => {
                if *dst_table as usize >= total_tables || *src_table as usize >= total_tables {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} table.copy index out of bounds"),
                    ));
                }
            }
            Instr::TableInit {
                elem_idx,
                table_idx,
            } => {
                if *elem_idx as usize >= module.elements.len()
                    || *table_idx as usize >= total_tables
                {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} table.init index out of bounds"),
                    ));
                }
            }
            Instr::ElemDrop(e) => {
                if *e as usize >= module.elements.len() {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} elem.drop index {e} out of bounds"),
                    ));
                }
            }
            Instr::I32Load(_)
            | Instr::I64Load(_)
            | Instr::F32Load(_)
            | Instr::F64Load(_)
            | Instr::I32Load8S(_)
            | Instr::I32Load8U(_)
            | Instr::I32Load16S(_)
            | Instr::I32Load16U(_)
            | Instr::I64Load8S(_)
            | Instr::I64Load8U(_)
            | Instr::I64Load16S(_)
            | Instr::I64Load16U(_)
            | Instr::I64Load32S(_)
            | Instr::I64Load32U(_)
            | Instr::I32Store(_)
            | Instr::I64Store(_)
            | Instr::F32Store(_)
            | Instr::F64Store(_)
            | Instr::I32Store8(_)
            | Instr::I32Store16(_)
            | Instr::I64Store8(_)
            | Instr::I64Store16(_)
            | Instr::I64Store32(_) => {
                if total_memories == 0 {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} uses memory load/store without a memory"),
                    ));
                }
            }
            Instr::MemorySize(m) | Instr::MemoryGrow(m) | Instr::MemoryFill(m) => {
                if *m as usize >= total_memories {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} memory index {m} out of bounds"),
                    ));
                }
            }
            Instr::MemoryCopy { dst_mem, src_mem } => {
                if *dst_mem as usize >= total_memories || *src_mem as usize >= total_memories {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} memory.copy index out of bounds"),
                    ));
                }
            }
            Instr::MemoryInit { data_idx, mem_idx } => {
                if module.data_count.is_none() {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} uses memory.init without DataCount section"),
                    ));
                }
                if *mem_idx as usize >= total_memories || *data_idx as usize >= module.data.len() {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} memory.init index out of bounds"),
                    ));
                }
            }
            Instr::DataDrop(d) => {
                if module.data_count.is_none() {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} uses data.drop without DataCount section"),
                    ));
                }
                if *d as usize >= module.data.len() {
                    return Err(DecodeError::new(
                        0,
                        format!("function #{func_idx} data.drop index {d} out of bounds"),
                    ));
                }
            }
            _ => {}
        }
    }

    if !stack.is_empty() {
        return Err(DecodeError::new(
            0,
            format!(
                "function #{func_idx} has {} unclosed control block(s)",
                stack.len()
            ),
        ));
    }

    Ok(())
}

fn validate_block_type(
    bt: BlockType,
    type_count: usize,
    func_idx: usize,
) -> Result<(), DecodeError> {
    if let BlockType::TypeIdx(idx) = bt
        && idx as usize >= type_count
    {
        return Err(DecodeError::new(
            0,
            format!("function #{func_idx} block type index {idx} out of bounds"),
        ));
    }
    Ok(())
}
