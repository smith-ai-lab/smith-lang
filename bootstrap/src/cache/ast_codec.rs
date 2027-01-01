//! Binary serialization for parsed Smith ASTs (`parser::File`), `std/` module
//! outlines and pieces, prelude items, and cached user modules with verified
//! proof spans.
//!
//! User modules normalize `Pos.line` by subtracting `slot * STEP` on encode
//! and adding the new build's `slot * STEP` on decode, so a cached module hits
//! regardless of import order or module slot assignment.

use crate::diag::Pos;
use crate::parser::outline::{Kind as PieceKind, Piece};
use crate::parser::{
    Arg, ArithOp, Arm, ArraySize, Bound, Call, Derive, EffectDef, Enum, Expr, Field, File, For,
    Form, Function, Generic, Impl, Lambda, Listed, Loop, Match, Over, Param, Part, Pattern,
    Qualified, Range, Stmt, Struct, Trait, Type, UnitDef, UnitExpr, Use, Without,
};

use super::codec::{Decoder, Encoder};

/// Cached user `.smith` module: parsed AST, its pre-encoded normalized AST
/// bytes (so callers never need to retain `Arc` clones across `check_file`),
/// plus shifted `(start, end)` spans of functions and `impl`s whose bodies
/// were already verified with zero errors.
pub(crate) struct CachedUserModule {
    pub(crate) file: File,
    pub(crate) encoded_file: Vec<u8>,
    pub(crate) verified_spans: Vec<(Pos, Pos)>,
}

/// Cached built-in `std/` module: outline pieces, aliases, traits,
/// cached `base_uses_template` flag (when computed by `values.rs`), and
/// pre-encoded `File` bytes per piece index decoded lazily on demand.
pub(crate) struct CachedStdDisk {
    pub(crate) pieces: Vec<Piece>,
    pub(crate) aliases: Vec<(String, String)>,
    pub(crate) traits: Vec<String>,
    pub(crate) base_uses_template: Option<bool>,
    pub(crate) parsed: Vec<(usize, Vec<u8>)>,
}

/// Cached built-in `std/prelude.smith` items: pre-encoded declarations,
/// numeric traits, and `impl`s decoded lazily on demand.
pub(crate) struct CachedPreludeDisk {
    pub(crate) declarations: Option<Vec<u8>>,
    pub(crate) numeric: Vec<(usize, Vec<u8>)>,
    pub(crate) impls: Vec<(usize, Vec<u8>)>,
}

/// Encodes a single `File` into compact binary bytes.
pub(crate) fn encode_file_bytes(file: &File) -> Vec<u8> {
    let mut w = Encoder::new();
    encode_file(&mut w, file);
    w.buf
}

/// Decodes a single `File` from compact binary bytes.
pub(crate) fn decode_file_bytes(bytes: &[u8]) -> Option<File> {
    let mut r = Decoder::new(bytes);
    let file = decode_file(&mut r)?;
    if !r.is_finished() {
        return None;
    }
    Some(file)
}

/// Encodes a single `Impl` into compact binary bytes.
pub(crate) fn encode_impl_bytes(im: &Impl) -> Vec<u8> {
    let mut w = Encoder::new();
    encode_impl(&mut w, im);
    w.buf
}

/// Decodes a single `Impl` from compact binary bytes.
pub(crate) fn decode_impl_bytes(bytes: &[u8]) -> Option<Impl> {
    let mut r = Decoder::new(bytes);
    let im = decode_impl(&mut r)?;
    if !r.is_finished() {
        return None;
    }
    Some(im)
}

/// Encodes a parsed user module `File` normalized by subtracting `line_subtract`.
pub(crate) fn encode_file_normalized(file: &File, line_subtract: usize) -> Vec<u8> {
    let mut w = Encoder::with_line_subtract(line_subtract);
    encode_file(&mut w, file);
    w.buf
}

/// Appends unshifted `verified_spans` to pre-encoded normalized `File` bytes.
pub(crate) fn encode_user_module_from_encoded(
    encoded_file: &[u8],
    verified_spans: &[(Pos, Pos)],
) -> Vec<u8> {
    let mut w = Encoder::new();
    w.buf
        .reserve(encoded_file.len() + verified_spans.len() * 8 + 8);
    w.buf.extend_from_slice(encoded_file);
    w.slice(verified_spans, |w, &(s, e)| {
        w.pos(s);
        w.pos(e);
    });
    w.buf
}

pub(crate) fn decode_user_module(bytes: &[u8], line_add: usize) -> Option<CachedUserModule> {
    let mut r = Decoder::with_line_add(bytes, line_add);
    let file = decode_file(&mut r)?;
    let file_end = r.position();
    // Shift verified spans into this compilation's module slot too.
    let verified_spans = r.vec(|r| Some((r.pos()?, r.pos()?)))?;
    if !r.is_finished() {
        return None;
    }
    Some(CachedUserModule {
        file,
        encoded_file: bytes[..file_end].to_vec(),
        verified_spans,
    })
}

pub(crate) fn encode_std_disk(data: &CachedStdDisk) -> Vec<u8> {
    let mut w = Encoder::new();
    w.slice(&data.pieces, encode_piece);
    w.slice(&data.aliases, |w, (a, m)| {
        w.str(a);
        w.str(m);
    });
    w.slice(&data.traits, |w, t| w.str(t));
    w.opt(&data.base_uses_template, |w, &b| w.bool(b));
    w.slice(&data.parsed, |w, (at, raw)| {
        w.usize(*at);
        w.bytes(raw);
    });
    w.buf
}

