//! Binary serialization for `scalar::Program` and `check::Checked`.
//!
//! `scalar::Place` holds process-local interned `u32` IDs from `scalar::names`,
//! so we emit a deduplicated string table at the front of each encoded program
//! and re-intern every name on decode. That preserves exact `--map` output
//! across processes while keeping each instruction's place compact.

use std::collections::{BTreeSet, HashMap};

use crate::check::{Checked, Hole};
use crate::diag::Error;
use crate::scalar::{
    Binary, Bits, Block, Compare, Constant, Datum, End, FloatBinary, FloatBits, FloatCompare,
    Function, Fused, Instruction, Jump, Lane, Op, Place, Program, Raw, Relation, Rounding, Stream,
    System, Type, Value, names,
};

use super::codec::{Decoder, Encoder};

use crate::target::wasm_component::{ComponentSpec, WitFunc, WitInterface, WitType};

/// Encodes a `Checked` result (valid program, warnings, holes, proved tests,
/// prelude telemetry, and optional WebAssembly component spec) into bytes.
pub(crate) fn encode_checked(checked: &Checked) -> Vec<u8> {
    let mut w = Encoder::new();
    encode_program(&mut w, &checked.program);
    w.slice(&checked.warnings, |w, e| w.error(e));
    w.slice(&checked.holes, |w, h| {
        w.str(&h.name);
        w.error(&h.report);
    });
    w.usize(checked.prelude_reached.0);
    w.usize(checked.prelude_reached.1);
    w.usize(checked.prelude_loaded);
    w.slice(&checked.prelude_numeric, |w, s| w.str(s));
    w.usize(checked.proved.len());
    for &n in &checked.proved {
        w.usize(n);
    }
    w.opt(&checked.component, encode_component_spec);
    w.buf
}

/// Decodes a `Checked` result from bytes, returning `None` if malformed.
pub(crate) fn decode_checked(bytes: &[u8]) -> Option<Checked> {
    let mut r = Decoder::new(bytes);
    let program = decode_program(&mut r)?;
    let warnings = r.vec(Decoder::error)?;
    let holes = r.vec(|r| {
        let name = r.string()?;
        let report = r.error()?;
        Some(Hole { name, report })
    })?;
    let prelude_reached = (r.usize()?, r.usize()?);
    let prelude_loaded = r.usize()?;
    let prelude_numeric = r.vec(Decoder::string)?;
    let proved: BTreeSet<usize> = r.btree_set(Decoder::usize)?;
    let component = r.opt(|r| decode_component_spec(r, &program))?;
    if !r.is_finished() {
        return None;
    }
    Some(Checked {
        program,
        warnings,
        holes,
        prelude_reached,
        prelude_loaded,
        prelude_numeric,
        core: Vec::new(),
        proved,
        gpu_kernels: Vec::new(),
        gpu_graphics_pipelines: Vec::new(),
        component,
    })
}

fn encode_component_spec(w: &mut Encoder, spec: &ComponentSpec) {
    w.str(&spec.package);
    w.str(&spec.world);
    w.slice(&spec.imports, encode_wit_interface);
    w.slice(&spec.exports, encode_wit_func);
    w.bool(spec.export_start_as_main);
}

fn decode_component_spec(r: &mut Decoder<'_>, program: &Program) -> Option<ComponentSpec> {
    let package = r.string()?;
    let world = r.string()?;
    let imports = r.vec(decode_wit_interface)?;
    let exports = r.vec(decode_wit_func)?;
    let export_start_as_main = r.bool()?;
    let builtin_imports = crate::target::wasm::imports(program);
    Some(ComponentSpec {
        package,
        world,
        imports,
        builtin_imports,
        exports,
        export_start_as_main,
    })
}

fn encode_wit_interface(w: &mut Encoder, iface: &WitInterface) {
    w.str(&iface.smith_name);
    w.str(&iface.wit_name);
    w.slice(&iface.funcs, encode_wit_func);
}

fn decode_wit_interface(r: &mut Decoder<'_>) -> Option<WitInterface> {
    Some(WitInterface {
        smith_name: r.string()?,
        wit_name: r.string()?,
        funcs: r.vec(decode_wit_func)?,
    })
}

fn encode_wit_func(w: &mut Encoder, func: &WitFunc) {
    w.str(&func.smith_name);
    w.str(&func.wit_name);
    w.slice(&func.params, |w, (name, ty)| {
        w.str(name);
        encode_wit_type(w, ty);
    });
    w.opt(&func.result, encode_wit_type);
    w.usize(func.index);
}

fn decode_wit_func(r: &mut Decoder<'_>) -> Option<WitFunc> {
    Some(WitFunc {
        smith_name: r.string()?,
        wit_name: r.string()?,
        params: r.vec(|r| Some((r.string()?, decode_wit_type(r)?)))?,
        result: r.opt(decode_wit_type)?,
        index: r.usize()?,
    })
}

