//! Binary serialization for `scalar::Program` and `check::Checked`.
//!
//! `scalar::Place` holds process-local interned `u32` IDs from `scalar::names`,
//! so we emit a deduplicated string table at the front of each encoded program
//! and re-intern every name on decode. That preserves exact `--map` output
//! across processes while keeping each instruction's place compact.

use std::collections::BTreeSet;

use crate::check::{Checked, Hole};
use crate::scalar::Program;
pub(crate) use smith_scalar::scalar_codec::{decode_errors, encode_errors};
use smith_scalar::scalar_codec::{decode_program, encode_program};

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