pub(crate) fn decode_std_disk(bytes: &[u8]) -> Option<CachedStdDisk> {
    let mut r = Decoder::new(bytes);
    let pieces = r.vec(decode_piece)?;
    let aliases = r.vec(|r| Some((r.string()?, r.string()?)))?;
    let traits = r.vec(Decoder::string)?;
    let base_uses_template = r.opt(Decoder::bool)?;
    let parsed = r.vec(|r| Some((r.usize()?, r.bytes()?)))?;
    if !r.is_finished() {
        return None;
    }
    Some(CachedStdDisk {
        pieces,
        aliases,
        traits,
        base_uses_template,
        parsed,
    })
}

pub(crate) fn encode_prelude_disk(data: &CachedPreludeDisk) -> Vec<u8> {
    let mut w = Encoder::new();
    w.opt(&data.declarations, |w, raw| w.bytes(raw));
    w.slice(&data.numeric, |w, (i, raw)| {
        w.usize(*i);
        w.bytes(raw);
    });
    w.slice(&data.impls, |w, (i, raw)| {
        w.usize(*i);
        w.bytes(raw);
    });
    w.buf
}

pub(crate) fn decode_prelude_disk(bytes: &[u8]) -> Option<CachedPreludeDisk> {
    let mut r = Decoder::new(bytes);
    let declarations = r.opt(Decoder::bytes)?;
    let numeric = r.vec(|r| Some((r.usize()?, r.bytes()?)))?;
    let impls = r.vec(|r| Some((r.usize()?, r.bytes()?)))?;
    if !r.is_finished() {
        return None;
    }
    Some(CachedPreludeDisk {
        declarations,
        numeric,
        impls,
    })
}

fn encode_piece(w: &mut Encoder, p: &Piece) {
    w.u8(match p.kind {
        PieceKind::Use => 0,
        PieceKind::Fn => 1,
        PieceKind::Struct => 2,
        PieceKind::Enum => 3,
        PieceKind::Trait => 4,
        PieceKind::Effect => 5,
        PieceKind::Without => 6,
        PieceKind::Impl => 7,
        PieceKind::Derive => 8,
        PieceKind::Unit => 9,
    });
    w.bool(p.public);
    w.usize(p.name.0);
    w.usize(p.name.1);
    w.usize(p.text.0);
    w.usize(p.text.1);
    w.usize(p.line);
}

fn decode_piece(r: &mut Decoder<'_>) -> Option<Piece> {
    let kind = match r.u8()? {
        0 => PieceKind::Use,
        1 => PieceKind::Fn,
        2 => PieceKind::Struct,
        3 => PieceKind::Enum,
        4 => PieceKind::Trait,
        5 => PieceKind::Effect,
        6 => PieceKind::Without,
        7 => PieceKind::Impl,
        8 => PieceKind::Derive,
        9 => PieceKind::Unit,
        _ => return None,
    };
    let public = r.bool()?;
    let name = (r.usize()?, r.usize()?);
    let text = (r.usize()?, r.usize()?);
    let line = r.usize()?;
    Some(Piece {
        kind,
        public,
        name,
        text,
        line,
    })
}