fn encode_wit_type(w: &mut Encoder, ty: &WitType) {
    match ty {
        WitType::Bool => w.u8(0),
        WitType::U8 => w.u8(1),
        WitType::S8 => w.u8(2),
        WitType::U16 => w.u8(3),
        WitType::S16 => w.u8(4),
        WitType::U32 => w.u8(5),
        WitType::S32 => w.u8(6),
        WitType::U64 => w.u8(7),
        WitType::S64 => w.u8(8),
        WitType::F32 => w.u8(9),
        WitType::F64 => w.u8(10),
        WitType::Char => w.u8(11),
        WitType::String => w.u8(12),
        WitType::List(inner) => {
            w.u8(13);
            encode_wit_type(w, inner);
        }
        WitType::Record { name, fields } => {
            w.u8(14);
            w.str(name);
            w.slice(fields, |w, (fname, fty)| {
                w.str(fname);
                encode_wit_type(w, fty);
            });
        }
        WitType::Variant { name, cases } => {
            w.u8(15);
            w.str(name);
            w.slice(cases, |w, (cname, cty)| {
                w.str(cname);
                w.opt(cty, encode_wit_type);
            });
        }
        WitType::Option(inner) => {
            w.u8(16);
            encode_wit_type(w, inner);
        }
        WitType::Result { ok, err } => {
            w.u8(17);
            w.opt(ok, |w, t| encode_wit_type(w, t));
            w.opt(err, |w, t| encode_wit_type(w, t));
        }
        WitType::Range { base, min, max } => {
            w.u8(18);
            encode_wit_type(w, base);
            w.i128(*min);
            w.i128(*max);
        }
    }
}

fn decode_wit_type(r: &mut Decoder<'_>) -> Option<WitType> {
    Some(match r.u8()? {
        0 => WitType::Bool,
        1 => WitType::U8,
        2 => WitType::S8,
        3 => WitType::U16,
        4 => WitType::S16,
        5 => WitType::U32,
        6 => WitType::S32,
        7 => WitType::U64,
        8 => WitType::S64,
        9 => WitType::F32,
        10 => WitType::F64,
        11 => WitType::Char,
        12 => WitType::String,
        13 => WitType::List(Box::new(decode_wit_type(r)?)),
        14 => WitType::Record {
            name: r.string()?,
            fields: r.vec(|r| Some((r.string()?, decode_wit_type(r)?)))?,
        },
        15 => WitType::Variant {
            name: r.string()?,
            cases: r.vec(|r| Some((r.string()?, r.opt(decode_wit_type)?)))?,
        },
        16 => WitType::Option(Box::new(decode_wit_type(r)?)),
        17 => WitType::Result {
            ok: r.opt(decode_wit_type)?.map(Box::new),
            err: r.opt(decode_wit_type)?.map(Box::new),
        },
        18 => WitType::Range {
            base: Box::new(decode_wit_type(r)?),
            min: r.i128()?,
            max: r.i128()?,
        },
        _ => return None,
    })
}

/// Encodes diagnostics (`Err(Vec<Error>)`) for an invalid program.
pub(crate) fn encode_errors(errors: &[Error]) -> Vec<u8> {
    let mut w = Encoder::new();
    w.slice(errors, |w, e| w.error(e));
    w.buf
}

/// Decodes diagnostics (`Err(Vec<Error>)`), returning `None` if malformed.
pub(crate) fn decode_errors(bytes: &[u8]) -> Option<Vec<Error>> {
    let mut r = Decoder::new(bytes);
    let errors = r.vec(Decoder::error)?;
    if !r.is_finished() {
        return None;
    }
    Some(errors)
}

fn encode_program(w: &mut Encoder, p: &Program) {
    // Collect unique interned `Place` name IDs into a local string table.
    // Slot 0 is always "" (corresponding to interned ID 0).
    let mut table: Vec<&'static str> = vec![""];
    let mut map: HashMap<u32, u32> = HashMap::new();
    map.insert(0, 0);
    let mut local_id = |global: u32| -> u32 {
        if let Some(&id) = map.get(&global) {
            return id;
        }
        let id = table.len() as u32;
        table.push(names::name(global));
        map.insert(global, id);
        id
    };
    for f in &p.functions {
        for b in &f.blocks {
            for i in &b.instructions {
                local_id(i.at.file);
                local_id(i.at.function);
            }
        }
    }
    w.slice(&table[1..], |w, s| w.str(s));

    w.slice(&p.data, encode_datum);
    w.slice(&p.functions, |w, f| encode_function(w, f, &map));
    w.usize(p.main);
}

fn decode_program(r: &mut Decoder<'_>) -> Option<Program> {
    let extra = r.vec(Decoder::string)?;
    let mut table: Vec<u32> = Vec::with_capacity(extra.len() + 1);
    table.push(0);
    for s in extra {
        table.push(names::intern(&s));
    }
    let data = r.vec(decode_datum)?;
    let functions = r.vec(|r| decode_function(r, &table))?;
    let main = r.usize()?;
    Some(Program {
        data,
        functions,
        main,
    })
}

fn encode_datum(w: &mut Encoder, d: &Datum) {
    w.bytes(&d.bytes);
    w.slice(&d.addresses, |w, &(at, to)| {
        w.usize(at);
        w.usize(to);
    });
}

fn decode_datum(r: &mut Decoder<'_>) -> Option<Datum> {
    let bytes = r.bytes()?;
    let addresses = r.vec(|r| Some((r.usize()?, r.usize()?)))?;
    Some(Datum { bytes, addresses })
}

