//! Smith abstract syntax tree nodes and pure AST traversal helpers.

pub use crate::parser::outline::{Kind as PieceKind, Piece};
pub use crate::parser::{
    Arg, ArithOp, Arm, ArraySize, Bound, Call, CaseDef, Derive, EffectDef, Enum, Expr, Field, File,
    For, Form, Function, Generic, Impl, Lambda, Listed, Loop, Marks, Match, Over, Param, Part,
    Pattern, Qualified, Range, Stmt, Struct, Trait, Type, UnitDef, UnitExpr, Use, Without,
};

/// Every direct expression of a statement, in evaluation order.
pub fn stmt_exprs(stmt: &Stmt) -> impl Iterator<Item = &Expr> {
    let (at, value) = match stmt {
        Stmt::Define { value, .. } | Stmt::Destructure { value, .. } | Stmt::Expr(value) => {
            (None, value)
        }
        Stmt::Assign { at, value, .. } => (at.as_deref(), value),
    };
    let (arr, idx) = match at {
        Some((arr, idx)) => (Some(arr), Some(idx)),
        None => (None, None),
    };
    [arr, idx, Some(value)].into_iter().flatten()
}

/// Every direct expression of each statement of a body, in order.
pub fn values(body: &[Stmt]) -> impl Iterator<Item = &Expr> {
    body.iter().flat_map(stmt_exprs)
}

/// Visits `expr` and every expression nested inside it in pre-order.
pub fn walk<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    out.push(expr);
    match expr {
        Expr::Call(call) => {
            if let Some(inner) = &call.through {
                walk(inner, out);
            }
            for arg in &call.args {
                walk(&arg.value, out);
            }
        }
        Expr::Field { of, .. } => walk(of, out),
        Expr::Arith { left, right, .. } => {
            walk(left, out);
            walk(right, out);
        }
        Expr::Case { payload, .. } => {
            if let Some(p) = payload {
                walk(p, out);
            }
        }
        Expr::Match(m) => {
            walk(&m.of, out);
            for arm in &m.arms {
                for value in values(&arm.body) {
                    walk(value, out);
                }
            }
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for item in items {
                walk(item, out);
            }
        }
        Expr::Index { of, index, .. } => {
            walk(of, out);
            walk(index, out);
        }
        Expr::Slice { of, from, to, .. } => {
            walk(of, out);
            for end in [from, to].into_iter().flatten() {
                walk(end, out);
            }
        }
        Expr::Lambda(l) => {
            for value in values(&l.body) {
                walk(value, out);
            }
        }
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                walk(&r.from, out);
                walk(&r.to, out);
            }
            if let Some(o) = &l.over {
                walk(&o.value, out);
            }
            if let Some(e) = &l.decreases {
                walk(e, out);
            }
            for e in &l.invariants {
                walk(e, out);
            }
            for value in values(&l.body) {
                walk(value, out);
            }
        }
        Expr::For(f) => {
            for value in values(&f.round.body) {
                walk(value, out);
            }
        }
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    walk(e, out);
                }
            }
        }
        Expr::Return { value, .. } => {
            if let Some(v) = value {
                walk(v, out);
            }
        }
        Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Name { .. }
        | Expr::Break { .. } => {}
    }
}

/// Every statement of a body, and those of the blocks of each `match` and
/// each lambda in them, each before those inside it.
pub fn statements(body: &[Stmt]) -> Vec<&Stmt> {
    fn collect<'a>(body: &'a [Stmt], out: &mut Vec<&'a Stmt>) {
        for stmt in body {
            out.push(stmt);
            let mut found = Vec::new();
            for value in stmt_exprs(stmt) {
                blocks(value, &mut found);
            }
            for block in found {
                collect(block, out);
            }
        }
    }
    let mut out = Vec::with_capacity(16);
    collect(body, &mut out);
    out
}

/// The blocks of each `match` and each lambda in the expression that is
/// not inside another's block.
pub fn blocks<'a>(e: &'a Expr, out: &mut Vec<&'a [Stmt]>) {
    match e {
        Expr::Call(call) => {
            if let Some(inner) = &call.through {
                blocks(inner, out);
            }
            for arg in &call.args {
                blocks(&arg.value, out);
            }
        }
        Expr::Field { of, .. } => blocks(of, out),
        Expr::Arith { left, right, .. } => {
            blocks(left, out);
            blocks(right, out);
        }
        Expr::Case {
            payload: Some(p), ..
        } => blocks(p, out),
        Expr::Match(m) => {
            blocks(&m.of, out);
            out.extend(m.arms.iter().map(|arm| arm.body.as_slice()));
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for item in items {
                blocks(item, out);
            }
        }
        Expr::Index { of, index, .. } => {
            blocks(of, out);
            blocks(index, out);
        }
        Expr::Slice { of, from, to, .. } => {
            blocks(of, out);
            for end in [from, to].into_iter().flatten() {
                blocks(end, out);
            }
        }
        Expr::Lambda(l) => out.push(&l.body),
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                blocks(&r.from, out);
                blocks(&r.to, out);
            }
            if let Some(o) = &l.over {
                blocks(&o.value, out);
            }
            if let Some(e) = &l.decreases {
                blocks(e, out);
            }
            for e in &l.invariants {
                blocks(e, out);
            }
            out.push(&l.body);
        }
        Expr::For(f) => out.push(&f.round.body),
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    blocks(e, out);
                }
            }
        }
        Expr::Return { value: Some(v), .. } => blocks(v, out),
        Expr::Case { .. }
        | Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Name { .. }
        | Expr::Break { .. }
        | Expr::Return { value: None, .. } => {}
    }
}