fn encode_file(w: &mut Encoder, f: &File) {
    w.slice(&f.functions, |w, x| encode_function(w, x));
    w.slice(&f.structs, |w, x| encode_struct(w, x));
    w.slice(&f.enums, |w, x| encode_enum(w, x));
    w.slice(&f.traits, |w, x| encode_trait(w, x));
    w.slice(&f.effects, encode_effect);
    w.slice(&f.units, |w, x| encode_unit_def(w, x));
    w.slice(&f.impls, |w, x| encode_impl(w, x));
    w.slice(&f.withouts, encode_without);
    w.slice(&f.derives, encode_derive);
    w.slice(&f.uses, encode_use);
    w.slice(&f.exports, |w, s| w.str(s));
    // Sort `written` so encoding is deterministic across runs.
    let mut written: Vec<&str> = f.written.iter().map(String::as_str).collect();
    written.sort_unstable();
    w.slice(&written, |w, s| w.str(s));
    w.slice(&f.idents, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    w.bool(f.floats);
    w.slice(&f.qualified, encode_qualified);
    w.slice(&f.unbuilt, |w, e| w.error(e));
    w.slice(&f.args, |w, (p, s, c)| {
        w.pos(*p);
        w.str(s);
        w.str(c);
    });
    w.slice(&f.abouts, |w, (a, b)| {
        w.str(a);
        w.str(b);
    });
}

fn decode_file(r: &mut Decoder<'_>) -> Option<File> {
    let functions = r.arc_vec(decode_function)?;
    let structs = r.arc_vec(decode_struct)?;
    let enums = r.arc_vec(decode_enum)?;
    let traits = r.arc_vec(decode_trait)?;
    let effects = r.vec(decode_effect)?;
    let units = r.arc_vec(decode_unit_def)?;
    let impls = r.arc_vec(decode_impl)?;
    let withouts = r.vec(decode_without)?;
    let derives = r.vec(decode_derive)?;
    let uses = r.vec(decode_use)?;
    let exports = r.vec(Decoder::string)?;
    let written = r.hash_set(Decoder::string)?;
    let idents = r.vec(|r| Some((r.string()?, r.pos()?)))?;
    let floats = r.bool()?;
    let qualified = r.vec(decode_qualified)?;
    let unbuilt = r.vec(Decoder::error)?;
    let args = r.vec(|r| Some((r.pos()?, r.string()?, r.string()?)))?;
    let abouts = r.vec(|r| Some((r.string()?, r.string()?)))?;
    Some(File {
        modules: Vec::new(),
        functions,
        structs,
        enums,
        traits,
        effects,
        units,
        impls,
        withouts,
        derives,
        uses,
        exports,
        written,
        idents,
        floats,
        qualified,
        unbuilt,
        args,
        abouts,
        text: None,
    })
}

fn encode_qualified(w: &mut Encoder, q: &Qualified) {
    w.str(&q.module);
    w.str(&q.written.0);
    w.pos(q.written.1);
    w.str(&q.name.0);
    w.pos(q.name.1);
}

fn decode_qualified(r: &mut Decoder<'_>) -> Option<Qualified> {
    let module = r.string()?;
    let written = (r.string()?, r.pos()?);
    let name = (r.string()?, r.pos()?);
    Some(Qualified {
        module,
        written,
        name,
    })
}

fn encode_use(w: &mut Encoder, u: &Use) {
    w.pos(u.pos);
    w.slice(&u.module, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    w.opt(&u.alias, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    w.bool(u.listed);
    w.slice(&u.names, encode_listed);
}

fn decode_use(r: &mut Decoder<'_>) -> Option<Use> {
    let pos = r.pos()?;
    let module = r.vec(|r| Some((r.string()?, r.pos()?)))?;
    let alias = r.opt(|r| Some((r.string()?, r.pos()?)))?;
    let listed = r.bool()?;
    let names = r.vec(decode_listed)?;
    Some(Use {
        pos,
        module,
        alias,
        listed,
        names,
    })
}

fn encode_listed(w: &mut Encoder, l: &Listed) {
    w.str(&l.name);
    w.pos(l.pos);
    w.opt(&l.alias, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
}

fn decode_listed(r: &mut Decoder<'_>) -> Option<Listed> {
    let name = r.string()?;
    let pos = r.pos()?;
    let alias = r.opt(|r| Some((r.string()?, r.pos()?)))?;
    Some(Listed { name, pos, alias })
}

fn encode_generic(w: &mut Encoder, g: &Generic) {
    w.str(&g.name);
    w.pos(g.pos);
    w.opt(&g.out, |w, &p| w.pos(p));
    w.opt(&g.bound, encode_type);
    w.opt(&g.default, encode_type);
}

fn decode_generic(r: &mut Decoder<'_>) -> Option<Generic> {
    let name = r.string()?;
    let pos = r.pos()?;
    let out = r.opt(Decoder::pos)?;
    let bound = r.opt(decode_type)?;
    let default = r.opt(decode_type)?;
    Some(Generic {
        name,
        pos,
        out,
        bound,
        default,
    })
}

fn encode_function(w: &mut Encoder, f: &Function) {
    w.str(&f.name);
    w.pos(f.pos);
    w.slice(&f.generics, encode_generic);
    w.slice(&f.params, encode_param);
    w.opt(&f.result, encode_type);
    w.opt(&f.result_name, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    w.slice(&f.effects, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    w.slice(&f.requires, encode_expr);
    w.slice(&f.needs, encode_expr);
    w.slice(&f.notes, |w, (p, s)| {
        w.pos(*p);
        w.str(s);
    });
    w.slice(&f.ensures, encode_expr);
    w.slice(&f.decreases, encode_expr);
    w.slice(&f.body, encode_stmt);
    w.pos(f.end);
}

fn decode_function(r: &mut Decoder<'_>) -> Option<Function> {
    let name = r.string()?;
    let pos = r.pos()?;
    let generics = r.vec(decode_generic)?;
    let params = r.vec(decode_param)?;
    let result = r.opt(decode_type)?;
    let result_name = r.opt(|r| Some((r.string()?, r.pos()?)))?;
    let effects = r.vec(|r| Some((r.string()?, r.pos()?)))?;
    let requires = r.vec(decode_expr)?;
    let needs = r.vec(decode_expr)?;
    let notes = r.vec(|r| Some((r.pos()?, r.string()?)))?;
    let ensures = r.vec(decode_expr)?;
    let decreases = r.vec(decode_expr)?;
    let body = r.vec(decode_stmt)?;
    let end = r.pos()?;
    Some(Function {
        name,
        pos,
        generics,
        params,
        result,
        result_name,
        effects,
        requires,
        needs,
        notes,
        ensures,
        decreases,
        body,
        end,
    })
}

fn encode_param(w: &mut Encoder, p: &Param) {
    w.str(&p.name);
    w.pos(p.pos);
    encode_type(w, &p.ty);
    w.opt(&p.default, encode_expr);
    w.bool(p.take);
    w.bool(p.mutable);
    w.slice(&p.takes, |w, &b| w.bool(b));
    w.slice(&p.muts, |w, &b| w.bool(b));
    w.slice(&p.effects, |w, (s, pos)| {
        w.str(s);
        w.pos(*pos);
    });
    w.bool(p.by_name);
}

fn decode_param(r: &mut Decoder<'_>) -> Option<Param> {
    let name = r.string()?;
    let pos = r.pos()?;
    let ty = decode_type(r)?;
    let default = r.opt(decode_expr)?;
    let take = r.bool()?;
    let mutable = r.bool()?;
    let takes = r.vec(Decoder::bool)?;
    let muts = r.vec(Decoder::bool)?;
    let effects = r.vec(|r| Some((r.string()?, r.pos()?)))?;
    let by_name = r.bool()?;
    Some(Param {
        name,
        pos,
        ty,
        default,
        take,
        mutable,
        takes,
        muts,
        effects,
        by_name,
    })
}

fn encode_struct(w: &mut Encoder, s: &Struct) {
    w.str(&s.name);
    w.pos(s.pos);
    w.slice(&s.generics, encode_generic);
    w.slice(&s.fields, encode_field);
    w.opt(&s.alias, encode_type);
}

fn decode_struct(r: &mut Decoder<'_>) -> Option<Struct> {
    let name = r.string()?;
    let pos = r.pos()?;
    let generics = r.vec(decode_generic)?;
    let fields = r.vec(decode_field)?;
    let alias = r.opt(decode_type)?;
    Some(Struct {
        name,
        pos,
        generics,
        fields,
        alias,
    })
}

fn encode_field(w: &mut Encoder, f: &Field) {
    w.str(&f.name);
    w.pos(f.pos);
    encode_type(w, &f.ty);
    w.opt(&f.function, encode_type);
    w.opt(&f.default, encode_expr);
    w.opt(&f.public, |w, &p| w.pos(p));
}

fn decode_field(r: &mut Decoder<'_>) -> Option<Field> {
    let name = r.string()?;
    let pos = r.pos()?;
    let ty = decode_type(r)?;
    let function = r.opt(decode_type)?;
    let default = r.opt(decode_expr)?;
    let public = r.opt(Decoder::pos)?;
    Some(Field {
        name,
        pos,
        ty,
        function,
        default,
        public,
    })
}

fn encode_enum(w: &mut Encoder, e: &Enum) {
    w.str(&e.name);
    w.pos(e.pos);
    w.slice(&e.generics, encode_generic);
    w.slice(&e.cases, |w, c| {
        w.str(&c.name);
        w.pos(c.pos);
        w.opt(&c.ty, encode_type);
    });
}

fn decode_enum(r: &mut Decoder<'_>) -> Option<Enum> {
    let name = r.string()?;
    let pos = r.pos()?;
    let generics = r.vec(decode_generic)?;
    let cases = r.vec(|r| {
        Some(crate::parser::CaseDef {
            name: r.string()?,
            pos: r.pos()?,
            ty: r.opt(decode_type)?,
        })
    })?;
    Some(Enum {
        name,
        pos,
        generics,
        cases,
    })
}

fn encode_trait(w: &mut Encoder, t: &Trait) {
    w.str(&t.name);
    w.pos(t.pos);
    w.slice(&t.generics, encode_generic);
    w.slice(&t.requires, encode_expr);
    w.slice(&t.functions, encode_function);
}

fn decode_trait(r: &mut Decoder<'_>) -> Option<Trait> {
    let name = r.string()?;
    let pos = r.pos()?;
    let generics = r.vec(decode_generic)?;
    let requires = r.vec(decode_expr)?;
    let functions = r.vec(decode_function)?;
    Some(Trait {
        name,
        pos,
        generics,
        requires,
        functions,
    })
}

fn encode_effect(w: &mut Encoder, e: &EffectDef) {
    w.str(&e.name);
    w.pos(e.pos);
    w.slice(&e.operations, |w, s| w.str(s));
    w.slice(&e.public, |w, p| w.opt(p, |w, &pos| w.pos(pos)));
    w.opt(&e.group, |w, g| {
        w.slice(g, |w, (s, p)| {
            w.str(s);
            w.pos(*p);
        });
    });
}

fn decode_effect(r: &mut Decoder<'_>) -> Option<EffectDef> {
    let name = r.string()?;
    let pos = r.pos()?;
    let operations = r.vec(Decoder::string)?;
    let public = r.vec(|r| r.opt(Decoder::pos))?;
    let group = r.opt(|r| r.vec(|r| Some((r.string()?, r.pos()?))))?;
    Some(EffectDef {
        name,
        pos,
        operations,
        public,
        group,
    })
}

fn encode_impl(w: &mut Encoder, im: &Impl) {
    w.slice(&im.generics, encode_generic);
    w.str(&im.name);
    w.pos(im.pos);
    w.slice(&im.args, encode_type);
    w.slice(&im.requires, encode_expr);
    w.slice(&im.functions, encode_function);
}

fn decode_impl(r: &mut Decoder<'_>) -> Option<Impl> {
    let generics = r.vec(decode_generic)?;
    let name = r.string()?;
    let pos = r.pos()?;
    let args = r.vec(decode_type)?;
    let requires = r.vec(decode_expr)?;
    let functions = r.vec(decode_function)?;
    Some(Impl {
        generics,
        name,
        pos,
        args,
        requires,
        functions,
    })
}

fn encode_without(w: &mut Encoder, wo: &Without) {
    w.pos(wo.pos);
    w.str(&wo.name);
    w.pos(wo.name_pos);
    w.str(&wo.ty);
    w.pos(wo.ty_pos);
}

fn decode_without(r: &mut Decoder<'_>) -> Option<Without> {
    Some(Without {
        pos: r.pos()?,
        name: r.string()?,
        name_pos: r.pos()?,
        ty: r.string()?,
        ty_pos: r.pos()?,
    })
}

fn encode_derive(w: &mut Encoder, d: &Derive) {
    w.pos(d.pos);
    w.str(&d.name);
    w.pos(d.name_pos);
    w.str(&d.ty);
    w.pos(d.ty_pos);
}

fn decode_derive(r: &mut Decoder<'_>) -> Option<Derive> {
    Some(Derive {
        pos: r.pos()?,
        name: r.string()?,
        name_pos: r.pos()?,
        ty: r.string()?,
        ty_pos: r.pos()?,
    })
}

fn encode_unit_def(w: &mut Encoder, u: &UnitDef) {
    w.str(&u.name);
    w.pos(u.pos);
    w.opt(&u.expr, encode_unit_expr);
}

fn decode_unit_def(r: &mut Decoder<'_>) -> Option<UnitDef> {
    let name = r.string()?;
    let pos = r.pos()?;
    let expr = r.opt(decode_unit_expr)?;
    Some(UnitDef { name, pos, expr })
}

fn encode_unit_expr(w: &mut Encoder, u: &UnitExpr) {
    match u {
        UnitExpr::One(p) => {
            w.u8(0);
            w.pos(*p);
        }
        UnitExpr::Name(n, p) => {
            w.u8(1);
            w.str(n);
            w.pos(*p);
        }
        UnitExpr::Scale {
            num,
            den,
            inner,
            pos,
        } => {
            w.u8(2);
            w.u128(*num);
            w.u128(*den);
            encode_unit_expr(w, inner);
            w.pos(*pos);
        }
        UnitExpr::Mul(a, b, p) => {
            w.u8(3);
            encode_unit_expr(w, a);
            encode_unit_expr(w, b);
            w.pos(*p);
        }
        UnitExpr::Div(a, b, p) => {
            w.u8(4);
            encode_unit_expr(w, a);
            encode_unit_expr(w, b);
            w.pos(*p);
        }
        UnitExpr::Pow(base, exp, p) => {
            w.u8(5);
            encode_unit_expr(w, base);
            w.i128(i128::from(*exp));
            w.pos(*p);
        }
    }
}

fn decode_unit_expr(r: &mut Decoder<'_>) -> Option<UnitExpr> {
    match r.u8()? {
        0 => Some(UnitExpr::One(r.pos()?)),
        1 => Some(UnitExpr::Name(r.string()?, r.pos()?)),
        2 => Some(UnitExpr::Scale {
            num: r.u128()?,
            den: r.u128()?,
            inner: Box::new(decode_unit_expr(r)?),
            pos: r.pos()?,
        }),
        3 => Some(UnitExpr::Mul(
            Box::new(decode_unit_expr(r)?),
            Box::new(decode_unit_expr(r)?),
            r.pos()?,
        )),
        4 => Some(UnitExpr::Div(
            Box::new(decode_unit_expr(r)?),
            Box::new(decode_unit_expr(r)?),
            r.pos()?,
        )),
        5 => Some(UnitExpr::Pow(
            Box::new(decode_unit_expr(r)?),
            i32::try_from(r.i128()?).ok()?,
            r.pos()?,
        )),
        _ => None,
    }
}

fn encode_type(w: &mut Encoder, t: &Type) {
    w.str(&t.name);
    w.pos(t.pos);
    w.slice(&t.args, encode_type);
    w.bool(t.function);
    w.opt(&t.range, |w, (a, b)| {
        encode_bound(w, a);
        encode_bound(w, b);
    });
    w.opt(&t.statement, |w, e| encode_expr(w, e));
    w.slice(&t.sizes, |w, s| match s {
        ArraySize::Const(n) => {
            w.u8(0);
            w.u64(*n);
        }
        ArraySize::Var(name) => {
            w.u8(1);
            w.str(name);
        }
    });
    w.slice(&t.param_names, |w, n| w.opt(n, |w, s| w.str(s)));
    w.opt(&t.unit, |w, u| encode_unit_expr(w, u));
}

fn decode_type(r: &mut Decoder<'_>) -> Option<Type> {
    let name = r.string()?;
    let pos = r.pos()?;
    let args = r.vec(decode_type)?;
    let function = r.bool()?;
    let range = r.opt(|r| Some((decode_bound(r)?, decode_bound(r)?)))?;
    let statement = r.opt(|r| Some(Box::new(decode_expr(r)?)))?;
    let sizes = r.vec(|r| match r.u8()? {
        0 => Some(ArraySize::Const(r.u64()?)),
        1 => Some(ArraySize::Var(r.string()?)),
        _ => None,
    })?;
    let param_names = r.vec(|r| r.opt(Decoder::string))?;
    let unit = r.opt(|r| Some(Box::new(decode_unit_expr(r)?)))?;
    Some(Type {
        name,
        pos,
        args,
        function,
        range,
        statement,
        sizes,
        param_names,
        unit,
    })
}

fn encode_bound(w: &mut Encoder, b: &Bound) {
    match b {
        Bound::Number(n) => {
            w.u8(0);
            w.i128(*n);
        }
        Bound::Name(s) => {
            w.u8(1);
            w.str(s);
        }
        Bound::Size(s) => {
            w.u8(2);
            w.str(s);
        }
    }
}

fn decode_bound(r: &mut Decoder<'_>) -> Option<Bound> {
    match r.u8()? {
        0 => Some(Bound::Number(r.i128()?)),
        1 => Some(Bound::Name(r.string()?)),
        2 => Some(Bound::Size(r.string()?)),
        _ => None,
    }
}

fn encode_stmt(w: &mut Encoder, s: &Stmt) {
    match s {
        Stmt::Define {
            name,
            pos,
            ty,
            var,
            value,
        } => {
            w.u8(0);
            w.str(name);
            w.pos(*pos);
            w.opt(ty, encode_type);
            w.bool(*var);
            encode_expr(w, value);
        }
        Stmt::Assign {
            name,
            pos,
            fields,
            at,
            value,
        } => {
            w.u8(1);
            w.str(name);
            w.pos(*pos);
            w.slice(fields, |w, (s, p)| {
                w.str(s);
                w.pos(*p);
            });
            w.opt(at, |w, pair| {
                encode_expr(w, &pair.0);
                encode_expr(w, &pair.1);
            });
            encode_expr(w, value);
        }
        Stmt::Destructure { pattern, ty, value } => {
            w.u8(2);
            encode_pattern(w, pattern);
            w.opt(ty, encode_type);
            encode_expr(w, value);
        }
        Stmt::Expr(e) => {
            w.u8(3);
            encode_expr(w, e);
        }
    }
}

fn decode_stmt(r: &mut Decoder<'_>) -> Option<Stmt> {
    match r.u8()? {
        0 => Some(Stmt::Define {
            name: r.string()?,
            pos: r.pos()?,
            ty: r.opt(decode_type)?,
            var: r.bool()?,
            value: decode_expr(r)?,
        }),
        1 => Some(Stmt::Assign {
            name: r.string()?,
            pos: r.pos()?,
            fields: r.vec(|r| Some((r.string()?, r.pos()?)))?,
            at: r.opt(|r| Some(Box::new((decode_expr(r)?, decode_expr(r)?))))?,
            value: decode_expr(r)?,
        }),
        2 => Some(Stmt::Destructure {
            pattern: decode_pattern(r)?,
            ty: r.opt(decode_type)?,
            value: decode_expr(r)?,
        }),
        3 => Some(Stmt::Expr(decode_expr(r)?)),
        _ => None,
    }
}

fn encode_expr(w: &mut Encoder, e: &Expr) {
    match e {
        Expr::Unbuilt { pos } => {
            w.u8(0);
            w.pos(*pos);
        }
        Expr::Hole { name, pos } => {
            w.u8(1);
            w.str(name);
            w.pos(*pos);
        }
        Expr::Text { text, pos } => {
            w.u8(2);
            w.bytes(text);
            w.pos(*pos);
        }
        Expr::Number {
            text,
            magnitude,
            negative,
            pos,
        } => {
            w.u8(3);
            w.str(text);
            w.u128(*magnitude);
            w.bool(*negative);
            w.pos(*pos);
        }
        Expr::Float {
            text,
            negative,
            pos,
        } => {
            w.u8(4);
            w.str(text);
            w.bool(*negative);
            w.pos(*pos);
        }
        Expr::Interp { pos, parts } => {
            w.u8(5);
            w.pos(*pos);
            w.slice(parts, encode_part);
        }
        Expr::Name { name, pos } => {
            w.u8(6);
            w.str(name);
            w.pos(*pos);
        }
        Expr::Call(c) => {
            w.u8(7);
            encode_call(w, c);
        }
        Expr::Field { of, name, pos } => {
            w.u8(8);
            encode_expr(w, of);
            w.str(name);
            w.pos(*pos);
        }
        Expr::Case { name, pos, payload } => {
            w.u8(9);
            w.str(name);
            w.pos(*pos);
            w.opt(payload, |w, e| encode_expr(w, e));
        }
        Expr::Match(m) => {
            w.u8(10);
            encode_match(w, m);
        }
        Expr::Arith {
            op,
            left,
            right,
            op_pos,
        } => {
            w.u8(11);
            encode_arith_op(w, *op);
            encode_expr(w, left);
            encode_expr(w, right);
            w.pos(*op_pos);
        }
        Expr::Tuple { pos, items } => {
            w.u8(12);
            w.pos(*pos);
            w.slice(items, encode_expr);
        }
        Expr::Lambda(l) => {
            w.u8(13);
            encode_lambda(w, l);
        }
        Expr::List { pos, items } => {
            w.u8(14);
            w.pos(*pos);
            w.slice(items, encode_expr);
        }
        Expr::Index { of, index, pos } => {
            w.u8(15);
            encode_expr(w, of);
            encode_expr(w, index);
            w.pos(*pos);
        }
        Expr::Slice { of, from, to, pos } => {
            w.u8(16);
            encode_expr(w, of);
            w.opt(from, |w, e| encode_expr(w, e));
            w.opt(to, |w, e| encode_expr(w, e));
            w.pos(*pos);
        }
        Expr::Loop(l) => {
            w.u8(17);
            encode_loop(w, l);
        }
        Expr::For(f) => {
            w.u8(18);
            encode_for(w, f);
        }
        Expr::Break { pos } => {
            w.u8(19);
            w.pos(*pos);
        }
        Expr::Return { value, pos } => {
            w.u8(20);
            w.opt(value, |w, e| encode_expr(w, e));
            w.pos(*pos);
        }
    }
}

fn decode_expr(r: &mut Decoder<'_>) -> Option<Expr> {
    match r.u8()? {
        0 => Some(Expr::Unbuilt { pos: r.pos()? }),
        1 => Some(Expr::Hole {
            name: r.string()?,
            pos: r.pos()?,
        }),
        2 => Some(Expr::Text {
            text: r.bytes()?,
            pos: r.pos()?,
        }),
        3 => Some(Expr::Number {
            text: r.string()?,
            magnitude: r.u128()?,
            negative: r.bool()?,
            pos: r.pos()?,
        }),
        4 => Some(Expr::Float {
            text: r.string()?,
            negative: r.bool()?,
            pos: r.pos()?,
        }),
        5 => Some(Expr::Interp {
            pos: r.pos()?,
            parts: r.vec(decode_part)?,
        }),
        6 => Some(Expr::Name {
            name: r.string()?,
            pos: r.pos()?,
        }),
        7 => Some(Expr::Call(decode_call(r)?)),
        8 => Some(Expr::Field {
            of: Box::new(decode_expr(r)?),
            name: r.string()?,
            pos: r.pos()?,
        }),
        9 => Some(Expr::Case {
            name: r.string()?,
            pos: r.pos()?,
            payload: r.opt(|r| Some(Box::new(decode_expr(r)?)))?,
        }),
        10 => Some(Expr::Match(Box::new(decode_match(r)?))),
        11 => Some(Expr::Arith {
            op: decode_arith_op(r)?,
            left: Box::new(decode_expr(r)?),
            right: Box::new(decode_expr(r)?),
            op_pos: r.pos()?,
        }),
        12 => Some(Expr::Tuple {
            pos: r.pos()?,
            items: r.vec(decode_expr)?,
        }),
        13 => Some(Expr::Lambda(Box::new(decode_lambda(r)?))),
        14 => Some(Expr::List {
            pos: r.pos()?,
            items: r.vec(decode_expr)?,
        }),
        15 => Some(Expr::Index {
            of: Box::new(decode_expr(r)?),
            index: Box::new(decode_expr(r)?),
            pos: r.pos()?,
        }),
        16 => Some(Expr::Slice {
            of: Box::new(decode_expr(r)?),
            from: r.opt(|r| Some(Box::new(decode_expr(r)?)))?,
            to: r.opt(|r| Some(Box::new(decode_expr(r)?)))?,
            pos: r.pos()?,
        }),
        17 => Some(Expr::Loop(Box::new(decode_loop(r)?))),
        18 => Some(Expr::For(Box::new(decode_for(r)?))),
        19 => Some(Expr::Break { pos: r.pos()? }),
        20 => Some(Expr::Return {
            value: r.opt(|r| Some(Box::new(decode_expr(r)?)))?,
            pos: r.pos()?,
        }),
        _ => None,
    }
}

fn encode_part(w: &mut Encoder, p: &Part) {
    match p {
        Part::Text(b) => {
            w.u8(0);
            w.bytes(b);
        }
        Part::Expr(e) => {
            w.u8(1);
            encode_expr(w, e);
        }
    }
}

fn decode_part(r: &mut Decoder<'_>) -> Option<Part> {
    match r.u8()? {
        0 => Some(Part::Text(r.bytes()?)),
        1 => Some(Part::Expr(decode_expr(r)?)),
        _ => None,
    }
}

fn encode_arith_op(w: &mut Encoder, op: ArithOp) {
    w.u8(match op {
        ArithOp::Add => 0,
        ArithOp::Sub => 1,
        ArithOp::Mul => 2,
        ArithOp::Div => 3,
        ArithOp::Rem => 4,
        ArithOp::Pow => 5,
    });
}

fn decode_arith_op(r: &mut Decoder<'_>) -> Option<ArithOp> {
    match r.u8()? {
        0 => Some(ArithOp::Add),
        1 => Some(ArithOp::Sub),
        2 => Some(ArithOp::Mul),
        3 => Some(ArithOp::Div),
        4 => Some(ArithOp::Rem),
        5 => Some(ArithOp::Pow),
        _ => None,
    }
}

fn encode_call(w: &mut Encoder, c: &Call) {
    w.opt(&c.through, |w, e| encode_expr(w, e));
    w.opt(&c.qualifier, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    w.slice(&c.type_args, encode_expr);
    w.str(&c.callee);
    w.pos(c.pos);
    w.pos(c.name_pos);
    w.slice(&c.args, encode_arg);
    w.pos(c.end);
}

fn decode_call(r: &mut Decoder<'_>) -> Option<Call> {
    Some(Call {
        through: r.opt(|r| Some(Box::new(decode_expr(r)?)))?,
        qualifier: r.opt(|r| Some((r.string()?, r.pos()?)))?,
        type_args: r.vec(decode_expr)?,
        callee: r.string()?,
        pos: r.pos()?,
        name_pos: r.pos()?,
        args: r.vec(decode_arg)?,
        end: r.pos()?,
    })
}

fn encode_arg(w: &mut Encoder, a: &Arg) {
    w.opt(&a.name, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    encode_expr(w, &a.value);
    w.bool(a.after);
    w.opt(&a.mutable, |w, &p| w.pos(p));
    w.bool(a.given_back);
    w.bool(a.keeps);
    w.opt(&a.take, |w, &p| w.pos(p));
    w.bool(a.written);
    w.opt(&a.piped, |w, &p| w.pos(p));
    w.opt(&a.spread, |w, &p| w.pos(p));
}

fn decode_arg(r: &mut Decoder<'_>) -> Option<Arg> {
    Some(Arg {
        name: r.opt(|r| Some((r.string()?, r.pos()?)))?,
        value: decode_expr(r)?,
        after: r.bool()?,
        mutable: r.opt(Decoder::pos)?,
        given_back: r.bool()?,
        keeps: r.bool()?,
        take: r.opt(Decoder::pos)?,
        written: r.bool()?,
        piped: r.opt(Decoder::pos)?,
        spread: r.opt(Decoder::pos)?,
    })
}

fn encode_lambda(w: &mut Encoder, l: &Lambda) {
    w.pos(l.pos);
    w.slice(&l.generics, encode_generic);
    w.slice(&l.params, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    w.slice(&l.types, |w, t| w.opt(t, encode_type));
    w.slice(&l.mutable, |w, &b| w.bool(b));
    w.slice(&l.takes, |w, &b| w.bool(b));
    w.opt(&l.result, encode_type);
    w.slice(&l.body, encode_stmt);
    w.pos(l.end);
}

fn decode_lambda(r: &mut Decoder<'_>) -> Option<Lambda> {
    Some(Lambda {
        pos: r.pos()?,
        generics: r.vec(decode_generic)?,
        params: r.vec(|r| Some((r.string()?, r.pos()?)))?,
        types: r.vec(|r| r.opt(decode_type))?,
        mutable: r.vec(Decoder::bool)?,
        takes: r.vec(Decoder::bool)?,
        result: r.opt(decode_type)?,
        body: r.vec(decode_stmt)?,
        end: r.pos()?,
    })
}

fn encode_match(w: &mut Encoder, m: &Match) {
    w.pos(m.pos);
    encode_expr(w, &m.of);
    w.slice(&m.arms, encode_arm);
    match m.form {
        Form::Match => w.u8(0),
        Form::If { otherwise: false } => w.u8(1),
        Form::If { otherwise: true } => w.u8(2),
        Form::Not => w.u8(3),
        Form::And => w.u8(4),
        Form::Or => w.u8(5),
        Form::Try => w.u8(6),
        Form::Fallback => w.u8(7),
        Form::Is => w.u8(8),
    }
    w.opt(&m.checked, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
}

fn decode_match(r: &mut Decoder<'_>) -> Option<Match> {
    let pos = r.pos()?;
    let of = decode_expr(r)?;
    let arms = r.vec(decode_arm)?;
    let form = match r.u8()? {
        0 => Form::Match,
        1 => Form::If { otherwise: false },
        2 => Form::If { otherwise: true },
        3 => Form::Not,
        4 => Form::And,
        5 => Form::Or,
        6 => Form::Try,
        7 => Form::Fallback,
        8 => Form::Is,
        _ => return None,
    };
    let checked = r.opt(|r| Some((r.string()?, r.pos()?)))?;
    Some(Match {
        pos,
        of,
        arms,
        form,
        checked,
    })
}

fn encode_arm(w: &mut Encoder, a: &Arm) {
    encode_pattern(w, &a.pattern);
    w.slice(&a.body, encode_stmt);
    w.pos(a.end);
}

fn decode_arm(r: &mut Decoder<'_>) -> Option<Arm> {
    Some(Arm {
        pattern: decode_pattern(r)?,
        body: r.vec(decode_stmt)?,
        end: r.pos()?,
    })
}

fn encode_pattern(w: &mut Encoder, p: &Pattern) {
    match p {
        Pattern::Bind { name, pos, var } => {
            w.u8(0);
            w.str(name);
            w.pos(*pos);
            w.opt(var, |w, &p| w.pos(p));
        }
        Pattern::Case {
            qualifier,
            name,
            pos,
            inner,
        } => {
            w.u8(1);
            w.opt(qualifier, |w, q| {
                w.str(&q.0);
                w.pos(q.1);
            });
            w.str(name);
            w.pos(*pos);
            w.opt(inner, |w, p| encode_pattern(w, p));
        }
        Pattern::Tuple { pos, items } => {
            w.u8(2);
            w.pos(*pos);
            w.slice(items, encode_pattern);
        }
        Pattern::List { pos, items } => {
            w.u8(3);
            w.pos(*pos);
            w.slice(items, encode_pattern);
        }
        Pattern::Number {
            text,
            magnitude,
            negative,
            pos,
        } => {
            w.u8(4);
            w.str(text);
            w.u128(*magnitude);
            w.bool(*negative);
            w.pos(*pos);
        }
        Pattern::Text { text, pos } => {
            w.u8(5);
            w.bytes(text);
            w.pos(*pos);
        }
        Pattern::Code { pos, body } => {
            w.u8(6);
            w.pos(*pos);
            w.slice(body, encode_stmt);
        }
    }
}

fn decode_pattern(r: &mut Decoder<'_>) -> Option<Pattern> {
    match r.u8()? {
        0 => Some(Pattern::Bind {
            name: r.string()?,
            pos: r.pos()?,
            var: r.opt(Decoder::pos)?,
        }),
        1 => Some(Pattern::Case {
            qualifier: r.opt(|r| Some(Box::new((r.string()?, r.pos()?))))?,
            name: r.string()?,
            pos: r.pos()?,
            inner: r.opt(|r| Some(Box::new(decode_pattern(r)?)))?,
        }),
        2 => Some(Pattern::Tuple {
            pos: r.pos()?,
            items: r.vec(decode_pattern)?,
        }),
        3 => Some(Pattern::List {
            pos: r.pos()?,
            items: r.vec(decode_pattern)?,
        }),
        4 => Some(Pattern::Number {
            text: r.string()?,
            magnitude: r.u128()?,
            negative: r.bool()?,
            pos: r.pos()?,
        }),
        5 => Some(Pattern::Text {
            text: r.bytes()?,
            pos: r.pos()?,
        }),
        6 => Some(Pattern::Code {
            pos: r.pos()?,
            body: r.vec(decode_stmt)?,
        }),
        _ => None,
    }
}

fn encode_loop(w: &mut Encoder, l: &Loop) {
    w.pos(l.pos);
    w.opt(&l.range, |w, rg| {
        w.str(&rg.name);
        w.pos(rg.pos);
        encode_expr(w, &rg.from);
        encode_expr(w, &rg.to);
    });
    w.opt(&l.over, |w, ov| {
        w.str(&ov.name);
        w.pos(ov.pos);
        w.opt(&ov.take, |w, &p| w.pos(p));
        encode_expr(w, &ov.value);
    });
    w.opt(&l.decreases, encode_expr);
    w.slice(&l.invariants, encode_expr);
    w.slice(&l.body, encode_stmt);
    w.pos(l.end);
}

fn decode_loop(r: &mut Decoder<'_>) -> Option<Loop> {
    Some(Loop {
        pos: r.pos()?,
        range: r.opt(|r| {
            Some(Range {
                name: r.string()?,
                pos: r.pos()?,
                from: decode_expr(r)?,
                to: decode_expr(r)?,
            })
        })?,
        over: r.opt(|r| {
            Some(Over {
                name: r.string()?,
                pos: r.pos()?,
                take: r.opt(Decoder::pos)?,
                value: decode_expr(r)?,
            })
        })?,
        decreases: r.opt(decode_expr)?,
        invariants: r.vec(decode_expr)?,
        body: r.vec(decode_stmt)?,
        end: r.pos()?,
    })
}

fn encode_for(w: &mut Encoder, f: &For) {
    w.pos(f.pos);
    w.slice(&f.indices, |w, (s, p)| {
        w.str(s);
        w.pos(*p);
    });
    encode_loop(w, &f.round);
}

fn decode_for(r: &mut Decoder<'_>) -> Option<For> {
    Some(For {
        pos: r.pos()?,
        indices: r.vec(|r| Some((r.string()?, r.pos()?)))?,
        round: decode_loop(r)?,
    })
}