fn encode_function(w: &mut Encoder, f: &Function, names_map: &HashMap<u32, u32>) {
    w.slice(&f.types, |w, &t| encode_type(w, t));
    w.slice(&f.results, |w, &t| encode_type(w, t));
    w.slice(&f.blocks, |w, b| encode_block(w, b, names_map));
    w.bool(f.cold);
    w.str(&f.name);
}

fn decode_function(r: &mut Decoder<'_>, names_table: &[u32]) -> Option<Function> {
    let types = r.vec(decode_type)?;
    let results = r.vec(decode_type)?;
    let blocks = r.vec(|r| decode_block(r, names_table))?;
    let cold = r.bool()?;
    let name = r.string()?;
    Some(Function {
        types,
        results,
        blocks,
        cold,
        name,
    })
}

fn encode_block(w: &mut Encoder, b: &Block, names_map: &HashMap<u32, u32>) {
    w.slice(&b.params, |w, &v| w.usize(v.0));
    w.slice(&b.instructions, |w, i| encode_instruction(w, i, names_map));
    encode_end(w, &b.end);
}

fn decode_block(r: &mut Decoder<'_>, names_table: &[u32]) -> Option<Block> {
    let params = r.vec(|r| Some(Value(r.usize()?)))?;
    let instructions = r.vec(|r| decode_instruction(r, names_table))?;
    let end = decode_end(r)?;
    Some(Block {
        params,
        instructions,
        end,
    })
}

fn encode_jump(w: &mut Encoder, j: &Jump) {
    w.usize(j.block);
    w.slice(&j.args, |w, &v| w.usize(v.0));
}

fn decode_jump(r: &mut Decoder<'_>) -> Option<Jump> {
    let block = r.usize()?;
    let args = r.vec(|r| Some(Value(r.usize()?)))?;
    Some(Jump { block, args })
}

fn encode_end(w: &mut Encoder, e: &End) {
    match e {
        End::Jump(j) => {
            w.u8(0);
            encode_jump(w, j);
        }
        End::Switch { on, jumps } => {
            w.u8(1);
            w.usize(on.0);
            w.slice(jumps, encode_jump);
        }
        End::Return(vals) => {
            w.u8(2);
            w.slice(vals, |w, &v| w.usize(v.0));
        }
    }
}

fn decode_end(r: &mut Decoder<'_>) -> Option<End> {
    match r.u8()? {
        0 => Some(End::Jump(decode_jump(r)?)),
        1 => Some(End::Switch {
            on: Value(r.usize()?),
            jumps: r.vec(decode_jump)?,
        }),
        2 => Some(End::Return(r.vec(|r| Some(Value(r.usize()?)))?)),
        _ => None,
    }
}

fn encode_instruction(w: &mut Encoder, i: &Instruction, names_map: &HashMap<u32, u32>) {
    w.slice(&i.results, |w, &v| w.usize(v.0));
    encode_op(w, &i.op);
    if i.at == Place::NONE {
        w.u8(0);
    } else {
        w.u8(1);
        w.u32(*names_map.get(&i.at.file).unwrap_or(&0));
        w.u32(*names_map.get(&i.at.function).unwrap_or(&0));
        w.u32(i.at.line);
        w.u32(i.at.col);
    }
}

fn decode_instruction(r: &mut Decoder<'_>, names_table: &[u32]) -> Option<Instruction> {
    let results = r.vec(|r| Some(Value(r.usize()?)))?;
    let op = decode_op(r)?;
    let at = match r.u8()? {
        0 => Place::NONE,
        1 => {
            let file = *names_table.get(r.u32()? as usize)?;
            let function = *names_table.get(r.u32()? as usize)?;
            let line = r.u32()?;
            let col = r.u32()?;
            Place {
                file,
                function,
                line,
                col,
            }
        }
        _ => return None,
    };
    Some(Instruction { results, op, at })
}

fn encode_bits(w: &mut Encoder, b: Bits) {
    w.u8(match b {
        Bits::B8 => 0,
        Bits::B16 => 1,
        Bits::B32 => 2,
        Bits::B64 => 3,
    });
}

fn decode_bits(r: &mut Decoder<'_>) -> Option<Bits> {
    match r.u8()? {
        0 => Some(Bits::B8),
        1 => Some(Bits::B16),
        2 => Some(Bits::B32),
        3 => Some(Bits::B64),
        _ => None,
    }
}

fn encode_float_bits(w: &mut Encoder, b: FloatBits) {
    w.u8(match b {
        FloatBits::F32 => 0,
        FloatBits::F64 => 1,
    });
}

fn decode_float_bits(r: &mut Decoder<'_>) -> Option<FloatBits> {
    match r.u8()? {
        0 => Some(FloatBits::F32),
        1 => Some(FloatBits::F64),
        _ => None,
    }
}

fn encode_lane(w: &mut Encoder, l: Lane) {
    match l {
        Lane::Int(b) => {
            w.u8(0);
            encode_bits(w, b);
        }
        Lane::Float(b) => {
            w.u8(1);
            encode_float_bits(w, b);
        }
    }
}

fn decode_lane(r: &mut Decoder<'_>) -> Option<Lane> {
    match r.u8()? {
        0 => Some(Lane::Int(decode_bits(r)?)),
        1 => Some(Lane::Float(decode_float_bits(r)?)),
        _ => None,
    }
}

fn encode_type(w: &mut Encoder, t: Type) {
    match t {
        Type::Int(b) => {
            w.u8(0);
            encode_bits(w, b);
        }
        Type::Float(b) => {
            w.u8(1);
            encode_float_bits(w, b);
        }
        Type::Vector(l) => {
            w.u8(2);
            encode_lane(w, l);
        }
        Type::Address => w.u8(3),
    }
}

fn decode_type(r: &mut Decoder<'_>) -> Option<Type> {
    match r.u8()? {
        0 => Some(Type::Int(decode_bits(r)?)),
        1 => Some(Type::Float(decode_float_bits(r)?)),
        2 => Some(Type::Vector(decode_lane(r)?)),
        3 => Some(Type::Address),
        _ => None,
    }
}

fn encode_constant(w: &mut Encoder, c: Constant) {
    match c {
        Constant::Int(v) => {
            w.u8(0);
            w.u64(v);
        }
        Constant::Float(v) => {
            w.u8(1);
            w.u64_fixed(v);
        }
        Constant::Null => w.u8(2),
        Constant::Data(i) => {
            w.u8(3);
            w.usize(i);
        }
        Constant::Vector(lo, hi) => {
            w.u8(4);
            w.u64_fixed(lo);
            w.u64_fixed(hi);
        }
    }
}

fn decode_constant(r: &mut Decoder<'_>) -> Option<Constant> {
    match r.u8()? {
        0 => Some(Constant::Int(r.u64()?)),
        1 => Some(Constant::Float(r.u64_fixed()?)),
        2 => Some(Constant::Null),
        3 => Some(Constant::Data(r.usize()?)),
        4 => Some(Constant::Vector(r.u64_fixed()?, r.u64_fixed()?)),
        _ => None,
    }
}

fn encode_binary(w: &mut Encoder, b: Binary) {
    w.u8(match b {
        Binary::Add => 0,
        Binary::Sub => 1,
        Binary::Mul => 2,
        Binary::MulHighU => 3,
        Binary::MulHighS => 4,
        Binary::DivU => 5,
        Binary::DivS => 6,
        Binary::RemU => 7,
        Binary::RemS => 8,
        Binary::And => 9,
        Binary::Xor => 10,
        Binary::Or => 11,
        Binary::ShiftLeft => 12,
        Binary::ShiftRightU => 13,
        Binary::ShiftRightS => 14,
    });
}

fn decode_binary(r: &mut Decoder<'_>) -> Option<Binary> {
    match r.u8()? {
        0 => Some(Binary::Add),
        1 => Some(Binary::Sub),
        2 => Some(Binary::Mul),
        3 => Some(Binary::MulHighU),
        4 => Some(Binary::MulHighS),
        5 => Some(Binary::DivU),
        6 => Some(Binary::DivS),
        7 => Some(Binary::RemU),
        8 => Some(Binary::RemS),
        9 => Some(Binary::And),
        10 => Some(Binary::Xor),
        11 => Some(Binary::Or),
        12 => Some(Binary::ShiftLeft),
        13 => Some(Binary::ShiftRightU),
        14 => Some(Binary::ShiftRightS),
        _ => None,
    }
}

fn encode_compare(w: &mut Encoder, c: Compare) {
    w.u8(match c {
        Compare::Equal => 0,
        Compare::LessU => 1,
        Compare::LessS => 2,
    });
}

fn decode_compare(r: &mut Decoder<'_>) -> Option<Compare> {
    match r.u8()? {
        0 => Some(Compare::Equal),
        1 => Some(Compare::LessU),
        2 => Some(Compare::LessS),
        _ => None,
    }
}

fn encode_float_binary(w: &mut Encoder, f: FloatBinary) {
    w.u8(match f {
        FloatBinary::Add => 0,
        FloatBinary::Sub => 1,
        FloatBinary::Mul => 2,
        FloatBinary::Div => 3,
    });
}

fn decode_float_binary(r: &mut Decoder<'_>) -> Option<FloatBinary> {
    match r.u8()? {
        0 => Some(FloatBinary::Add),
        1 => Some(FloatBinary::Sub),
        2 => Some(FloatBinary::Mul),
        3 => Some(FloatBinary::Div),
        _ => None,
    }
}

fn encode_rounding(w: &mut Encoder, m: Rounding) {
    w.u8(match m {
        Rounding::Floor => 0,
        Rounding::Ceil => 1,
        Rounding::Trunc => 2,
        Rounding::Nearest => 3,
    });
}

fn decode_rounding(r: &mut Decoder<'_>) -> Option<Rounding> {
    match r.u8()? {
        0 => Some(Rounding::Floor),
        1 => Some(Rounding::Ceil),
        2 => Some(Rounding::Trunc),
        3 => Some(Rounding::Nearest),
        _ => None,
    }
}

fn encode_fused(w: &mut Encoder, f: Fused) {
    w.u8(match f {
        Fused::MulAdd => 0,
        Fused::MulSub => 1,
        Fused::NegMulAdd => 2,
    });
}

fn decode_fused(r: &mut Decoder<'_>) -> Option<Fused> {
    match r.u8()? {
        0 => Some(Fused::MulAdd),
        1 => Some(Fused::MulSub),
        2 => Some(Fused::NegMulAdd),
        _ => None,
    }
}

fn encode_float_compare(w: &mut Encoder, c: FloatCompare) {
    w.u8(match c {
        FloatCompare::Equal => 0,
        FloatCompare::NotEqual => 1,
        FloatCompare::Less => 2,
        FloatCompare::LessEqual => 3,
        FloatCompare::Greater => 4,
        FloatCompare::GreaterEqual => 5,
    });
}

fn decode_float_compare(r: &mut Decoder<'_>) -> Option<FloatCompare> {
    match r.u8()? {
        0 => Some(FloatCompare::Equal),
        1 => Some(FloatCompare::NotEqual),
        2 => Some(FloatCompare::Less),
        3 => Some(FloatCompare::LessEqual),
        4 => Some(FloatCompare::Greater),
        5 => Some(FloatCompare::GreaterEqual),
        _ => None,
    }
}

fn encode_relation(w: &mut Encoder, rel: Relation) {
    w.u8(match rel {
        Relation::Equal => 0,
        Relation::NotEqual => 1,
        Relation::Less => 2,
        Relation::LessEqual => 3,
        Relation::Greater => 4,
        Relation::GreaterEqual => 5,
    });
}

fn decode_relation(r: &mut Decoder<'_>) -> Option<Relation> {
    match r.u8()? {
        0 => Some(Relation::Equal),
        1 => Some(Relation::NotEqual),
        2 => Some(Relation::Less),
        3 => Some(Relation::LessEqual),
        4 => Some(Relation::Greater),
        5 => Some(Relation::GreaterEqual),
        _ => None,
    }
}

fn encode_raw(w: &mut Encoder, raw: Raw) {
    w.u8(match raw {
        Raw::Socket => 0,
        Raw::Bind => 1,
        Raw::Listen => 2,
        Raw::Accept => 3,
        Raw::Connect => 4,
        Raw::GetSockName => 5,
        Raw::SetSockOpt => 6,
        Raw::SendTo => 7,
        Raw::RecvFrom => 8,
        Raw::RecvMsg => 9,
        Raw::Close => 10,
        Raw::ClockGetTime => 11,
        Raw::NanoSleep => 12,
        Raw::EpollCreate1 => 13,
        Raw::EpollCtl => 14,
        Raw::EpollWait => 15,
        Raw::Kqueue => 16,
        Raw::Kevent => 17,
        Raw::Now => 18,
        Raw::OpenAt => 19,
        Raw::Read => 20,
        Raw::GetRandom => 21,
        Raw::CloseQueue => 22,
        Raw::PRead => 23,
        Raw::PWrite => 24,
        Raw::Write => 25,
        Raw::LSeek => 26,
        Raw::FChmod => 27,
        Raw::FetchSend => 28,
        Raw::FetchTake => 29,
        Raw::CloseFile => 30,
        Raw::Kind => 31,
        Raw::ProcessRun => 32,
        Raw::ProcessPipe => 33,
        Raw::ProcessFork => 34,
        Raw::ProcessExecve => 35,
        Raw::ProcessWait4 => 36,
        Raw::ProcessExit => 37,
        Raw::ProcessOpen => 38,
        Raw::ProcessRead => 39,
        Raw::ProcessWrite => 40,
        Raw::ProcessClose => 41,
        Raw::GpuRead => 42,
        Raw::GpuWrite => 43,
        Raw::GpuOpen => 44,
        Raw::GpuClose => 45,
        Raw::GpuGetenv => 46,
        Raw::ProcessEnv => 47,
        Raw::GpuState => 48,
        Raw::GpuDlOpen => 49,
        Raw::GpuDlSym => 50,
        Raw::GpuCallC => 51,
        Raw::GpuMtlDispatch => 52,
        Raw::CpuCount => 53,
        Raw::PoolState => 54,
        Raw::ThreadSpawn => 55,
        Raw::ThreadCall => 56,
        Raw::ThreadAlloc => 57,
        Raw::AtomicLoad32 => 58,
        Raw::AtomicStore32 => 59,
        Raw::AtomicLoad64 => 60,
        Raw::AtomicStore64 => 61,
        Raw::AtomicCas32 => 62,
        Raw::AtomicAdd32 => 63,
        Raw::FutexWait => 64,
        Raw::FutexWake => 65,
        Raw::CpuPause => 66,
        Raw::SqlSend => 67,
        Raw::SqlTake => 68,
        Raw::TelemetryEmit => 69,
        Raw::TelemetrySpanEnter => 70,
        Raw::TelemetrySpanExit => 71,
        Raw::ProcessRss => 72,
    });
}

fn decode_raw(r: &mut Decoder<'_>) -> Option<Raw> {
    match r.u8()? {
        0 => Some(Raw::Socket),
        1 => Some(Raw::Bind),
        2 => Some(Raw::Listen),
        3 => Some(Raw::Accept),
        4 => Some(Raw::Connect),
        5 => Some(Raw::GetSockName),
        6 => Some(Raw::SetSockOpt),
        7 => Some(Raw::SendTo),
        8 => Some(Raw::RecvFrom),
        9 => Some(Raw::RecvMsg),
        10 => Some(Raw::Close),
        11 => Some(Raw::ClockGetTime),
        12 => Some(Raw::NanoSleep),
        13 => Some(Raw::EpollCreate1),
        14 => Some(Raw::EpollCtl),
        15 => Some(Raw::EpollWait),
        16 => Some(Raw::Kqueue),
        17 => Some(Raw::Kevent),
        18 => Some(Raw::Now),
        19 => Some(Raw::OpenAt),
        20 => Some(Raw::Read),
        21 => Some(Raw::GetRandom),
        22 => Some(Raw::CloseQueue),
        23 => Some(Raw::PRead),
        24 => Some(Raw::PWrite),
        25 => Some(Raw::Write),
        26 => Some(Raw::LSeek),
        27 => Some(Raw::FChmod),
        28 => Some(Raw::FetchSend),
        29 => Some(Raw::FetchTake),
        30 => Some(Raw::CloseFile),
        31 => Some(Raw::Kind),
        32 => Some(Raw::ProcessRun),
        33 => Some(Raw::ProcessPipe),
        34 => Some(Raw::ProcessFork),
        35 => Some(Raw::ProcessExecve),
        36 => Some(Raw::ProcessWait4),
        37 => Some(Raw::ProcessExit),
        38 => Some(Raw::ProcessOpen),
        39 => Some(Raw::ProcessRead),
        40 => Some(Raw::ProcessWrite),
        41 => Some(Raw::ProcessClose),
        42 => Some(Raw::GpuRead),
        43 => Some(Raw::GpuWrite),
        44 => Some(Raw::GpuOpen),
        45 => Some(Raw::GpuClose),
        46 => Some(Raw::GpuGetenv),
        47 => Some(Raw::ProcessEnv),
        48 => Some(Raw::GpuState),
        49 => Some(Raw::GpuDlOpen),
        50 => Some(Raw::GpuDlSym),
        51 => Some(Raw::GpuCallC),
        52 => Some(Raw::GpuMtlDispatch),
        53 => Some(Raw::CpuCount),
        54 => Some(Raw::PoolState),
        55 => Some(Raw::ThreadSpawn),
        56 => Some(Raw::ThreadCall),
        57 => Some(Raw::ThreadAlloc),
        58 => Some(Raw::AtomicLoad32),
        59 => Some(Raw::AtomicStore32),
        60 => Some(Raw::AtomicLoad64),
        61 => Some(Raw::AtomicStore64),
        62 => Some(Raw::AtomicCas32),
        63 => Some(Raw::AtomicAdd32),
        64 => Some(Raw::FutexWait),
        65 => Some(Raw::FutexWake),
        66 => Some(Raw::CpuPause),
        67 => Some(Raw::SqlSend),
        68 => Some(Raw::SqlTake),
        69 => Some(Raw::TelemetryEmit),
        70 => Some(Raw::TelemetrySpanEnter),
        71 => Some(Raw::TelemetrySpanExit),
        72 => Some(Raw::ProcessRss),
        _ => None,
    }
}

fn encode_system(w: &mut Encoder, s: System) {
    match s {
        System::Write(Stream::Stdout) => w.u8(0),
        System::Write(Stream::Stderr) => w.u8(1),
        System::Allocate => w.u8(2),
        System::ArenaOpen => w.u8(3),
        System::ArenaClose => w.u8(4),
        System::TaskMark => w.u8(5),
        System::TaskRelease => w.u8(6),
        System::TaskFrame => w.u8(7),
        System::TaskFree => w.u8(8),
        System::TaskMove => w.u8(9),
        System::RegionNew => w.u8(10),
        System::RegionFree => w.u8(11),
        System::RegionMove => w.u8(12),
        System::RegionKeep => w.u8(13),
        System::Exit => w.u8(14),
        System::Fail => w.u8(15),
        System::Entropy => w.u8(16),
        System::Read => w.u8(17),
        System::Raw(raw) => {
            w.u8(18);
            encode_raw(w, raw);
        }
        System::Suspend => w.u8(19),
        System::Cancelled => w.u8(20),
        System::Unwinding => w.u8(21),
        System::Resume => w.u8(22),
        System::MmioWriteU8 => w.u8(23),
        System::MmioReadU8 => w.u8(24),
        System::MmioWriteU32 => w.u8(25),
        System::MmioReadU32 => w.u8(26),
        System::Halt => w.u8(27),
        System::Deallocate => w.u8(28),
        System::OwnedAlloc => w.u8(29),
        System::OwnedFree => w.u8(30),
        System::OwnedFreeze => w.u8(31),
        System::ParallelFor { worker, runner } => {
            w.u8(32);
            w.usize(worker);
            w.usize(runner);
        }
        System::ComponentImport(idx) => {
            w.u8(33);
            w.u32(idx);
        }
        System::CallIndirectC => w.u8(34),
    }
}

fn decode_system(r: &mut Decoder<'_>) -> Option<System> {
    match r.u8()? {
        0 => Some(System::Write(Stream::Stdout)),
        1 => Some(System::Write(Stream::Stderr)),
        2 => Some(System::Allocate),
        3 => Some(System::ArenaOpen),
        4 => Some(System::ArenaClose),
        5 => Some(System::TaskMark),
        6 => Some(System::TaskRelease),
        7 => Some(System::TaskFrame),
        8 => Some(System::TaskFree),
        9 => Some(System::TaskMove),
        10 => Some(System::RegionNew),
        11 => Some(System::RegionFree),
        12 => Some(System::RegionMove),
        13 => Some(System::RegionKeep),
        14 => Some(System::Exit),
        15 => Some(System::Fail),
        16 => Some(System::Entropy),
        17 => Some(System::Read),
        18 => Some(System::Raw(decode_raw(r)?)),
        19 => Some(System::Suspend),
        20 => Some(System::Cancelled),
        21 => Some(System::Unwinding),
        22 => Some(System::Resume),
        23 => Some(System::MmioWriteU8),
        24 => Some(System::MmioReadU8),
        25 => Some(System::MmioWriteU32),
        26 => Some(System::MmioReadU32),
        27 => Some(System::Halt),
        28 => Some(System::Deallocate),
        29 => Some(System::OwnedAlloc),
        30 => Some(System::OwnedFree),
        31 => Some(System::OwnedFreeze),
        32 => Some(System::ParallelFor {
            worker: r.usize()?,
            runner: r.usize()?,
        }),
        33 => Some(System::ComponentImport(r.u32()?)),
        34 => Some(System::CallIndirectC),
        _ => None,
    }
}

fn encode_op(w: &mut Encoder, op: &Op) {
    match op {
        Op::Constant(c) => {
            w.u8(0);
            encode_constant(w, *c);
        }
        Op::Binary { op, a, b, secret } => {
            w.u8(1);
            encode_binary(w, *op);
            w.usize(a.0);
            w.usize(b.0);
            w.bool(*secret);
        }
        Op::Compare { op, a, b, secret } => {
            w.u8(2);
            encode_compare(w, *op);
            w.usize(a.0);
            w.usize(b.0);
            w.bool(*secret);
        }
        Op::Overflows { op, signed, a, b } => {
            w.u8(3);
            encode_binary(w, *op);
            w.bool(*signed);
            w.usize(a.0);
            w.usize(b.0);
        }
        Op::FloatBinary { op, a, b } => {
            w.u8(4);
            encode_float_binary(w, *op);
            w.usize(a.0);
            w.usize(b.0);
        }
        Op::FloatFused { op, a, b, c } => {
            w.u8(5);
            encode_fused(w, *op);
            w.usize(a.0);
            w.usize(b.0);
            w.usize(c.0);
        }
        Op::FloatNegate(v) => {
            w.u8(6);
            w.usize(v.0);
        }
        Op::FloatSqrt(v) => {
            w.u8(7);
            w.usize(v.0);
        }
        Op::FloatRound { mode, value } => {
            w.u8(8);
            encode_rounding(w, *mode);
            w.usize(value.0);
        }
        Op::FloatBits(v) => {
            w.u8(9);
            w.usize(v.0);
        }
        Op::FloatFromBits(v) => {
            w.u8(10);
            w.usize(v.0);
        }
        Op::FloatCompare { op, a, b } => {
            w.u8(11);
            encode_float_compare(w, *op);
            w.usize(a.0);
            w.usize(b.0);
        }
        Op::FloatFromInt { signed, value } => {
            w.u8(12);
            w.bool(*signed);
            w.usize(value.0);
        }
        Op::IntFromFloat { signed, value } => {
            w.u8(13);
            w.bool(*signed);
            w.usize(value.0);
        }
        Op::FloatResize(v) => {
            w.u8(14);
            w.usize(v.0);
        }
        Op::VectorBinary { op, a, b } => {
            w.u8(15);
            encode_binary(w, *op);
            w.usize(a.0);
            w.usize(b.0);
        }
        Op::VectorFloatBinary { op, a, b } => {
            w.u8(16);
            encode_float_binary(w, *op);
            w.usize(a.0);
            w.usize(b.0);
        }
        Op::VectorFloatFused { op, a, b, c } => {
            w.u8(17);
            encode_fused(w, *op);
            w.usize(a.0);
            w.usize(b.0);
            w.usize(c.0);
        }
        Op::VectorCompare { op, signed, a, b } => {
            w.u8(18);
            encode_relation(w, *op);
            w.bool(*signed);
            w.usize(a.0);
            w.usize(b.0);
        }
        Op::VectorFloatCompare { op, a, b } => {
            w.u8(19);
            encode_float_compare(w, *op);
            w.usize(a.0);
            w.usize(b.0);
        }
        Op::VectorChoose {
            mask,
            then,
            otherwise,
        } => {
            w.u8(20);
            w.usize(mask.0);
            w.usize(then.0);
            w.usize(otherwise.0);
        }
        Op::VectorSplat(v) => {
            w.u8(21);
            w.usize(v.0);
        }
        Op::VectorExtract { vector, lane } => {
            w.u8(22);
            w.usize(vector.0);
            w.u8(*lane);
        }
        Op::VectorInsert {
            vector,
            lane,
            value,
        } => {
            w.u8(23);
            w.usize(vector.0);
            w.u8(*lane);
            w.usize(value.0);
        }
        Op::VectorSum(v) => {
            w.u8(24);
            w.usize(v.0);
        }
        Op::VectorFirstSet(v) => {
            w.u8(25);
            w.usize(v.0);
        }
        Op::Widen { signed, value } => {
            w.u8(26);
            w.bool(*signed);
            w.usize(value.0);
        }
        Op::Narrow(v) => {
            w.u8(27);
            w.usize(v.0);
        }
        Op::Choose {
            on,
            then,
            otherwise,
            secret,
        } => {
            w.u8(28);
            w.usize(on.0);
            w.usize(then.0);
            w.usize(otherwise.0);
            w.bool(*secret);
        }
        Op::Frame { bytes } => {
            w.u8(29);
            w.u64(*bytes);
        }
        Op::Load { ty, address } => {
            w.u8(30);
            encode_type(w, *ty);
            w.usize(address.0);
        }
        Op::Store { ty, address, value } => {
            w.u8(31);
            encode_type(w, *ty);
            w.usize(address.0);
            w.usize(value.0);
        }
        Op::Call { function, args } => {
            w.u8(32);
            w.usize(*function);
            w.slice(args, |w, &v| w.usize(v.0));
        }
        Op::System { call, args } => {
            w.u8(33);
            encode_system(w, *call);
            w.slice(args, |w, &v| w.usize(v.0));
        }
        Op::Swizzle { values, indices } => {
            w.u8(34);
            w.slice(values, |w, &v| w.usize(v.0));
            w.bytes(indices);
        }
    }
}

fn decode_op(r: &mut Decoder<'_>) -> Option<Op> {
    match r.u8()? {
        0 => Some(Op::Constant(decode_constant(r)?)),
        1 => Some(Op::Binary {
            op: decode_binary(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
            secret: r.bool()?,
        }),
        2 => Some(Op::Compare {
            op: decode_compare(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
            secret: r.bool()?,
        }),
        3 => Some(Op::Overflows {
            op: decode_binary(r)?,
            signed: r.bool()?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
        }),
        4 => Some(Op::FloatBinary {
            op: decode_float_binary(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
        }),
        5 => Some(Op::FloatFused {
            op: decode_fused(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
            c: Value(r.usize()?),
        }),
        6 => Some(Op::FloatNegate(Value(r.usize()?))),
        7 => Some(Op::FloatSqrt(Value(r.usize()?))),
        8 => Some(Op::FloatRound {
            mode: decode_rounding(r)?,
            value: Value(r.usize()?),
        }),
        9 => Some(Op::FloatBits(Value(r.usize()?))),
        10 => Some(Op::FloatFromBits(Value(r.usize()?))),
        11 => Some(Op::FloatCompare {
            op: decode_float_compare(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
        }),
        12 => Some(Op::FloatFromInt {
            signed: r.bool()?,
            value: Value(r.usize()?),
        }),
        13 => Some(Op::IntFromFloat {
            signed: r.bool()?,
            value: Value(r.usize()?),
        }),
        14 => Some(Op::FloatResize(Value(r.usize()?))),
        15 => Some(Op::VectorBinary {
            op: decode_binary(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
        }),
        16 => Some(Op::VectorFloatBinary {
            op: decode_float_binary(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
        }),
        17 => Some(Op::VectorFloatFused {
            op: decode_fused(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
            c: Value(r.usize()?),
        }),
        18 => Some(Op::VectorCompare {
            op: decode_relation(r)?,
            signed: r.bool()?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
        }),
        19 => Some(Op::VectorFloatCompare {
            op: decode_float_compare(r)?,
            a: Value(r.usize()?),
            b: Value(r.usize()?),
        }),
        20 => Some(Op::VectorChoose {
            mask: Value(r.usize()?),
            then: Value(r.usize()?),
            otherwise: Value(r.usize()?),
        }),
        21 => Some(Op::VectorSplat(Value(r.usize()?))),
        22 => Some(Op::VectorExtract {
            vector: Value(r.usize()?),
            lane: r.u8()?,
        }),
        23 => Some(Op::VectorInsert {
            vector: Value(r.usize()?),
            lane: r.u8()?,
            value: Value(r.usize()?),
        }),
        24 => Some(Op::VectorSum(Value(r.usize()?))),
        25 => Some(Op::VectorFirstSet(Value(r.usize()?))),
        26 => Some(Op::Widen {
            signed: r.bool()?,
            value: Value(r.usize()?),
        }),
        27 => Some(Op::Narrow(Value(r.usize()?))),
        28 => Some(Op::Choose {
            on: Value(r.usize()?),
            then: Value(r.usize()?),
            otherwise: Value(r.usize()?),
            secret: r.bool()?,
        }),
        29 => Some(Op::Frame { bytes: r.u64()? }),
        30 => Some(Op::Load {
            ty: decode_type(r)?,
            address: Value(r.usize()?),
        }),
        31 => Some(Op::Store {
            ty: decode_type(r)?,
            address: Value(r.usize()?),
            value: Value(r.usize()?),
        }),
        32 => Some(Op::Call {
            function: r.usize()?,
            args: r.vec(|r| Some(Value(r.usize()?)))?,
        }),
        33 => Some(Op::System {
            call: decode_system(r)?,
            args: r.vec(|r| Some(Value(r.usize()?)))?,
        }),
        34 => Some(Op::Swizzle {
            values: r.vec(|r| Some(Value(r.usize()?)))?,
            indices: r.bytes()?,
        }),
        _ => None,
    }
}
