//! Functions over code: `Code[T]`, `code { ... }` expressions and patterns,
//! `run(...)` splices, and compile-time evaluation and splicing.

use std::collections::HashMap;
use std::rc::Rc;

use super::*;
use crate::parser::{Arg, ArithOp, Arm, Call, Expr, File, Form, Loop, Match, Part, Pattern, Stmt};

/// Maximum evaluation steps for a single compile-time code function call.
const MAX_STEPS: usize = 2_000_000;

/// Maximum call recursion depth for compile-time code function evaluation.
const MAX_DEPTH: usize = 256;

/// Synthetic column base for spliced expressions.
const MADE_CODE: usize = 1 << 26;

/// Collects `"Code"` and every `type` alias in `file` that transitively resolves
/// to `"Code"`.
pub(super) fn code_type_names(file: &File) -> Set<&str> {
    let mut names: Set<&str> = Set::default();
    names.insert("Code");
    loop {
        let before = names.len();
        for s in &file.structs {
            if let Some(alias) = &s.alias
                && names.contains(alias.name.as_str())
            {
                names.insert(s.name.as_str());
            }
        }
        if names.len() == before {
            break;
        }
    }
    names
}

/// Whether any function in `file` takes or returns `Code[...]` (directly or
/// through a `type` alias).
pub(super) fn has_code_functions(file: &File) -> bool {
    let names = code_type_names(file);
    file.functions.iter().any(|f| {
        f.params.iter().any(|p| names.contains(p.ty.name.as_str()))
            || f.result
                .as_ref()
                .is_some_and(|r| names.contains(r.name.as_str()))
    })
}

/// Returns the inner type `T` if `ty` is `Code[T]`.
pub(super) fn code_inner<'t>(defs: &Defs, ty: &'t Ty) -> Option<&'t Ty> {
    match ty {
        Ty::Enum(e, args) if *e == defs.code && args.len() == 1 => Some(&args[0]),
        _ => None,
    }
}

/// Whether `sig` is a function over code (takes any `Code[T]` parameter or
/// returns `Code[R]`).
pub(super) fn is_code_fn(defs: &Defs, sig: &Signature) -> bool {
    sig.params
        .iter()
        .any(|(_, ty)| code_inner(defs, ty).is_some())
        || code_inner(defs, &sig.gives).is_some()
}

/// Type-checks a general-purpose `__code_*` compile-time core-term intrinsic
/// inside a function over code. Returns `None` if `call` is not one of them.
pub(super) fn check_intrinsic<'a>(
    checker: &mut Checker<'a>,
    body: &mut Body<'a>,
    call: &Call,
    want: &Want,
) -> Option<Ty> {
    let defs = checker.defs;
    let code_unit = || Ty::Enum(defs.code, vec![Ty::Nothing]);
    let code_wanted = || match want {
        Want::Ty(t) if code_inner(defs, t).is_some() => t.clone(),
        _ => code_unit(),
    };
    let str_pair_list = || Ty::List(vec![Ty::Tuple(vec![Ty::Text, Ty::Text])]);
    let str_nat_pair_list = || Ty::List(vec![Ty::Tuple(vec![Ty::Text, Ty::Int(Int::U64)])]);
    let nat_list = || Ty::List(vec![Ty::Int(Int::U64)]);
    let code_list = || Ty::List(vec![code_unit()]);
    let named_code_list = || Ty::List(vec![Ty::Tuple(vec![Ty::Text, code_unit()])]);

    let arity: usize = match call.callee.as_str() {
        "__code_call_path" | "__code_call_line" | "__code_call_column" | "__code_call_type" => 0,
        "__code_kind"
        | "__code_label"
        | "__code_source"
        | "__code_type"
        | "__code_type_arg"
        | "__code_type_kind"
        | "__code_type_name"
        | "__code_type_fields"
        | "__code_type_dims"
        | "__code_type_elem"
        | "__code_type_is_vector"
        | "__code_for_indices"
        | "__code_for_body"
        | "__code_fn_module"
        | "__code_args"
        | "__code_make_fields"
        | "__code_fn_params"
        | "__code_fn_return"
        | "__code_fn_body"
        | "__code_has_fn_body"
        | "__code_match_bodies"
        | "__code_match_patterns"
        | "__code_lit_float"
        | "__code_lit_int"
        | "__code_lit_str"
        | "__code_var"
        | "__code_tuple"
        | "__code_array"
        | "__code_destructure_names"
        | "__code_destructure_leaves"
        | "__code_cast"
        | "__code_error" => 1,
        "__code_field"
        | "__code_struct"
        | "__code_subst"
        | "__code_index"
        | "__code_call"
        | "__code_for"
        | "__code_array_type"
        | "__code_has_trait_impl"
        | "__code_fn_args_struct"
        | "__code_error_at" => 2,
        "__code_binop"
        | "__code_bind"
        | "__code_bind_tuple"
        | "__code_assign"
        | "__code_fn"
        | "__code_with_match_bodies" => 3,
        "__code_bind_typed"
        | "__code_bind_mut"
        | "__code_assign_index"
        | "__code_loop"
        | "__code_trait_call" => 4,
        "__code_bind_like" => 5,
        _ => return None,
    };

    if call.args.len() != arity {
        checker.errors.push(Error::new(
            call.pos,
            format!(
                "`{}` takes {}, and this gives {}",
                call.callee,
                count(arity, "argument"),
                call.args.len()
            ),
        ));
    }

    for (idx, arg) in call.args.iter().enumerate() {
        let arg_want = match (call.callee.as_str(), idx) {
            (
                "__code_type_kind"
                | "__code_type_name"
                | "__code_type_fields"
                | "__code_type_dims"
                | "__code_type_elem"
                | "__code_type_is_vector",
                0,
            )
            | ("__code_lit_float" | "__code_lit_str" | "__code_var" | "__code_error", 0)
            | ("__code_field" | "__code_array_type" | "__code_error_at", 1)
            | ("__code_struct", 0)
            | ("__code_has_trait_impl", 0)
            | ("__code_binop", 0)
            | ("__code_bind" | "__code_assign" | "__code_assign_index" | "__code_loop", 0)
            | ("__code_bind_typed" | "__code_bind_mut", 0 | 1)
            | ("__code_bind_like", 1 | 2)
            | ("__code_trait_call", 0 | 1)
            | ("__code_fn", 1) => Want::Ty(Ty::Text),
            ("__code_lit_int" | "__code_type_arg", 0) | ("__code_loop", 1) => {
                Want::Ty(Ty::Int(Int::U64))
            }
            ("__code_array_type", 0) => Want::Ty(nat_list()),
            ("__code_bind_tuple" | "__code_for", 0) => Want::Ty(Ty::List(vec![Ty::Text])),
            ("__code_tuple" | "__code_array", 0)
            | ("__code_index" | "__code_assign_index" | "__code_call", 1)
            | ("__code_with_match_bodies", 2)
            | ("__code_trait_call", 3) => Want::Ty(code_list()),
            ("__code_struct" | "__code_subst" | "__code_fn_args_struct", 1) => {
                Want::Ty(named_code_list())
            }
            ("__code_fn", 0) => Want::Ty(str_pair_list()),
            _ => Want::Any,
        };
        let _ = checker.expr(body, &arg.value, &arg_want);
    }

    let ret = match call.callee.as_str() {
        "__code_kind" | "__code_label" | "__code_source" | "__code_call_path"
        | "__code_call_type" | "__code_type" | "__code_type_arg" | "__code_type_kind"
        | "__code_type_name" | "__code_type_elem" | "__code_array_type" | "__code_fn_return"
        | "__code_fn_module" => Ty::Text,
        "__code_call_line" | "__code_call_column" => Ty::Int(Int::U64),
        "__code_has_fn_body" | "__code_has_trait_impl" | "__code_type_is_vector" => defs.bool_ty(),
        "__code_destructure_names" => Ty::List(vec![Ty::Text]),
        "__code_type_dims" => nat_list(),
        "__code_for_indices" => str_nat_pair_list(),
        "__code_type_fields"
        | "__code_fn_params"
        | "__code_destructure_leaves"
        | "__code_match_patterns" => str_pair_list(),
        "__code_args" | "__code_match_bodies" => code_list(),
        "__code_make_fields" => named_code_list(),
        _ => code_wanted(),
    };
    Some(ret)
}

/// Whether `call` is `code { ... }` (a call of `code` with a single zero-arg
/// lambda argument and no qualifier or receiver).
pub(super) fn is_code_expr(call: &Call) -> bool {
    call.callee == "code"
        && call.qualifier.is_none()
        && call.through.is_none()
        && matches!(
            call.args.as_slice(),
            [Arg {
                value: Expr::Lambda(l),
                name: None,
                ..
            }] if l.params.is_empty()
        )
}

/// Whether `call` is `run(...)` (unqualified call of `run` with no receiver).
pub(super) fn is_run_expr(call: &Call) -> bool {
    call.callee == "run" && call.qualifier.is_none() && call.through.is_none()
}

/// Returns the single identifier bound by `run(name)` if `expr` is one.
fn run_pattern_var(expr: &Expr) -> Option<(&str, Pos)> {
    let Expr::Call(c) = expr else {
        return None;
    };
    if !is_run_expr(c) {
        return None;
    }
    match c.args.as_slice() {
        [
            Arg {
                value: Expr::Name { name, pos },
                name: None,
                ..
            },
        ] => Some((name.as_str(), *pos)),
        _ => None,
    }
}

/// Collects every `(name, pos)` bound by `run(name)` inside a `Pattern::Code`
/// body, in left-to-right order (preserving duplicates so the pattern checker
/// rejects duplicate bindings).
pub(super) fn pattern_run_names(stmts: &[Stmt]) -> Vec<(&str, Pos)> {
    let mut out = Vec::new();
    for s in stmts {
        collect_run_names_stmt(s, &mut out);
    }
    out
}

fn collect_run_names_stmt<'a>(stmt: &'a Stmt, out: &mut Vec<(&'a str, Pos)>) {
    match stmt {
        Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => {
            collect_run_names_expr(value, out);
        }
        Stmt::Assign { at, value, .. } => {
            if let Some(at) = at {
                collect_run_names_expr(&at.0, out);
                collect_run_names_expr(&at.1, out);
            }
            collect_run_names_expr(value, out);
        }
        Stmt::Expr(e) => collect_run_names_expr(e, out),
    }
}

fn collect_run_names_expr<'a>(expr: &'a Expr, out: &mut Vec<(&'a str, Pos)>) {
    if let Some((name, pos)) = run_pattern_var(expr) {
        if name != "_" {
            out.push((name, pos));
        }
        return;
    }
    match expr {
        Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Name { .. }
        | Expr::Break { .. } => {}
        Expr::Interp { parts, .. } => {
            for p in parts {
                if let Part::Expr(e) = p {
                    collect_run_names_expr(e, out);
                }
            }
        }
        Expr::Call(c) => {
            if let Some(t) = &c.through {
                collect_run_names_expr(t, out);
            }
            for a in &c.args {
                collect_run_names_expr(&a.value, out);
            }
        }
        Expr::Field { of, .. } => collect_run_names_expr(of, out),
        Expr::Case { payload, .. } => {
            if let Some(p) = payload {
                collect_run_names_expr(p, out);
            }
        }
        Expr::Match(m) => {
            collect_run_names_expr(&m.of, out);
            for arm in &m.arms {
                for s in &arm.body {
                    collect_run_names_stmt(s, out);
                }
            }
        }
        Expr::Arith { left, right, .. } => {
            collect_run_names_expr(left, out);
            collect_run_names_expr(right, out);
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for i in items {
                collect_run_names_expr(i, out);
            }
        }
        Expr::Lambda(l) => {
            for s in &l.body {
                collect_run_names_stmt(s, out);
            }
        }
        Expr::Index { of, index, .. } => {
            collect_run_names_expr(of, out);
            collect_run_names_expr(index, out);
        }
        Expr::Slice { of, from, to, .. } => {
            collect_run_names_expr(of, out);
            if let Some(f) = from {
                collect_run_names_expr(f, out);
            }
            if let Some(t) = to {
                collect_run_names_expr(t, out);
            }
        }
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                collect_run_names_expr(&r.from, out);
                collect_run_names_expr(&r.to, out);
            }
            if let Some(o) = &l.over {
                collect_run_names_expr(&o.value, out);
            }
            for s in &l.body {
                collect_run_names_stmt(s, out);
            }
        }
        Expr::For(f) => {
            if let Some(r) = &f.round.range {
                collect_run_names_expr(&r.from, out);
                collect_run_names_expr(&r.to, out);
            }
            for s in &f.round.body {
                collect_run_names_stmt(s, out);
            }
        }
        Expr::Return { value, .. } => {
            if let Some(v) = value {
                collect_run_names_expr(v, out);
            }
        }
    }
}

/// Infers the inner type `T` for each `run(name)` binding inside a `code { ... }`
/// pattern matched against `Code[outer_ty]`.
pub(super) fn infer_pattern_run_types(
    defs: &Defs,
    stmts: &[Stmt],
    outer_ty: &Ty,
) -> HashMap<String, Ty> {
    let mut map = HashMap::new();
    if let [Stmt::Expr(e)] = stmts {
        infer_expr_run_types(defs, e, outer_ty, &mut map);
    }
    map
}

fn infer_expr_run_types(defs: &Defs, expr: &Expr, expected: &Ty, out: &mut HashMap<String, Ty>) {
    if let Some((name, _)) = run_pattern_var(expr) {
        if name != "_" {
            out.entry(name.to_string())
                .or_insert_with(|| expected.clone());
        }
        return;
    }
    match expr {
        Expr::Arith { left, right, .. } => {
            infer_expr_run_types(defs, left, expected, out);
            infer_expr_run_types(defs, right, expected, out);
        }
        Expr::Match(m) if matches!(m.form, Form::And | Form::Or) => {
            let b = defs.bool_ty();
            infer_expr_run_types(defs, &m.of, &b, out);
            for arm in &m.arms {
                if let [Stmt::Expr(e)] = arm.body.as_slice() {
                    infer_expr_run_types(defs, e, &b, out);
                }
            }
        }
        Expr::Match(m) => {
            // Comparison desugaring (`a < b`, `a != b`, etc.):
            if let Expr::Call(c) = &m.of
                && matches!(
                    (
                        c.qualifier.as_ref().map(|(q, _)| q.as_str()),
                        c.callee.as_str()
                    ),
                    (Some("Eq"), "eq") | (Some("Ord"), "compare")
                )
                && (m.form != Form::Not || m.pos == c.pos)
            {
                for a in &c.args {
                    infer_expr_run_types(defs, &a.value, &Ty::Unknown, out);
                }
            } else if m.form == Form::Not {
                let b = defs.bool_ty();
                infer_expr_run_types(defs, &m.of, &b, out);
            } else {
                infer_expr_run_types(defs, &m.of, &Ty::Unknown, out);
                for arm in &m.arms {
                    if let [Stmt::Expr(e)] = arm.body.as_slice() {
                        infer_expr_run_types(defs, e, expected, out);
                    }
                }
            }
        }
        Expr::Call(c) => {
            for a in &c.args {
                infer_expr_run_types(defs, &a.value, &Ty::Unknown, out);
            }
        }
        Expr::Lambda(l) => {
            if let Ty::Fn(items) = expected
                && let Some(ret) = items.last()
                && let [Stmt::Expr(e)] = l.body.as_slice()
            {
                infer_expr_run_types(defs, e, ret, out);
            }
        }
        Expr::Tuple { items, .. } => {
            if let Ty::Tuple(tys) = expected {
                for (it, t) in items.iter().zip(tys) {
                    infer_expr_run_types(defs, it, t, out);
                }
            }
        }
        Expr::List { items, .. } => {
            if let Ty::List(elem) = expected
                && let Some(et) = elem.first()
            {
                for it in items {
                    infer_expr_run_types(defs, it, et, out);
                }
            }
        }
        _ => {}
    }
}

/// Builds an unwrapped signature for a splice call to a code function:
/// every `Code[P]` parameter becomes `P`, and a `Code[R]` return type becomes `R`.
pub(super) fn unwrapped_signature(defs: &Defs, sig: &Signature) -> Signature {
    let mut unwrapped = sig.clone();
    for (_, ty) in &mut unwrapped.params {
        if let Some(inner) = code_inner(defs, ty) {
            *ty = inner.clone();
        }
    }
    if let Some(inner) = code_inner(defs, &unwrapped.gives) {
        unwrapped.gives = inner.clone();
    }
    unwrapped
}

/// A recorded splice call site in a checked function or impl method.
#[derive(Clone, Debug)]
pub(super) struct CodeCallSite {
    pub(super) owner: Template,
    pub(super) call_pos: Pos,
    pub(super) call_end: Pos,
    pub(super) callee: usize,
    pub(super) type_args: Vec<Ty>,
}

/// A planned splice replacement: replace the `Expr::Call` at `(call_pos, call_end)`
/// inside `owner` with `replacement`.
pub(super) struct Splice {
    pub(super) owner: Template,
    pub(super) call_pos: Pos,
    pub(super) call_end: Pos,
    pub(super) replacement: Expr,
}

/// A checked code fragment represented at compile time.
#[derive(Clone, Debug)]
struct CodeVal {
    stmts: Vec<Rc<Stmt>>,
    kind: (&'static str, String),
}

impl CodeVal {
    fn from_expr(expr: Expr, defs: &Defs, value_calls: &Set<usize>) -> Self {
        let kind = classify_expr(&expr, defs, value_calls);
        CodeVal {
            stmts: vec![Rc::new(Stmt::Expr(expr))],
            kind,
        }
    }

    fn from_stmts(stmts: Vec<Stmt>, defs: &Defs, value_calls: &Set<usize>) -> Self {
        let rc_stmts: Vec<Rc<Stmt>> = stmts.into_iter().map(Rc::new).collect();
        Self::from_rc_stmts(rc_stmts, defs, value_calls)
    }

    fn from_rc_stmts(stmts: Vec<Rc<Stmt>>, defs: &Defs, value_calls: &Set<usize>) -> Self {
        let kind = classify_rc_stmts(&stmts, defs, value_calls);
        CodeVal { stmts, kind }
    }

    fn prepend_stmt(stmt: Stmt, rest: Self, defs: &Defs, value_calls: &Set<usize>) -> Self {
        let mut stmts = Vec::with_capacity(1 + rest.stmts.len());
        stmts.push(Rc::new(stmt));
        stmts.extend(rest.stmts);
        Self::from_rc_stmts(stmts, defs, value_calls)
    }

    fn as_expr(&self) -> Option<&Expr> {
        if self.stmts.len() == 1
            && let Stmt::Expr(e) = &*self.stmts[0]
        {
            Some(e)
        } else {
            None
        }
    }

    fn first_stmt(&self) -> Option<&Stmt> {
        self.stmts.first().map(|s| &**s)
    }

    fn last_stmt(&self) -> Option<&Stmt> {
        self.stmts.last().map(|s| &**s)
    }

    fn to_stmts(&self) -> Vec<Stmt> {
        self.stmts.iter().map(|s| (**s).clone()).collect()
    }

    fn into_stmts(self) -> Vec<Stmt> {
        self.stmts.into_iter().map(Rc::unwrap_or_clone).collect()
    }

    fn into_expr(self, pos: Pos) -> Expr {
        stmts_to_expr(self.into_stmts(), pos)
    }
}

/// Converts a block of statements into a single expression, wrapping
/// multi-statement blocks in `match () { _ { stmts... } }` so every
/// `Stmt::Define` (including its optional type annotation) works in any
/// expression position.
fn stmts_to_expr(mut stmts: Vec<Stmt>, pos: Pos) -> Expr {
    if stmts.len() == 1
        && let Stmt::Expr(e) = stmts.pop().expect("one")
    {
        return e;
    }
    if stmts.is_empty() {
        return Expr::Tuple {
            pos,
            items: Vec::new(),
        };
    }
    Expr::Match(Box::new(Match {
        pos,
        of: Expr::Tuple {
            pos,
            items: Vec::new(),
        },
        arms: vec![Arm {
            pattern: Pattern::Bind {
                name: "_".to_string(),
                pos,
                var: None,
            },
            body: stmts,
            end: pos,
        }],
        form: Form::Match,
        checked: None,
    }))
}

/// Classifies a block of `Rc<Stmt>` into its `Code[T]` core-term enum case and
/// descriptive string payload.
fn classify_rc_stmts(
    stmts: &[Rc<Stmt>],
    defs: &Defs,
    value_calls: &Set<usize>,
) -> (&'static str, String) {
    match stmts.first().map(|s| &**s) {
        Some(Stmt::Expr(e)) if stmts.len() == 1 => classify_expr(e, defs, value_calls),
        Some(Stmt::Define { name, .. }) => ("bind", name.clone()),
        Some(Stmt::Destructure { .. }) => ("bind", "_".to_string()),
        _ => ("bind", String::new()),
    }
}

fn loop_label(l: &Loop) -> String {
    if let Some(r) = &l.range {
        r.name.clone()
    } else if let Some(o) = &l.over {
        o.name.clone()
    } else {
        "open".to_string()
    }
}

/// Classifies a checked `Expr` into its `Code[T]` core-term enum case
/// (`literal`, `name`, `call`, `apply`, `fn`, `bind`, `make`, `field`,
/// `match`, `for`, `loop`) and descriptive string payload.
fn classify_expr(expr: &Expr, defs: &Defs, value_calls: &Set<usize>) -> (&'static str, String) {
    match expr {
        Expr::Number { text, negative, .. } | Expr::Float { text, negative, .. } => (
            "literal",
            if *negative {
                format!("-{text}")
            } else {
                text.clone()
            },
        ),
        Expr::Text { text, .. } => ("literal", String::from_utf8_lossy(text).into_owned()),
        Expr::Interp { .. } => ("call", "interp".to_string()),
        Expr::Name { name, .. } => {
            if name == "true" || name == "false" {
                ("make", name.clone())
            } else {
                ("name", name.clone())
            }
        }
        Expr::Arith { op, .. } => ("call", op.symbol().to_string()),
        Expr::Index { .. } => ("call", "[]".to_string()),
        Expr::Slice { .. } => ("call", "slice".to_string()),
        Expr::Field { of, name, .. } => {
            if let Expr::Name {
                name: enum_name,
                pos,
            } = of.as_ref()
                && defs.enum_with_args_at(*pos, enum_name).is_some()
            {
                ("make", format!(".{name}"))
            } else {
                ("field", name.clone())
            }
        }
        Expr::Case { name, .. } => ("make", format!(".{name}")),
        Expr::Tuple { .. } => ("make", "tuple".to_string()),
        Expr::List { .. } => ("make", "list".to_string()),
        Expr::Lambda(l) => {
            let params = l
                .params
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            ("fn", params)
        }
        Expr::For(f) => (
            "for",
            f.indices
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        Expr::Loop(l) => ("loop", loop_label(l)),
        Expr::Call(c) => {
            if c.through.is_some() || value_calls.contains(&addr(c)) {
                return ("apply", c.callee.clone());
            }
            if c.qualifier.is_none()
                && c.args.is_empty()
                && let Some(name) = crate::parser::value_name(&c.callee)
            {
                return ("name", name.to_string());
            }
            if let Some((q, at)) = &c.qualifier {
                if q == "Eq" && c.callee == "eq" {
                    return ("call", "==".to_string());
                }
                if defs.enum_with_args_at(*at, q).is_some() {
                    return ("make", format!(".{}", c.callee));
                }
                return ("call", format!("{q}.{}", c.callee));
            }
            if defs.struct_with_args_at(c.name_pos, &c.callee).is_some() {
                return ("make", c.callee.clone());
            }
            ("call", c.callee.clone())
        }
        Expr::Match(m) => {
            if let Some(op) = comparison_op(m) {
                return ("call", op.to_string());
            }
            let label = match m.form {
                Form::If { .. } => "if",
                Form::And => "and",
                Form::Or => "or",
                Form::Not => "not",
                Form::Match => "match",
                Form::Try => return ("call", "try".to_string()),
                Form::Fallback => return ("call", "??".to_string()),
                Form::Is => return ("call", "is".to_string()),
            };
            ("match", label.to_string())
        }
        Expr::Break { .. } => ("loop", "break".to_string()),
        Expr::Return { .. } => ("call", "return".to_string()),
        Expr::Hole { name, .. } => ("name", name.clone()),
        Expr::Unbuilt { .. } => ("literal", String::new()),
    }
}

/// If `m` is the parser's desugaring of `!=`, `<`, `<=`, `>`, or `>=`, returns
/// the operator symbol.
fn comparison_op(m: &Match) -> Option<&'static str> {
    let Expr::Call(c) = &m.of else {
        return None;
    };
    let q = c.qualifier.as_ref().map(|(q, _)| q.as_str());
    if m.form == Form::Not && q == Some("Eq") && c.callee == "eq" && m.arms.len() == 2 {
        return Some("!=");
    }
    if m.form == Form::Match && q == Some("Ord") && c.callee == "compare" && m.arms.len() == 3 {
        let holds = |idx: usize| {
            matches!(
                m.arms[idx].body.as_slice(),
                [Stmt::Expr(Expr::Name { name, .. })] if name == "true"
            )
        };
        return match (holds(0), holds(1), holds(2)) {
            (true, false, false) => Some("<"),
            (true, true, false) => Some("<="),
            (false, false, true) => Some(">"),
            (false, true, true) => Some(">="),
            _ => None,
        };
    }
    None
}

/// Compile-time value produced while evaluating a pure code function.
#[derive(Clone, Debug)]
enum Val {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    Unit,
    Tuple(Vec<Val>),
    List(Vec<Val>),
    Struct {
        fields: Vec<(String, Val)>,
    },
    Enum {
        case: String,
        payload: Option<Box<Val>>,
    },
    Code(CodeVal),
}

enum Control {
    Return(Val),
    Break,
    Error(Error),
}

impl From<Error> for Control {
    fn from(e: Error) -> Self {
        Control::Error(e)
    }
}

/// Maps a synthetic `MADE_CODE` position back to the source position of the
/// code-function call that produced it.
pub(super) fn resolve_splice_origin(pos: Pos, origins: &[(usize, usize, Pos)]) -> Pos {
    if pos.col >= MADE_CODE
        && let Some(&(_, _, origin)) = origins
            .iter()
            .find(|&&(start, end, _)| pos.col >= start && pos.col <= end)
    {
        return origin;
    }
    pos
}

/// Evaluates all recorded code-function splice calls and returns the list of
/// AST replacements to apply.
pub(super) fn evaluate_calls(
    defs: &Defs,
    checker: &Checker,
    pos_counter: &mut usize,
    splice_origins: &mut Vec<(usize, usize, Pos)>,
) -> Result<Vec<Splice>, Vec<Error>> {
    let mut splices = Vec::new();
    let mut errors = Vec::new();
    let mut hygiene = 0usize;
    let expr_types = collect_expr_types(defs.file, &checker.types);
    let call_trait_pos =
        collect_call_trait_pos(defs.file, &checker.call_trait_calls, &checker.types);

    let is_autodiff_splice = |callee: usize| -> bool {
        let m = module_of(defs.file.functions[callee].pos);
        defs.resolution
            .modules
            .get(&m)
            .is_some_and(|info| info.name == "std.autodiff")
    };
    let has_non_autodiff = checker
        .code_calls
        .iter()
        .any(|site| !is_autodiff_splice(site.callee));

    for site in &checker.code_calls {
        if has_non_autodiff && is_autodiff_splice(site.callee) {
            continue;
        }
        let owner_body = match site.owner {
            Template::Free(i) => &defs.file.functions[i].body,
            Template::Impl(i, fi) => &defs.file.impls[i].functions[fi].body,
            Template::Given(_, _) => continue,
        };
        let Some(call) = find_call_in_stmts(owner_body, site.call_pos, site.call_end) else {
            continue;
        };
        if !is_autodiff_splice(site.callee)
            && call.args.iter().any(|arg| {
                !matches!(arg.value, Expr::Lambda(_))
                    && checker.code_calls.iter().any(|other| {
                        other.owner == site.owner
                            && !is_autodiff_splice(other.callee)
                            && (other.call_pos != site.call_pos || other.call_end != site.call_end)
                            && find_call_in_expr(&arg.value, other.call_pos, other.call_end)
                                .is_some()
                    })
            })
        {
            continue;
        }
        let mut eval = Evaluator {
            defs,
            value_calls: &checker.value_calls,
            expr_types: &expr_types,
            call_trait_pos: &call_trait_pos,
            call_type_args: &site.type_args,
            type_table: HashMap::new(),
            steps: 0,
            depth: 0,
            hygiene: &mut hygiene,
            call_pos: site.call_pos,
            call_end: site.call_end,
        };
        match eval.eval_splice_call(site.callee, call) {
            Ok(mut replacement) => {
                let origin = resolve_splice_origin(site.call_pos, splice_origins);
                let start_col = MADE_CODE + *pos_counter + 1;
                freshen_positions(&mut replacement, site.call_pos.line, pos_counter);
                let end_col = MADE_CODE + *pos_counter;
                if start_col <= end_col {
                    splice_origins.push((start_col, end_col, origin));
                }
                splices.push(Splice {
                    owner: site.owner,
                    call_pos: site.call_pos,
                    call_end: site.call_end,
                    replacement,
                });
            }
            Err(e) => errors.push(e),
        }
    }

    if errors.is_empty() {
        Ok(splices)
    } else {
        Err(errors)
    }
}

/// Applies the planned splices to `file` in place, lifting any spliced typed
/// non-capturing lambda into a named function so it can be bound, stored,
/// returned, or called directly.
pub(super) fn apply_splices(file: &mut File, splices: Vec<Splice>, reached: &mut Vec<Item>) {
    for mut splice in splices {
        if let Expr::Lambda(l) = splice.replacement {
            if l.types.len() == l.params.len()
                && l.types.iter().all(Option::is_some)
                && l.result.is_some()
            {
                let lifted_name = format!("lambda@{}:{}", l.pos.line, l.pos.col);
                let params = l
                    .params
                    .into_iter()
                    .zip(l.types)
                    .map(|((name, pos), ty)| crate::parser::Param {
                        name,
                        pos,
                        ty: ty.expect("checked"),
                        default: None,
                        take: false,
                        mutable: false,
                        takes: Vec::new(),
                        muts: Vec::new(),
                        effects: Vec::new(),
                        by_name: false,
                    })
                    .collect();
                let func = crate::parser::Function {
                    name: lifted_name.clone(),
                    pos: l.pos,
                    generics: l.generics,
                    params,
                    result: l.result,
                    result_name: None,
                    effects: Vec::new(),
                    requires: Vec::new(),
                    needs: Vec::new(),
                    notes: Vec::new(),
                    ensures: Vec::new(),
                    decreases: Vec::new(),
                    body: l.body,
                    end: l.end,
                };
                let new_idx = file.functions.len();
                file.functions.push(std::sync::Arc::new(func));
                reached.push(Item::Fn(new_idx));
                splice.replacement = Expr::Name {
                    name: lifted_name,
                    pos: l.pos,
                };
            } else {
                splice.replacement = Expr::Lambda(l);
            }
        }
        match splice.owner {
            Template::Free(i) => {
                let f = std::sync::Arc::make_mut(&mut file.functions[i]);
                replace_call_in_stmts(
                    &mut f.body,
                    splice.call_pos,
                    splice.call_end,
                    &splice.replacement,
                );
            }
            Template::Impl(i, fi) => {
                let imp = std::sync::Arc::make_mut(&mut file.impls[i]);
                replace_call_in_stmts(
                    &mut imp.functions[fi].body,
                    splice.call_pos,
                    splice.call_end,
                    &splice.replacement,
                );
            }
            Template::Given(_, _) => {}
        }
    }
}

struct Evaluator<'a> {
    defs: &'a Defs<'a>,
    value_calls: &'a Set<usize>,
    expr_types: &'a HashMap<ExprKey, Ty>,
    call_trait_pos: &'a HashMap<Pos, (Ty, Ty)>,
    call_type_args: &'a [Ty],
    type_table: HashMap<String, Ty>,
    steps: usize,
    depth: usize,
    hygiene: &'a mut usize,
    call_pos: Pos,
    call_end: Pos,
}

impl<'a> Evaluator<'a> {
    fn code_kind(&self, cv: &CodeVal) -> (&'static str, String) {
        if let Some(Expr::Call(call)) = cv.as_expr()
            && self.call_trait_pos.contains_key(&call.pos)
        {
            return ("call", "Call.call".to_string());
        }
        cv.kind.clone()
    }
    fn tick(&mut self, pos: Pos) -> Result<(), Control> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(Control::Error(Error::new(
                pos,
                "function over code exceeded the compile-time evaluation step limit",
            )));
        }
        Ok(())
    }

    fn eval_splice_call(&mut self, callee: usize, call: &Call) -> Result<Expr, Error> {
        let sig = &self.defs.signatures[callee];
        let func = &self.defs.file.functions[callee];
        let places = params_of(&sig.params, sig.by_position(), &call.args).ok_or_else(|| {
            Error::new(
                call.pos,
                format!(
                    "could not match arguments for code function `{}`",
                    func.name
                ),
            )
        })?;
        let mut arg_vals: Vec<Option<Val>> = vec![None; sig.params.len()];
        for (arg, at) in call.args.iter().zip(places) {
            let (_, param_ty) = &sig.params[at];
            let val = if code_inner(self.defs, param_ty).is_some() {
                Val::Code(CodeVal::from_expr(
                    arg.value.clone(),
                    self.defs,
                    self.value_calls,
                ))
            } else {
                self.eval_expr(&arg.value, &mut Vec::new())
                    .map_err(|c| match c {
                        Control::Error(e) => e,
                        _ => {
                            Error::new(arg.value.pos(), "unexpected control flow in code argument")
                        }
                    })?
            };
            arg_vals[at] = Some(val);
        }
        // Fill in defaults for omitted parameters.
        for (i, slot) in arg_vals.iter_mut().enumerate() {
            if slot.is_none()
                && let Some(default_expr) = &func.params[i].default
            {
                let v = self
                    .eval_expr(default_expr, &mut Vec::new())
                    .map_err(|c| match c {
                        Control::Error(e) => e,
                        _ => Error::new(call.pos, "unexpected control flow in default argument"),
                    })?;
                *slot = Some(v);
            }
        }
        let args: Vec<Val> = arg_vals
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                v.ok_or_else(|| {
                    Error::new(
                        call.pos,
                        format!("missing argument for parameter `{}`", sig.params[i].0),
                    )
                })
            })
            .collect::<Result<_, _>>()?;

        let result = self.call_function(callee, args, call.pos)?;
        match result {
            Val::Code(cv) => Ok(cv.into_expr(call.pos)),
            other => val_to_expr(other, call.pos).ok_or_else(|| {
                Error::new(
                    call.pos,
                    format!(
                        "code function `{}` returned a value that cannot be spliced",
                        func.name
                    ),
                )
            }),
        }
    }

    fn call_function(&mut self, callee: usize, args: Vec<Val>, at: Pos) -> Result<Val, Error> {
        if self.depth >= MAX_DEPTH {
            return Err(Error::new(
                at,
                "function over code exceeded the compile-time recursion depth limit",
            ));
        }
        self.depth += 1;
        let func = &self.defs.file.functions[callee];
        let mut env: Vec<(String, Val, bool)> = func
            .params
            .iter()
            .zip(args)
            .map(|(p, v)| (p.name.clone(), v, p.mutable))
            .collect();
        let res = match self.eval_block(&func.body, &mut env) {
            Ok(v) => Ok(v),
            Err(Control::Return(v)) => Ok(v),
            Err(Control::Break) => Err(Error::new(at, "`break` outside of a loop")),
            Err(Control::Error(e)) => Err(e),
        };
        self.depth -= 1;
        res
    }

    fn eval_block(
        &mut self,
        stmts: &[Stmt],
        env: &mut Vec<(String, Val, bool)>,
    ) -> Result<Val, Control> {
        let mark = env.len();
        let mut last = Val::Unit;
        for stmt in stmts {
            self.tick(self.call_pos)?;
            match stmt {
                Stmt::Define {
                    name, var, value, ..
                } => {
                    let v = self.eval_expr(value, env)?;
                    if name != "_" {
                        if !*var
                            && let Some((_, slot, is_mut)) =
                                env.iter_mut().rev().find(|(n, _, _)| n == name)
                            && *is_mut
                        {
                            *slot = v;
                        } else {
                            env.push((name.clone(), v, *var));
                        }
                    }
                    last = Val::Unit;
                }
                Stmt::Destructure { pattern, value, .. } => {
                    let v = self.eval_expr(value, env)?;
                    let mut binds = Vec::new();
                    if !self.match_pattern(pattern, &v, &mut binds)? {
                        return Err(Control::Error(Error::new(
                            pattern.pos(),
                            "pattern did not match during compile-time evaluation",
                        )));
                    }
                    for (bname, bval) in binds {
                        if let Some((_, slot, is_mut)) =
                            env.iter_mut().rev().find(|(n, _, _)| n == &bname)
                            && *is_mut
                        {
                            *slot = bval;
                        } else {
                            env.push((bname, bval, false));
                        }
                    }
                    last = Val::Unit;
                }
                Stmt::Assign {
                    name,
                    fields,
                    at,
                    value,
                    pos,
                } => {
                    let v = self.eval_expr(value, env)?;
                    let idx_val = match at {
                        Some(pair) => Some(self.eval_expr(&pair.1, env)?),
                        None => None,
                    };
                    if let Some((_, slot, _)) = env.iter_mut().rev().find(|(n, _, _)| n == name) {
                        assign_target(slot, fields, idx_val, v, *pos)?;
                    } else {
                        return Err(Control::Error(Error::new(
                            *pos,
                            format!("unknown variable `{name}` during compile-time evaluation"),
                        )));
                    }
                    last = Val::Unit;
                }
                Stmt::Expr(e) => {
                    last = self.eval_expr(e, env)?;
                }
            }
        }
        env.truncate(mark);
        Ok(last)
    }

    fn eval_expr(
        &mut self,
        expr: &Expr,
        env: &mut Vec<(String, Val, bool)>,
    ) -> Result<Val, Control> {
        self.tick(expr.pos())?;
        match expr {
            Expr::Number {
                magnitude,
                negative,
                ..
            } => {
                let n = if *negative {
                    -(*magnitude as i128)
                } else {
                    *magnitude as i128
                };
                Ok(Val::Int(n))
            }
            Expr::Float { text, negative, .. } => {
                let f: f64 = text.replace('_', "").parse().unwrap_or(0.0);
                Ok(Val::Float(if *negative { -f } else { f }))
            }
            Expr::Text { text, .. } => Ok(Val::Str(String::from_utf8_lossy(text).into_owned())),
            Expr::Interp { parts, .. } => {
                let mut out = String::new();
                for part in parts {
                    match part {
                        Part::Text(bytes) => out.push_str(&String::from_utf8_lossy(bytes)),
                        Part::Expr(e) => {
                            let v = self.eval_expr(e, env)?;
                            out.push_str(&val_to_string(&v));
                        }
                    }
                }
                Ok(Val::Str(out))
            }
            Expr::Name { name, pos } => {
                if name == "true" {
                    return Ok(Val::Bool(true));
                }
                if name == "false" {
                    return Ok(Val::Bool(false));
                }
                if let Some((_, v, _)) = env.iter().rev().find(|(n, _, _)| n == name) {
                    return Ok(v.clone());
                }
                Err(Control::Error(Error::new(
                    *pos,
                    format!("name `{name}` is not bound during compile-time evaluation"),
                )))
            }
            Expr::Tuple { items, .. } => {
                if items.is_empty() {
                    return Ok(Val::Unit);
                }
                let mut vals = Vec::with_capacity(items.len());
                for it in items {
                    vals.push(self.eval_expr(it, env)?);
                }
                Ok(Val::Tuple(vals))
            }
            Expr::List { items, .. } => {
                let mut vals = Vec::with_capacity(items.len());
                for it in items {
                    vals.push(self.eval_expr(it, env)?);
                }
                Ok(Val::List(vals))
            }
            Expr::Case { name, payload, .. } => {
                if name == "true" && payload.is_none() {
                    return Ok(Val::Bool(true));
                }
                if name == "false" && payload.is_none() {
                    return Ok(Val::Bool(false));
                }
                let p = match payload {
                    Some(e) => Some(Box::new(self.eval_expr(e, env)?)),
                    None => None,
                };
                Ok(Val::Enum {
                    case: name.clone(),
                    payload: p,
                })
            }
            Expr::Field { of, name, pos } => {
                let target = self.eval_expr(of, env)?;
                match target {
                    Val::Struct { fields, .. } => fields
                        .into_iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, v)| v)
                        .ok_or_else(|| {
                            Control::Error(Error::new(*pos, format!("no field named `{name}`")))
                        }),
                    Val::Tuple(items) => {
                        let idx: usize = name.parse().map_err(|_| {
                            Control::Error(Error::new(*pos, format!("no tuple field `{name}`")))
                        })?;
                        items.into_iter().nth(idx).ok_or_else(|| {
                            Control::Error(Error::new(
                                *pos,
                                format!("tuple field `{name}` out of bounds"),
                            ))
                        })
                    }
                    Val::List(items) if name == "size" => Ok(Val::Int(items.len() as i128)),
                    Val::Str(s) if name == "size" => Ok(Val::Int(s.len() as i128)),
                    Val::Str(s) if name == "bytes" => Ok(Val::List(
                        s.as_bytes().iter().map(|&b| Val::Int(b as i128)).collect(),
                    )),
                    _ => Err(Control::Error(Error::new(
                        *pos,
                        format!("cannot read field `{name}` during compile-time evaluation"),
                    ))),
                }
            }
            Expr::Index { of, index, pos } => {
                let target = self.eval_expr(of, env)?;
                let idx = self.eval_expr(index, env)?;
                match (target, idx) {
                    (Val::List(items), Val::Int(i)) if i >= 0 && (i as usize) < items.len() => {
                        Ok(items[i as usize].clone())
                    }
                    (Val::Str(s), Val::Int(i)) if i >= 0 && (i as usize) < s.len() => {
                        Ok(Val::Int(s.as_bytes()[i as usize] as i128))
                    }
                    _ => Err(Control::Error(Error::new(
                        *pos,
                        "index out of bounds during compile-time evaluation",
                    ))),
                }
            }
            Expr::Slice { of, from, to, pos } => {
                let target = self.eval_expr(of, env)?;
                let Val::List(items) = target else {
                    return Err(Control::Error(Error::new(
                        *pos,
                        "cannot slice this value during compile-time evaluation",
                    )));
                };
                let start = match from {
                    Some(e) => match self.eval_expr(e, env)? {
                        Val::Int(n) if n >= 0 => n as usize,
                        _ => {
                            return Err(Control::Error(Error::new(
                                *pos,
                                "slice bound out of range during compile-time evaluation",
                            )));
                        }
                    },
                    None => 0,
                };
                let end = match to {
                    Some(e) => match self.eval_expr(e, env)? {
                        Val::Int(n) if n >= 0 => n as usize,
                        _ => {
                            return Err(Control::Error(Error::new(
                                *pos,
                                "slice bound out of range during compile-time evaluation",
                            )));
                        }
                    },
                    None => items.len(),
                };
                if start > end || end > items.len() {
                    return Err(Control::Error(Error::new(
                        *pos,
                        "slice out of bounds during compile-time evaluation",
                    )));
                }
                Ok(Val::List(items[start..end].to_vec()))
            }
            Expr::Arith {
                op,
                left,
                right,
                op_pos,
            } => {
                let l = self.eval_expr(left, env)?;
                let r = self.eval_expr(right, env)?;
                match (l, r) {
                    (Val::Int(a), Val::Int(b)) => {
                        let res = match op {
                            ArithOp::Add => a.checked_add(b),
                            ArithOp::Sub => a.checked_sub(b),
                            ArithOp::Mul => a.checked_mul(b),
                            ArithOp::Div => a.checked_div(b),
                            ArithOp::Rem => a.checked_rem(b),
                            ArithOp::Pow => u32::try_from(b).ok().and_then(|e| a.checked_pow(e)),
                        };
                        res.map(Val::Int).ok_or_else(|| {
                            Control::Error(Error::new(
                                *op_pos,
                                "arithmetic overflow during compile-time evaluation",
                            ))
                        })
                    }
                    (Val::Float(a), Val::Float(b)) => Ok(Val::Float(match op {
                        ArithOp::Add => a + b,
                        ArithOp::Sub => a - b,
                        ArithOp::Mul => a * b,
                        ArithOp::Div => a / b,
                        ArithOp::Rem => a % b,
                        ArithOp::Pow => a.powf(b),
                    })),
                    (Val::Float(a), Val::Int(b)) if matches!(op, ArithOp::Pow) => {
                        Ok(Val::Float(a.powf(b as f64)))
                    }
                    _ => Err(Control::Error(Error::new(
                        *op_pos,
                        "unsupported operands for arithmetic during compile-time evaluation",
                    ))),
                }
            }
            Expr::Match(m) => {
                let val = self.eval_expr(&m.of, env)?;
                for arm in &m.arms {
                    let mut binds = Vec::new();
                    if self.match_pattern(&arm.pattern, &val, &mut binds)? {
                        let mark = env.len();
                        env.extend(binds.into_iter().map(|(n, v)| (n, v, false)));
                        let res = self.eval_block(&arm.body, env);
                        env.truncate(mark);
                        return res;
                    }
                }
                Err(Control::Error(Error::new(
                    m.pos,
                    "no match arm matched during compile-time evaluation",
                )))
            }
            Expr::Loop(l) => {
                if let Some(r) = &l.range {
                    let Val::Int(from) = self.eval_expr(&r.from, env)? else {
                        return Err(Control::Error(Error::new(
                            l.pos,
                            "loop range start must be an integer",
                        )));
                    };
                    let Val::Int(to) = self.eval_expr(&r.to, env)? else {
                        return Err(Control::Error(Error::new(
                            l.pos,
                            "loop range end must be an integer",
                        )));
                    };
                    for i in from..to {
                        let mark = env.len();
                        if r.name != "_" {
                            env.push((r.name.clone(), Val::Int(i), false));
                        }
                        let res = self.eval_block(&l.body, env);
                        env.truncate(mark);
                        match res {
                            Ok(_) => {}
                            Err(Control::Break) => break,
                            Err(other) => return Err(other),
                        }
                    }
                    Ok(Val::Unit)
                } else if let Some(o) = &l.over {
                    let over = self.eval_expr(&o.value, env)?;
                    let Val::List(items) = over else {
                        return Err(Control::Error(Error::new(
                            l.pos,
                            "loop over must iterate a list",
                        )));
                    };
                    for item in items {
                        let mark = env.len();
                        if o.name != "_" {
                            env.push((o.name.clone(), item, false));
                        }
                        let res = self.eval_block(&l.body, env);
                        env.truncate(mark);
                        match res {
                            Ok(_) => {}
                            Err(Control::Break) => break,
                            Err(other) => return Err(other),
                        }
                    }
                    Ok(Val::Unit)
                } else {
                    loop {
                        self.tick(l.pos)?;
                        match self.eval_block(&l.body, env) {
                            Ok(_) => {}
                            Err(Control::Break) => break,
                            Err(other) => return Err(other),
                        }
                    }
                    Ok(Val::Unit)
                }
            }
            Expr::Break { .. } => Err(Control::Break),
            Expr::Return { value, .. } => {
                let v = match value {
                    Some(e) => self.eval_expr(e, env)?,
                    None => Val::Unit,
                };
                Err(Control::Return(v))
            }
            Expr::Call(c) => self.eval_call(c, env),
            other => Err(Control::Error(Error::new(
                other.pos(),
                "expression is not supported during compile-time code evaluation",
            ))),
        }
    }

    fn eval_call(&mut self, c: &Call, env: &mut Vec<(String, Val, bool)>) -> Result<Val, Control> {
        // `code { ... }` quotation: splice `run(...)` and apply hygiene.
        if is_code_expr(c)
            && self.defs.function(c.name_pos, "code").is_none()
            && !env.iter().any(|(n, _, _)| n == "code")
        {
            let Expr::Lambda(l) = &c.args[0].value else {
                unreachable!("is_code_expr");
            };
            *self.hygiene += 1;
            let hid = *self.hygiene;
            let mut local_renames = HashMap::new();
            collect_local_bindings(&l.body, hid, &mut local_renames);
            let mut quoted_stmts = Vec::with_capacity(l.body.len());
            for stmt in &l.body {
                quoted_stmts.push(self.quote_stmt(stmt, env, &local_renames)?);
            }
            return Ok(Val::Code(CodeVal::from_stmts(
                quoted_stmts,
                self.defs,
                self.value_calls,
            )));
        }

        // General-purpose compile-time core-term inspection & construction intrinsics.
        if c.qualifier.is_none() && c.through.is_none() {
            if (c.callee == "__push" || c.callee == "push") && c.args.len() == 2 {
                let mut list = match self.eval_expr(&c.args[0].value, env)? {
                    Val::List(items) => items,
                    _ => {
                        return Err(Control::Error(Error::new(c.pos, "`push` requires a list")));
                    }
                };
                let item = self.eval_expr(&c.args[1].value, env)?;
                list.push(item);
                return Ok(Val::List(list));
            }
            if (c.callee == "__append" || c.callee == "append") && c.args.len() == 2 {
                let mut a = match self.eval_expr(&c.args[0].value, env)? {
                    Val::List(items) => items,
                    _ => {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`append` requires a list",
                        )));
                    }
                };
                let b = match self.eval_expr(&c.args[1].value, env)? {
                    Val::List(items) => items,
                    _ => {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`append` requires a list",
                        )));
                    }
                };
                a.extend(b);
                return Ok(Val::List(a));
            }
            if c.callee == "__utf8" && c.args.len() == 1 {
                let Val::List(items) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__utf8` requires a byte slice",
                    )));
                };
                let mut bytes = Vec::with_capacity(items.len());
                for item in items {
                    let Val::Int(n) = item else {
                        return Err(Control::Error(Error::new(c.pos, "`__utf8` requires bytes")));
                    };
                    let Ok(b) = u8::try_from(n) else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__utf8` byte out of range",
                        )));
                    };
                    bytes.push(b);
                }
                return match String::from_utf8(bytes) {
                    Ok(s) => Ok(Val::Enum {
                        case: "ok".to_string(),
                        payload: Some(Box::new(Val::Str(s))),
                    }),
                    Err(e) => Ok(Val::Enum {
                        case: "err".to_string(),
                        payload: Some(Box::new(Val::Struct {
                            fields: vec![(
                                "at".to_string(),
                                Val::Int(e.utf8_error().valid_up_to() as i128),
                            )],
                        })),
                    }),
                };
            }
            if let Some(res) = self.eval_code_intrinsic(c, env) {
                return res;
            }
        }

        // Built-in trait calls `Eq.eq`, `Ord.compare`, and `Fmt.fmt`.
        if let Some((q, _)) = &c.qualifier {
            if q == "Fmt" && c.callee == "fmt" && c.args.len() == 1 {
                let v = self.eval_expr(&c.args[0].value, env)?;
                return Ok(Val::Str(val_to_string(&v)));
            }
            if q == "Eq" && c.callee == "eq" && c.args.len() == 2 {
                let a = self.eval_expr(&c.args[0].value, env)?;
                let b = self.eval_expr(&c.args[1].value, env)?;
                return Ok(Val::Bool(vals_equal(&a, &b)));
            }
            if q == "Ord" && c.callee == "compare" && c.args.len() == 2 {
                let a = self.eval_expr(&c.args[0].value, env)?;
                let b = self.eval_expr(&c.args[1].value, env)?;
                let case = match vals_cmp(&a, &b) {
                    Some(std::cmp::Ordering::Less) => "less",
                    Some(std::cmp::Ordering::Equal) => "equal",
                    Some(std::cmp::Ordering::Greater) => "greater",
                    None => {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "cannot compare values during compile-time evaluation",
                        )));
                    }
                };
                return Ok(Val::Enum {
                    case: case.to_string(),
                    payload: None,
                });
            }
            // Qualified enum case constructor `Enum.case(...)`.
            if let Some((_, at)) = &c.qualifier
                && self.defs.enum_with_args_at(*at, q).is_some()
            {
                let payload = if let Some(a) = c.args.first() {
                    Some(Box::new(self.eval_expr(&a.value, env)?))
                } else {
                    None
                };
                return Ok(Val::Enum {
                    case: c.callee.clone(),
                    payload,
                });
            }
        }

        // Struct construction (including struct update `S(..base, field: val)`).
        if c.qualifier.is_none()
            && c.through.is_none()
            && let Some((s, _)) = self.defs.struct_with_args_at(c.name_pos, &c.callee)
        {
            let def = &self.defs.file.structs[s];
            if let Some(base) = c.base() {
                let base_val = self.eval_expr(&base.value, env)?;
                let Val::Struct {
                    fields: base_fields,
                } = base_val
                else {
                    return Err(Control::Error(Error::new(
                        base.value.pos(),
                        format!("expected `{}` as struct update base", def.name),
                    )));
                };
                let mut fields: Vec<(String, Val)> = def
                    .fields
                    .iter()
                    .map(|f| {
                        let v = base_fields
                            .iter()
                            .find(|(n, _)| n == &f.name)
                            .map_or(Val::Unit, |(_, v)| v.clone());
                        (f.name.clone(), v)
                    })
                    .collect();
                for arg in c.field_args() {
                    if let Some((name, _)) = &arg.name
                        && let Some(slot) = fields.iter_mut().find(|(n, _)| n == name)
                    {
                        slot.1 = self.eval_expr(&arg.value, env)?;
                    }
                }
                return Ok(Val::Struct { fields });
            }
            let mut fields = Vec::with_capacity(def.fields.len());
            for (idx, field) in def.fields.iter().enumerate() {
                let val = if let Some(arg) = c
                    .args
                    .iter()
                    .find(|a| a.name.as_ref().is_some_and(|(n, _)| n == &field.name))
                    .or_else(|| c.args.get(idx).filter(|a| a.name.is_none()))
                {
                    self.eval_expr(&arg.value, env)?
                } else if let Some(default) = &field.default {
                    self.eval_expr(default, env)?
                } else {
                    Val::Unit
                };
                fields.push((field.name.clone(), val));
            }
            return Ok(Val::Struct { fields });
        }

        // User-defined pure function call.
        if c.qualifier.is_none()
            && c.through.is_none()
            && let Some(f) = self.defs.function(c.name_pos, &c.callee)
        {
            let sig = &self.defs.signatures[f];
            let func = &self.defs.file.functions[f];
            let places = params_of(&sig.params, sig.by_position(), &c.args).ok_or_else(|| {
                Control::Error(Error::new(
                    c.pos,
                    format!("could not match arguments for `{}`", func.name),
                ))
            })?;
            let mut arg_vals: Vec<Option<Val>> = vec![None; sig.params.len()];
            for (arg, at) in c.args.iter().zip(places) {
                arg_vals[at] = Some(self.eval_expr(&arg.value, env)?);
            }
            for (i, slot) in arg_vals.iter_mut().enumerate() {
                if slot.is_none()
                    && let Some(default_expr) = &func.params[i].default
                {
                    *slot = Some(self.eval_expr(default_expr, &mut Vec::new())?);
                }
            }
            let args: Vec<Val> = arg_vals
                .into_iter()
                .map(|v| v.unwrap_or(Val::Unit))
                .collect();
            return self.call_function(f, args, c.pos).map_err(Control::Error);
        }

        Err(Control::Error(Error::new(
            c.pos,
            format!(
                "call to `{}` is not supported during compile-time code evaluation",
                c.callee
            ),
        )))
    }

    /// Qualifies a free name written inside `code { ... }` in a non-entry module
    /// so it continues to resolve to the defining module's item after splicing
    /// into any caller module.
    fn qualify_name(&self, name: &str, pos: Pos) -> String {
        if name.contains('@') || of_prelude(pos) {
            return name.to_string();
        }
        let m = module_of(pos);
        if m == 0 {
            return name.to_string();
        }
        if let Some((home, orig)) = self.defs.resolution.import_of(m, name)
            && let Some(home_mod) = self.defs.resolution.modules.get(&home)
        {
            return format!("{orig}@{}", home_mod.name);
        }
        if let Some(cur_mod) = self.defs.resolution.modules.get(&m) {
            let defined_here = self.defs.function_names.get_in(m, name).is_some()
                || self.defs.types.get_in(m, name).is_some()
                || self.defs.effect_names.get_in(m, name).is_some();
            if defined_here {
                return format!("{name}@{}", cur_mod.name);
            }
        }
        name.to_string()
    }

    fn qualify_type(&self, ty: &crate::parser::Type) -> crate::parser::Type {
        let mut out = ty.clone();
        if !out.name.is_empty() {
            out.name = self.qualify_name(&out.name, out.pos);
        }
        out.args = out.args.iter().map(|a| self.qualify_type(a)).collect();
        out
    }

    /// Quotes a statement inside `code { ... }`, evaluating `run(...)` splices
    /// and hygienically renaming locally bound names.
    fn quote_stmt(
        &mut self,
        stmt: &Stmt,
        env: &mut Vec<(String, Val, bool)>,
        renames: &HashMap<String, String>,
    ) -> Result<Stmt, Control> {
        match stmt {
            Stmt::Define {
                name,
                pos,
                var,
                ty,
                value,
            } => {
                let new_name = renames.get(name).cloned().unwrap_or_else(|| name.clone());
                let value = self.quote_expr(value, env, renames)?;
                Ok(Stmt::Define {
                    name: new_name,
                    pos: *pos,
                    var: *var,
                    ty: ty.as_ref().map(|t| self.qualify_type(t)),
                    value,
                })
            }
            Stmt::Destructure { pattern, ty, value } => {
                let pattern = rename_pattern(pattern, renames);
                let value = self.quote_expr(value, env, renames)?;
                Ok(Stmt::Destructure {
                    pattern,
                    ty: ty.as_ref().map(|t| self.qualify_type(t)),
                    value,
                })
            }
            Stmt::Assign {
                name,
                pos,
                fields,
                at,
                value,
            } => {
                let new_name = renames.get(name).cloned().unwrap_or_else(|| name.clone());
                let at = match at {
                    Some(pair) => Some(Box::new((
                        self.quote_expr(&pair.0, env, renames)?,
                        self.quote_expr(&pair.1, env, renames)?,
                    ))),
                    None => None,
                };
                let value = self.quote_expr(value, env, renames)?;
                Ok(Stmt::Assign {
                    name: new_name,
                    pos: *pos,
                    fields: fields.clone(),
                    at,
                    value,
                })
            }
            Stmt::Expr(e) => Ok(Stmt::Expr(self.quote_expr(e, env, renames)?)),
        }
    }

    fn quote_expr(
        &mut self,
        expr: &Expr,
        env: &mut Vec<(String, Val, bool)>,
        renames: &HashMap<String, String>,
    ) -> Result<Expr, Control> {
        // `run(c)` splice inside `code { ... }`:
        if let Expr::Call(c) = expr
            && is_run_expr(c)
            && c.args.len() == 1
        {
            let v = self.eval_expr(&c.args[0].value, env)?;
            return match v {
                Val::Code(cv) => Ok(cv.into_expr(c.pos)),
                other => val_to_expr(other, c.pos).ok_or_else(|| {
                    Control::Error(Error::new(c.pos, "`run(...)` requires a `Code[...]` value"))
                }),
            };
        }

        match expr {
            Expr::Name { name, pos } => {
                let new_name = renames
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| self.qualify_name(name, *pos));
                Ok(Expr::Name {
                    name: new_name,
                    pos: *pos,
                })
            }
            Expr::Call(c) => {
                let through = match &c.through {
                    Some(t) => Some(Box::new(self.quote_expr(t, env, renames)?)),
                    None => None,
                };
                let mut args = Vec::with_capacity(c.args.len());
                for a in &c.args {
                    let mut a = a.clone();
                    a.value = self.quote_expr(&a.value, env, renames)?;
                    args.push(a);
                }
                // Beta-reduce immediately-invoked zero-arg lambda `({ e })()`
                // produced by `run(first)()` into `e` directly.
                if let Some(t) = &through
                    && let Expr::Lambda(l) = &**t
                    && l.params.is_empty()
                    && args.is_empty()
                {
                    return Ok(stmts_to_expr(l.body.clone(), c.pos));
                }
                let mut new_c = c.clone();
                if through.is_none() {
                    if let Some((q, qpos)) = &new_c.qualifier {
                        new_c.qualifier = Some((self.qualify_name(q, *qpos), *qpos));
                    } else {
                        new_c.callee = renames
                            .get(&new_c.callee)
                            .cloned()
                            .unwrap_or_else(|| self.qualify_name(&new_c.callee, new_c.name_pos));
                    }
                }
                new_c.through = through;
                new_c.args = args;
                Ok(Expr::Call(new_c))
            }
            Expr::Arith {
                op,
                left,
                right,
                op_pos,
            } => Ok(Expr::Arith {
                op: *op,
                left: Box::new(self.quote_expr(left, env, renames)?),
                right: Box::new(self.quote_expr(right, env, renames)?),
                op_pos: *op_pos,
            }),
            Expr::Field { of, name, pos } => Ok(Expr::Field {
                of: Box::new(self.quote_expr(of, env, renames)?),
                name: name.clone(),
                pos: *pos,
            }),
            Expr::Case { name, pos, payload } => Ok(Expr::Case {
                name: name.clone(),
                pos: *pos,
                payload: match payload {
                    Some(p) => Some(Box::new(self.quote_expr(p, env, renames)?)),
                    None => None,
                },
            }),
            Expr::Tuple { pos, items } => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.quote_expr(it, env, renames)?);
                }
                Ok(Expr::Tuple {
                    pos: *pos,
                    items: out,
                })
            }
            Expr::List { pos, items } => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.quote_expr(it, env, renames)?);
                }
                Ok(Expr::List {
                    pos: *pos,
                    items: out,
                })
            }
            Expr::Match(m) => {
                let of = self.quote_expr(&m.of, env, renames)?;
                let mut arms = Vec::with_capacity(m.arms.len());
                for arm in &m.arms {
                    let pattern = rename_pattern(&arm.pattern, renames);
                    let mut body = Vec::with_capacity(arm.body.len());
                    for s in &arm.body {
                        body.push(self.quote_stmt(s, env, renames)?);
                    }
                    arms.push(Arm {
                        pattern,
                        body,
                        end: arm.end,
                    });
                }
                Ok(Expr::Match(Box::new(Match {
                    pos: m.pos,
                    of,
                    arms,
                    form: m.form,
                    checked: m.checked.clone(),
                })))
            }
            Expr::Lambda(l) => {
                let mut body = Vec::with_capacity(l.body.len());
                for s in &l.body {
                    body.push(self.quote_stmt(s, env, renames)?);
                }
                let mut new_l = (**l).clone();
                new_l.params = new_l
                    .params
                    .into_iter()
                    .map(|(n, p)| (renames.get(&n).cloned().unwrap_or(n), p))
                    .collect();
                new_l.body = body;
                Ok(Expr::Lambda(Box::new(new_l)))
            }
            Expr::Loop(l) => Ok(Expr::Loop(Box::new(self.quote_loop(l, env, renames)?))),
            Expr::For(f) => {
                let mut new_f = (**f).clone();
                new_f.indices = new_f
                    .indices
                    .into_iter()
                    .map(|(n, p)| (renames.get(&n).cloned().unwrap_or(n), p))
                    .collect();
                new_f.round = self.quote_loop(&f.round, env, renames)?;
                Ok(Expr::For(Box::new(new_f)))
            }
            Expr::Index { of, index, pos } => Ok(Expr::Index {
                of: Box::new(self.quote_expr(of, env, renames)?),
                index: Box::new(self.quote_expr(index, env, renames)?),
                pos: *pos,
            }),
            Expr::Slice { of, from, to, pos } => Ok(Expr::Slice {
                of: Box::new(self.quote_expr(of, env, renames)?),
                from: match from {
                    Some(f) => Some(Box::new(self.quote_expr(f, env, renames)?)),
                    None => None,
                },
                to: match to {
                    Some(t) => Some(Box::new(self.quote_expr(t, env, renames)?)),
                    None => None,
                },
                pos: *pos,
            }),
            Expr::Interp { pos, parts } => {
                let mut out = Vec::with_capacity(parts.len());
                for part in parts {
                    match part {
                        Part::Text(b) => out.push(Part::Text(b.clone())),
                        Part::Expr(e) => out.push(Part::Expr(self.quote_expr(e, env, renames)?)),
                    }
                }
                Ok(Expr::Interp {
                    pos: *pos,
                    parts: out,
                })
            }
            Expr::Return { pos, value } => Ok(Expr::Return {
                pos: *pos,
                value: match value {
                    Some(v) => Some(Box::new(self.quote_expr(v, env, renames)?)),
                    None => None,
                },
            }),
            other => Ok(other.clone()),
        }
    }

    fn quote_loop(
        &mut self,
        l: &Loop,
        env: &mut Vec<(String, Val, bool)>,
        renames: &HashMap<String, String>,
    ) -> Result<Loop, Control> {
        let mut new_l = l.clone();
        if let Some(r) = &mut new_l.range {
            if let Some(renamed) = renames.get(&r.name) {
                r.name = renamed.clone();
            }
            r.from = self.quote_expr(&r.from, env, renames)?;
            r.to = self.quote_expr(&r.to, env, renames)?;
        }
        if let Some(o) = &mut new_l.over {
            if let Some(renamed) = renames.get(&o.name) {
                o.name = renamed.clone();
            }
            o.value = self.quote_expr(&o.value, env, renames)?;
        }
        if let Some(d) = &mut new_l.decreases {
            *d = self.quote_expr(d, env, renames)?;
        }
        for inv in &mut new_l.invariants {
            *inv = self.quote_expr(inv, env, renames)?;
        }
        let mut body = Vec::with_capacity(l.body.len());
        for s in &l.body {
            body.push(self.quote_stmt(s, env, renames)?);
        }
        new_l.body = body;
        Ok(new_l)
    }

    fn match_pattern(
        &self,
        pattern: &Pattern,
        val: &Val,
        binds: &mut Vec<(String, Val)>,
    ) -> Result<bool, Control> {
        match pattern {
            Pattern::Bind { name, .. } => {
                if name != "_" {
                    binds.push((name.clone(), val.clone()));
                }
                Ok(true)
            }
            Pattern::Number {
                magnitude,
                negative,
                ..
            } => {
                let n = if *negative {
                    -(*magnitude as i128)
                } else {
                    *magnitude as i128
                };
                Ok(matches!(val, Val::Int(v) if *v == n))
            }
            Pattern::Text { text, .. } => {
                let s = String::from_utf8_lossy(text);
                Ok(matches!(val, Val::Str(v) if v == s.as_ref()))
            }
            Pattern::Tuple { items, .. } => {
                let Val::Tuple(vs) = val else {
                    return Ok(false);
                };
                if items.len() != vs.len() {
                    return Ok(false);
                }
                for (p, v) in items.iter().zip(vs) {
                    if !self.match_pattern(p, v, binds)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Pattern::List { items, .. } => {
                let Val::List(vs) = val else {
                    return Ok(false);
                };
                if items.len() != vs.len() {
                    return Ok(false);
                }
                for (p, v) in items.iter().zip(vs) {
                    if !self.match_pattern(p, v, binds)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Pattern::Case { name, inner, .. } => match val {
                Val::Bool(b) => Ok((*b && name == "true") || (!*b && name == "false")),
                Val::Enum { case, payload } => {
                    if case != name {
                        return Ok(false);
                    }
                    match (inner, payload) {
                        (None, _) => Ok(true),
                        (Some(p), Some(v)) => self.match_pattern(p, v, binds),
                        (Some(_), None) => Ok(false),
                    }
                }
                Val::Code(cv) => {
                    let (kind, label) = self.code_kind(cv);
                    if kind != name {
                        return Ok(false);
                    }
                    match inner {
                        None => Ok(true),
                        Some(p) => self.match_pattern(p, &Val::Str(label), binds),
                    }
                }
                _ => Ok(false),
            },
            Pattern::Code { body, .. } => {
                let Val::Code(cv) = val else {
                    return Ok(false);
                };
                let mut code_binds: Vec<(String, CodeVal)> = Vec::new();
                let stmts = cv.to_stmts();
                if self.match_code_stmts(body, &stmts, &mut code_binds) {
                    for (name, cv) in code_binds {
                        binds.push((name, Val::Code(cv)));
                    }
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
        }
    }

    fn match_code_stmts(
        &self,
        pat: &[Stmt],
        target: &[Stmt],
        binds: &mut Vec<(String, CodeVal)>,
    ) -> bool {
        if pat.len() != target.len() {
            return false;
        }
        for (p, t) in pat.iter().zip(target) {
            match (p, t) {
                (Stmt::Expr(pe), Stmt::Expr(te)) => {
                    if !self.match_code_expr(pe, te, binds) {
                        return false;
                    }
                }
                (
                    Stmt::Define {
                        name: pn,
                        var: pv,
                        value: pval,
                        ..
                    },
                    Stmt::Define {
                        name: tn,
                        var: tv,
                        value: tval,
                        ..
                    },
                ) => {
                    if pn != tn || pv != tv || !self.match_code_expr(pval, tval, binds) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }

    fn match_code_expr(
        &self,
        pat: &Expr,
        target: &Expr,
        binds: &mut Vec<(String, CodeVal)>,
    ) -> bool {
        if let Some((name, _)) = run_pattern_var(pat) {
            if name != "_" {
                binds.push((
                    name.to_string(),
                    CodeVal::from_expr(target.clone(), self.defs, self.value_calls),
                ));
            }
            return true;
        }
        match (pat, target) {
            (
                Expr::Number {
                    magnitude: pm,
                    negative: pn,
                    ..
                },
                Expr::Number {
                    magnitude: tm,
                    negative: tn,
                    ..
                },
            ) => pm == tm && pn == tn,
            (
                Expr::Float {
                    text: pt,
                    negative: pn,
                    ..
                },
                Expr::Float {
                    text: tt,
                    negative: tn,
                    ..
                },
            ) => pt == tt && pn == tn,
            (Expr::Text { text: pt, .. }, Expr::Text { text: tt, .. }) => pt == tt,
            (Expr::Name { name: pn, .. }, Expr::Name { name: tn, .. }) => pn == tn,
            (
                Expr::Arith {
                    op: po,
                    left: pl,
                    right: pr,
                    ..
                },
                Expr::Arith {
                    op: to,
                    left: tl,
                    right: tr,
                    ..
                },
            ) => {
                po == to
                    && self.match_code_expr(pl, tl, binds)
                    && self.match_code_expr(pr, tr, binds)
            }
            (
                Expr::Field {
                    of: po, name: pn, ..
                },
                Expr::Field {
                    of: to, name: tn, ..
                },
            ) => pn == tn && self.match_code_expr(po, to, binds),
            (
                Expr::Case {
                    name: pn,
                    payload: pp,
                    ..
                },
                Expr::Case {
                    name: tn,
                    payload: tp,
                    ..
                },
            ) => {
                pn == tn
                    && match (pp, tp) {
                        (None, None) => true,
                        (Some(p), Some(t)) => self.match_code_expr(p, t, binds),
                        _ => false,
                    }
            }
            (Expr::Tuple { items: pi, .. }, Expr::Tuple { items: ti, .. })
            | (Expr::List { items: pi, .. }, Expr::List { items: ti, .. }) => {
                pi.len() == ti.len()
                    && pi
                        .iter()
                        .zip(ti)
                        .all(|(p, t)| self.match_code_expr(p, t, binds))
            }
            (
                Expr::Index {
                    of: po, index: pi, ..
                },
                Expr::Index {
                    of: to, index: ti, ..
                },
            ) => self.match_code_expr(po, to, binds) && self.match_code_expr(pi, ti, binds),
            (Expr::Call(pc), Expr::Call(tc)) => {
                let q_eq =
                    pc.qualifier.as_ref().map(|(q, _)| q) == tc.qualifier.as_ref().map(|(q, _)| q);
                let through_eq = match (&pc.through, &tc.through) {
                    (None, None) => true,
                    (Some(p), Some(t)) => self.match_code_expr(p, t, binds),
                    _ => false,
                };
                q_eq && through_eq
                    && pc.callee == tc.callee
                    && pc.args.len() == tc.args.len()
                    && pc
                        .args
                        .iter()
                        .zip(&tc.args)
                        .all(|(pa, ta)| self.match_code_expr(&pa.value, &ta.value, binds))
            }
            (Expr::Match(pm), Expr::Match(tm)) => {
                if pm.form == Form::Not
                    && tm.form == Form::Not
                    && let (Expr::Call(pc), Expr::Call(tc)) = (&pm.of, &tm.of)
                    && pc.qualifier.as_ref().map(|(q, _)| q.as_str()) == Some("Eq")
                    && pc.callee == "eq"
                    && tc.qualifier.as_ref().map(|(q, _)| q.as_str()) == Some("Eq")
                    && tc.callee == "eq"
                    && (pm.pos == pc.pos) != (tm.pos == tc.pos)
                {
                    return false;
                }
                pm.form == tm.form
                    && pm.arms.len() == tm.arms.len()
                    && self.match_code_expr(&pm.of, &tm.of, binds)
                    && pm.arms.iter().zip(&tm.arms).all(|(pa, ta)| {
                        patterns_same_shape(&pa.pattern, &ta.pattern)
                            && self.match_code_stmts(&pa.body, &ta.body, binds)
                    })
            }
            (Expr::Lambda(pl), Expr::Lambda(tl)) => {
                pl.params.len() == tl.params.len()
                    && self.match_code_stmts(&pl.body, &tl.body, binds)
            }
            _ => false,
        }
    }
}

fn patterns_same_shape(a: &Pattern, b: &Pattern) -> bool {
    match (a, b) {
        (Pattern::Bind { name: an, .. }, Pattern::Bind { name: bn, .. }) => an == bn,
        (
            Pattern::Case {
                name: an,
                inner: ai,
                ..
            },
            Pattern::Case {
                name: bn,
                inner: bi,
                ..
            },
        ) => {
            an == bn
                && match (ai, bi) {
                    (None, None) => true,
                    (Some(x), Some(y)) => patterns_same_shape(x, y),
                    _ => false,
                }
        }
        (
            Pattern::Number {
                magnitude: am,
                negative: an,
                ..
            },
            Pattern::Number {
                magnitude: bm,
                negative: bn,
                ..
            },
        ) => am == bm && an == bn,
        (Pattern::Text { text: at, .. }, Pattern::Text { text: bt, .. }) => at == bt,
        (Pattern::Tuple { items: ai, .. }, Pattern::Tuple { items: bi, .. })
        | (Pattern::List { items: ai, .. }, Pattern::List { items: bi, .. }) => {
            ai.len() == bi.len() && ai.iter().zip(bi).all(|(x, y)| patterns_same_shape(x, y))
        }
        _ => false,
    }
}

fn vals_equal(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Int(x), Val::Int(y)) => x == y,
        (Val::Float(x), Val::Float(y)) => x == y,
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::Unit, Val::Unit) => true,
        (Val::Tuple(xs), Val::Tuple(ys)) | (Val::List(xs), Val::List(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| vals_equal(x, y))
        }
        (
            Val::Enum {
                case: ca,
                payload: pa,
            },
            Val::Enum {
                case: cb,
                payload: pb,
            },
        ) => {
            ca == cb
                && match (pa, pb) {
                    (None, None) => true,
                    (Some(x), Some(y)) => vals_equal(x, y),
                    _ => false,
                }
        }
        _ => false,
    }
}

fn vals_cmp(a: &Val, b: &Val) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Val::Int(x), Val::Int(y)) => Some(x.cmp(y)),
        (Val::Float(x), Val::Float(y)) => x.partial_cmp(y),
        (Val::Str(x), Val::Str(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

fn val_to_string(v: &Val) -> String {
    match v {
        Val::Int(n) => n.to_string(),
        Val::Float(f) => f.to_string(),
        Val::Bool(b) => b.to_string(),
        Val::Str(s) => s.clone(),
        Val::Unit => "()".to_string(),
        Val::Code(cv) => cv.kind.1.clone(),
        _ => String::new(),
    }
}

fn val_to_expr(v: Val, pos: Pos) -> Option<Expr> {
    Some(match v {
        Val::Int(n) => Expr::Number {
            text: n.unsigned_abs().to_string(),
            magnitude: n.unsigned_abs(),
            negative: n < 0,
            pos,
        },
        Val::Bool(b) => Expr::Name {
            name: if b { "true" } else { "false" }.to_string(),
            pos,
        },
        Val::Str(s) => Expr::Text {
            text: s.into_bytes(),
            pos,
        },
        Val::Unit => Expr::Tuple {
            pos,
            items: Vec::new(),
        },
        Val::Tuple(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                out.push(val_to_expr(it, pos)?);
            }
            Expr::Tuple { pos, items: out }
        }
        Val::Code(cv) => cv.into_expr(pos),
        _ => return None,
    })
}

/// Collects all local variable names bound inside `stmts` (outside `run(...)`)
/// and assigns each a fresh hygienic name `name@code@<hid>`.
fn collect_local_bindings(stmts: &[Stmt], hid: usize, renames: &mut HashMap<String, String>) {
    for stmt in stmts {
        match stmt {
            Stmt::Define { name, value, .. } => {
                if name != "_" {
                    renames
                        .entry(name.clone())
                        .or_insert_with(|| format!("{name}@code@{hid}"));
                }
                collect_expr_bindings(value, hid, renames);
            }
            Stmt::Destructure { pattern, value, .. } => {
                collect_pattern_bindings(pattern, hid, renames);
                collect_expr_bindings(value, hid, renames);
            }
            Stmt::Expr(e) => collect_expr_bindings(e, hid, renames),
            Stmt::Assign { at, value, .. } => {
                if let Some(pair) = at {
                    collect_expr_bindings(&pair.0, hid, renames);
                    collect_expr_bindings(&pair.1, hid, renames);
                }
                collect_expr_bindings(value, hid, renames);
            }
        }
    }
}

fn collect_pattern_bindings(pattern: &Pattern, hid: usize, renames: &mut HashMap<String, String>) {
    match pattern {
        Pattern::Bind { name, .. } => {
            if name != "_" {
                renames
                    .entry(name.clone())
                    .or_insert_with(|| format!("{name}@code@{hid}"));
            }
        }
        Pattern::Case { inner: Some(p), .. } => collect_pattern_bindings(p, hid, renames),
        Pattern::Tuple { items, .. } | Pattern::List { items, .. } => {
            for p in items {
                collect_pattern_bindings(p, hid, renames);
            }
        }
        _ => {}
    }
}

fn collect_loop_bindings(l: &Loop, hid: usize, renames: &mut HashMap<String, String>) {
    if let Some(r) = &l.range {
        if r.name != "_" {
            renames
                .entry(r.name.clone())
                .or_insert_with(|| format!("{}@code@{hid}", r.name));
        }
        collect_expr_bindings(&r.from, hid, renames);
        collect_expr_bindings(&r.to, hid, renames);
    }
    if let Some(o) = &l.over {
        if o.name != "_" {
            renames
                .entry(o.name.clone())
                .or_insert_with(|| format!("{}@code@{hid}", o.name));
        }
        collect_expr_bindings(&o.value, hid, renames);
    }
    if let Some(d) = &l.decreases {
        collect_expr_bindings(d, hid, renames);
    }
    for inv in &l.invariants {
        collect_expr_bindings(inv, hid, renames);
    }
    collect_local_bindings(&l.body, hid, renames);
}

fn collect_expr_bindings(expr: &Expr, hid: usize, renames: &mut HashMap<String, String>) {
    if let Expr::Call(c) = expr
        && is_run_expr(c)
    {
        return;
    }
    match expr {
        Expr::Call(c) => {
            if let Some(t) = &c.through {
                collect_expr_bindings(t, hid, renames);
            }
            for a in &c.args {
                collect_expr_bindings(&a.value, hid, renames);
            }
        }
        Expr::Arith { left, right, .. } => {
            collect_expr_bindings(left, hid, renames);
            collect_expr_bindings(right, hid, renames);
        }
        Expr::Field { of, .. } => collect_expr_bindings(of, hid, renames),
        Expr::Case { payload, .. } => {
            if let Some(p) = payload {
                collect_expr_bindings(p, hid, renames);
            }
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for it in items {
                collect_expr_bindings(it, hid, renames);
            }
        }
        Expr::Index { of, index, .. } => {
            collect_expr_bindings(of, hid, renames);
            collect_expr_bindings(index, hid, renames);
        }
        Expr::Slice { of, from, to, .. } => {
            collect_expr_bindings(of, hid, renames);
            if let Some(f) = from {
                collect_expr_bindings(f, hid, renames);
            }
            if let Some(t) = to {
                collect_expr_bindings(t, hid, renames);
            }
        }
        Expr::Interp { parts, .. } => {
            for p in parts {
                if let Part::Expr(e) = p {
                    collect_expr_bindings(e, hid, renames);
                }
            }
        }
        Expr::Return { value, .. } => {
            if let Some(v) = value {
                collect_expr_bindings(v, hid, renames);
            }
        }
        Expr::Match(m) => {
            collect_expr_bindings(&m.of, hid, renames);
            for arm in &m.arms {
                collect_pattern_bindings(&arm.pattern, hid, renames);
                collect_local_bindings(&arm.body, hid, renames);
            }
        }
        Expr::Lambda(l) => {
            for (p_name, _) in &l.params {
                if p_name != "_" {
                    renames
                        .entry(p_name.clone())
                        .or_insert_with(|| format!("{p_name}@code@{hid}"));
                }
            }
            collect_local_bindings(&l.body, hid, renames);
        }
        Expr::Loop(l) => collect_loop_bindings(l, hid, renames),
        Expr::For(f) => {
            for (idx, _) in &f.indices {
                if idx != "_" {
                    renames
                        .entry(idx.clone())
                        .or_insert_with(|| format!("{idx}@code@{hid}"));
                }
            }
            collect_loop_bindings(&f.round, hid, renames);
        }
        Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Name { .. }
        | Expr::Break { .. } => {}
    }
}

fn rename_pattern(pattern: &Pattern, renames: &HashMap<String, String>) -> Pattern {
    match pattern {
        Pattern::Bind { name, pos, var } => Pattern::Bind {
            name: renames.get(name).cloned().unwrap_or_else(|| name.clone()),
            pos: *pos,
            var: *var,
        },
        Pattern::Case {
            qualifier,
            name,
            pos,
            inner,
        } => Pattern::Case {
            qualifier: qualifier.clone(),
            name: name.clone(),
            pos: *pos,
            inner: inner.as_ref().map(|p| Box::new(rename_pattern(p, renames))),
        },
        Pattern::Tuple { pos, items } => Pattern::Tuple {
            pos: *pos,
            items: items.iter().map(|p| rename_pattern(p, renames)).collect(),
        },
        Pattern::List { pos, items } => Pattern::List {
            pos: *pos,
            items: items.iter().map(|p| rename_pattern(p, renames)).collect(),
        },
        other => other.clone(),
    }
}

/// Finds the `Call` at `(target_pos, target_end)` inside `stmts`.
fn find_call_in_stmts(stmts: &[Stmt], target_pos: Pos, target_end: Pos) -> Option<&Call> {
    for stmt in stmts {
        let found = match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => {
                find_call_in_expr(value, target_pos, target_end)
            }
            Stmt::Assign { at, value, .. } => at
                .as_deref()
                .and_then(|(a, b)| {
                    find_call_in_expr(a, target_pos, target_end)
                        .or_else(|| find_call_in_expr(b, target_pos, target_end))
                })
                .or_else(|| find_call_in_expr(value, target_pos, target_end)),
            Stmt::Expr(e) => find_call_in_expr(e, target_pos, target_end),
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

fn find_call_in_expr(expr: &Expr, target_pos: Pos, target_end: Pos) -> Option<&Call> {
    match expr {
        Expr::Call(c) => {
            if c.pos == target_pos && c.end == target_end {
                return Some(c);
            }
            if let Some(t) = &c.through
                && let Some(found) = find_call_in_expr(t, target_pos, target_end)
            {
                return Some(found);
            }
            for a in &c.args {
                if let Some(found) = find_call_in_expr(&a.value, target_pos, target_end) {
                    return Some(found);
                }
            }
            None
        }
        Expr::Arith { left, right, .. } => find_call_in_expr(left, target_pos, target_end)
            .or_else(|| find_call_in_expr(right, target_pos, target_end)),
        Expr::Field { of, .. } => find_call_in_expr(of, target_pos, target_end),
        Expr::Case { payload, .. } => payload
            .as_deref()
            .and_then(|p| find_call_in_expr(p, target_pos, target_end)),
        Expr::Tuple { items, .. } | Expr::List { items, .. } => items
            .iter()
            .find_map(|i| find_call_in_expr(i, target_pos, target_end)),
        Expr::Match(m) => find_call_in_expr(&m.of, target_pos, target_end).or_else(|| {
            m.arms
                .iter()
                .find_map(|a| find_call_in_stmts(&a.body, target_pos, target_end))
        }),
        Expr::Lambda(l) => find_call_in_stmts(&l.body, target_pos, target_end),
        Expr::Index { of, index, .. } => find_call_in_expr(of, target_pos, target_end)
            .or_else(|| find_call_in_expr(index, target_pos, target_end)),
        Expr::Slice { of, from, to, .. } => find_call_in_expr(of, target_pos, target_end)
            .or_else(|| {
                from.as_deref()
                    .and_then(|e| find_call_in_expr(e, target_pos, target_end))
            })
            .or_else(|| {
                to.as_deref()
                    .and_then(|e| find_call_in_expr(e, target_pos, target_end))
            }),
        Expr::Loop(l) => l
            .range
            .as_ref()
            .and_then(|r| {
                find_call_in_expr(&r.from, target_pos, target_end)
                    .or_else(|| find_call_in_expr(&r.to, target_pos, target_end))
            })
            .or_else(|| {
                l.over
                    .as_ref()
                    .and_then(|o| find_call_in_expr(&o.value, target_pos, target_end))
            })
            .or_else(|| find_call_in_stmts(&l.body, target_pos, target_end)),
        Expr::For(f) => find_call_in_stmts(&f.round.body, target_pos, target_end),
        Expr::Interp { parts, .. } => parts.iter().find_map(|p| match p {
            Part::Expr(e) => find_call_in_expr(e, target_pos, target_end),
            Part::Text(_) => None,
        }),
        Expr::Return { value, .. } => value
            .as_deref()
            .and_then(|v| find_call_in_expr(v, target_pos, target_end)),
        _ => None,
    }
}

/// Replaces the `Expr::Call` at `(target_pos, target_end)` inside `stmts` with `replacement`.
fn replace_call_in_stmts(
    stmts: &mut [Stmt],
    target_pos: Pos,
    target_end: Pos,
    replacement: &Expr,
) -> bool {
    for stmt in stmts {
        let done = match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => {
                replace_call_in_expr(value, target_pos, target_end, replacement)
            }
            Stmt::Assign { at, value, .. } => {
                let mut hit = false;
                if let Some(at) = at {
                    hit |= replace_call_in_expr(&mut at.0, target_pos, target_end, replacement);
                    hit |= replace_call_in_expr(&mut at.1, target_pos, target_end, replacement);
                }
                hit || replace_call_in_expr(value, target_pos, target_end, replacement)
            }
            Stmt::Expr(e) => replace_call_in_expr(e, target_pos, target_end, replacement),
        };
        if done {
            return true;
        }
    }
    false
}

fn replace_call_in_expr(
    expr: &mut Expr,
    target_pos: Pos,
    target_end: Pos,
    replacement: &Expr,
) -> bool {
    if let Expr::Call(c) = expr
        && c.pos == target_pos
        && c.end == target_end
    {
        *expr = replacement.clone();
        return true;
    }
    match expr {
        Expr::Call(c) => {
            if let Some(t) = &mut c.through
                && replace_call_in_expr(t, target_pos, target_end, replacement)
            {
                return true;
            }
            for a in &mut c.args {
                if replace_call_in_expr(&mut a.value, target_pos, target_end, replacement) {
                    return true;
                }
            }
            false
        }
        Expr::Arith { left, right, .. } => {
            replace_call_in_expr(left, target_pos, target_end, replacement)
                || replace_call_in_expr(right, target_pos, target_end, replacement)
        }
        Expr::Field { of, .. } => replace_call_in_expr(of, target_pos, target_end, replacement),
        Expr::Case { payload, .. } => payload
            .as_deref_mut()
            .is_some_and(|p| replace_call_in_expr(p, target_pos, target_end, replacement)),
        Expr::Tuple { items, .. } | Expr::List { items, .. } => items
            .iter_mut()
            .any(|i| replace_call_in_expr(i, target_pos, target_end, replacement)),
        Expr::Match(m) => {
            replace_call_in_expr(&mut m.of, target_pos, target_end, replacement)
                || m.arms.iter_mut().any(|a| {
                    replace_call_in_stmts(&mut a.body, target_pos, target_end, replacement)
                })
        }
        Expr::Lambda(l) => replace_call_in_stmts(&mut l.body, target_pos, target_end, replacement),
        Expr::Index { of, index, .. } => {
            replace_call_in_expr(of, target_pos, target_end, replacement)
                || replace_call_in_expr(index, target_pos, target_end, replacement)
        }
        Expr::Slice { of, from, to, .. } => {
            replace_call_in_expr(of, target_pos, target_end, replacement)
                || from
                    .as_deref_mut()
                    .is_some_and(|e| replace_call_in_expr(e, target_pos, target_end, replacement))
                || to
                    .as_deref_mut()
                    .is_some_and(|e| replace_call_in_expr(e, target_pos, target_end, replacement))
        }
        Expr::Loop(l) => {
            l.range.as_mut().is_some_and(|r| {
                replace_call_in_expr(&mut r.from, target_pos, target_end, replacement)
                    || replace_call_in_expr(&mut r.to, target_pos, target_end, replacement)
            }) || l.over.as_mut().is_some_and(|o| {
                replace_call_in_expr(&mut o.value, target_pos, target_end, replacement)
            }) || replace_call_in_stmts(&mut l.body, target_pos, target_end, replacement)
        }
        Expr::For(f) => {
            replace_call_in_stmts(&mut f.round.body, target_pos, target_end, replacement)
        }
        Expr::Interp { parts, .. } => parts.iter_mut().any(|p| match p {
            Part::Expr(e) => replace_call_in_expr(e, target_pos, target_end, replacement),
            Part::Text(_) => false,
        }),
        Expr::Return { value, .. } => value
            .as_deref_mut()
            .is_some_and(|v| replace_call_in_expr(v, target_pos, target_end, replacement)),
        _ => false,
    }
}

fn next_pos(line: usize, counter: &mut usize) -> Pos {
    *counter += 1;
    Pos {
        line,
        col: MADE_CODE + *counter,
    }
}

/// Assigns fresh unique synthetic positions on `line` (preserving the caller's
/// module number) to every node in a spliced expression.
fn freshen_positions(expr: &mut Expr, line: usize, counter: &mut usize) {
    match expr {
        Expr::Text { pos, .. }
        | Expr::Number { pos, .. }
        | Expr::Float { pos, .. }
        | Expr::Name { pos, .. }
        | Expr::Break { pos }
        | Expr::Hole { pos, .. }
        | Expr::Unbuilt { pos } => *pos = next_pos(line, counter),
        Expr::Interp { pos, parts } => {
            *pos = next_pos(line, counter);
            for p in parts {
                if let Part::Expr(e) = p {
                    freshen_positions(e, line, counter);
                }
            }
        }
        Expr::Call(c) => {
            c.pos = next_pos(line, counter);
            let name_line = if module_of(c.name_pos) > 0 {
                c.name_pos.line
            } else {
                line
            };
            c.name_pos = next_pos(name_line, counter);
            if let Some(q) = &mut c.qualifier {
                let qline = if module_of(q.1) > 0 { q.1.line } else { line };
                q.1 = next_pos(qline, counter);
            }
            if let Some(t) = &mut c.through {
                freshen_positions(t, line, counter);
            }
            for a in &mut c.args {
                if let Some(n) = &mut a.name {
                    n.1 = next_pos(line, counter);
                }
                freshen_positions(&mut a.value, line, counter);
            }
            c.end = next_pos(line, counter);
        }
        Expr::Arith {
            op,
            left,
            right,
            op_pos,
        } => {
            let unary = super::numbers_and_operators::is_negation(*op, left, *op_pos);
            freshen_positions(left, line, counter);
            *op_pos = if unary {
                if let Expr::Number { pos, .. } = left.as_ref() {
                    *pos
                } else {
                    next_pos(line, counter)
                }
            } else {
                next_pos(line, counter)
            };
            freshen_positions(right, line, counter);
        }
        Expr::Field { of, pos, .. } => {
            freshen_positions(of, line, counter);
            *pos = next_pos(line, counter);
        }
        Expr::Case { pos, payload, .. } => {
            *pos = next_pos(line, counter);
            if let Some(p) = payload {
                freshen_positions(p, line, counter);
            }
        }
        Expr::Tuple { pos, items } | Expr::List { pos, items } => {
            *pos = next_pos(line, counter);
            for it in items {
                freshen_positions(it, line, counter);
            }
        }
        Expr::Match(m) => {
            m.pos = next_pos(line, counter);
            freshen_positions(&mut m.of, line, counter);
            for arm in &mut m.arms {
                freshen_pattern(&mut arm.pattern, line, counter);
                for s in &mut arm.body {
                    freshen_stmt(s, line, counter);
                }
                arm.end = next_pos(line, counter);
            }
        }
        Expr::Lambda(l) => {
            l.pos = next_pos(line, counter);
            for (_, p) in &mut l.params {
                *p = next_pos(line, counter);
            }
            for ty in l.types.iter_mut().flatten() {
                freshen_type(ty, line, counter);
            }
            if let Some(res) = &mut l.result {
                freshen_type(res, line, counter);
            }
            for s in &mut l.body {
                freshen_stmt(s, line, counter);
            }
            l.end = next_pos(line, counter);
        }
        Expr::Index { of, index, pos } => {
            *pos = next_pos(line, counter);
            freshen_positions(of, line, counter);
            freshen_positions(index, line, counter);
        }
        Expr::Slice { of, from, to, pos } => {
            *pos = next_pos(line, counter);
            freshen_positions(of, line, counter);
            if let Some(f) = from {
                freshen_positions(f, line, counter);
            }
            if let Some(t) = to {
                freshen_positions(t, line, counter);
            }
        }
        Expr::Loop(l) => {
            l.pos = next_pos(line, counter);
            if let Some(r) = &mut l.range {
                freshen_positions(&mut r.from, line, counter);
                freshen_positions(&mut r.to, line, counter);
            }
            if let Some(o) = &mut l.over {
                freshen_positions(&mut o.value, line, counter);
            }
            for s in &mut l.body {
                freshen_stmt(s, line, counter);
            }
        }
        Expr::For(f) => {
            f.pos = next_pos(line, counter);
            f.round.pos = next_pos(line, counter);
            for s in &mut f.round.body {
                freshen_stmt(s, line, counter);
            }
        }
        Expr::Return { pos, value } => {
            *pos = next_pos(line, counter);
            if let Some(v) = value {
                freshen_positions(v, line, counter);
            }
        }
    }
}

fn freshen_stmt(stmt: &mut Stmt, line: usize, counter: &mut usize) {
    match stmt {
        Stmt::Define { pos, ty, value, .. } => {
            *pos = next_pos(line, counter);
            if let Some(t) = ty {
                freshen_type(t, line, counter);
            }
            freshen_positions(value, line, counter);
        }
        Stmt::Destructure { pattern, value, .. } => {
            freshen_pattern(pattern, line, counter);
            freshen_positions(value, line, counter);
        }
        Stmt::Assign { pos, at, value, .. } => {
            *pos = next_pos(line, counter);
            if let Some(at) = at {
                freshen_positions(&mut at.0, line, counter);
                freshen_positions(&mut at.1, line, counter);
            }
            freshen_positions(value, line, counter);
        }
        Stmt::Expr(e) => freshen_positions(e, line, counter),
    }
}

fn freshen_pattern(pattern: &mut Pattern, line: usize, counter: &mut usize) {
    match pattern {
        Pattern::Bind { pos, var, .. } => {
            *pos = next_pos(line, counter);
            if let Some(v) = var {
                *v = next_pos(line, counter);
            }
        }
        Pattern::Case {
            qualifier,
            pos,
            inner,
            ..
        } => {
            *pos = next_pos(line, counter);
            if let Some(q) = qualifier {
                q.1 = next_pos(line, counter);
            }
            if let Some(p) = inner {
                freshen_pattern(p, line, counter);
            }
        }
        Pattern::Tuple { pos, items } | Pattern::List { pos, items } => {
            *pos = next_pos(line, counter);
            for p in items {
                freshen_pattern(p, line, counter);
            }
        }
        Pattern::Number { pos, .. } | Pattern::Text { pos, .. } => *pos = next_pos(line, counter),
        Pattern::Code { pos, body } => {
            *pos = next_pos(line, counter);
            for s in body {
                freshen_stmt(s, line, counter);
            }
        }
    }
}

fn freshen_type(ty: &mut crate::parser::Type, line: usize, counter: &mut usize) {
    ty.pos = next_pos(line, counter);
    for a in &mut ty.args {
        freshen_type(a, line, counter);
    }
}

/// Collision-free key identifying an `Expr` node across cloned ASTs in
/// `CodeVal` without sharing keys between left-recursive expressions and
/// their left children (e.g. `2.0 * k * m`, `sin(k) * m`, `a.b.c`, `a[0][1]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ExprKey {
    Text(Pos),
    Number(Pos),
    Float(Pos),
    Interp(Pos),
    Name(Pos),
    Case(Pos),
    Tuple(Pos),
    List(Pos),
    Unbuilt(Pos),
    Hole(Pos),
    Break(Pos),
    Return(Pos),
    Loop(Pos),
    For(Pos),
    Lambda(Pos, Pos),
    Call(Pos, Pos),
    Field(Pos),
    Index(Pos),
    Slice(Pos),
    Arith(Pos),
    Match(Pos, Option<Pos>),
}

fn expr_key(expr: &Expr) -> ExprKey {
    match expr {
        Expr::Text { pos, .. } => ExprKey::Text(*pos),
        Expr::Number { pos, .. } => ExprKey::Number(*pos),
        Expr::Float { pos, .. } => ExprKey::Float(*pos),
        Expr::Interp { pos, .. } => ExprKey::Interp(*pos),
        Expr::Name { pos, .. } => ExprKey::Name(*pos),
        Expr::Case { pos, .. } => ExprKey::Case(*pos),
        Expr::Tuple { pos, .. } => ExprKey::Tuple(*pos),
        Expr::List { pos, .. } => ExprKey::List(*pos),
        Expr::Unbuilt { pos } => ExprKey::Unbuilt(*pos),
        Expr::Hole { pos, .. } => ExprKey::Hole(*pos),
        Expr::Break { pos } => ExprKey::Break(*pos),
        Expr::Return { pos, .. } => ExprKey::Return(*pos),
        Expr::Loop(l) => ExprKey::Loop(l.pos),
        Expr::For(f) => ExprKey::For(f.pos),
        Expr::Lambda(l) => ExprKey::Lambda(l.pos, l.end),
        Expr::Call(c) => ExprKey::Call(c.pos, c.end),
        Expr::Field { pos, .. } => ExprKey::Field(*pos),
        Expr::Index { pos, .. } => ExprKey::Index(*pos),
        Expr::Slice { pos, .. } => ExprKey::Slice(*pos),
        Expr::Arith { op_pos, .. } => ExprKey::Arith(*op_pos),
        Expr::Match(m) => ExprKey::Match(m.pos, m.arms.first().map(|a| a.end)),
    }
}

/// Walks all functions and impl methods in `file` and records the checked type
/// of every `Expr` keyed by its `ExprKey`, so cloned AST nodes in `CodeVal`
/// retain their checked types without position collisions.
fn collect_expr_types(file: &File, types: &HashMap<usize, Ty>) -> HashMap<ExprKey, Ty> {
    let mut out = HashMap::new();
    for f in &file.functions {
        collect_expr_types_stmts(&f.body, types, &mut out);
    }
    for imp in &file.impls {
        for f in &imp.functions {
            collect_expr_types_stmts(&f.body, types, &mut out);
        }
    }
    out
}

/// Walks all functions and impl methods in `file` and records the receiver and
/// argument types of every `Call` trait invocation keyed by its `Pos`.
fn collect_call_trait_pos(
    file: &File,
    call_trait_calls: &Map<usize, Ty>,
    types: &HashMap<usize, Ty>,
) -> HashMap<Pos, (Ty, Ty)> {
    let mut out = HashMap::new();
    for f in &file.functions {
        collect_call_trait_stmts(&f.body, call_trait_calls, types, &mut out);
    }
    for imp in &file.impls {
        for f in &imp.functions {
            collect_call_trait_stmts(&f.body, call_trait_calls, types, &mut out);
        }
    }
    out
}

fn collect_call_trait_stmts(
    stmts: &[Stmt],
    call_trait_calls: &Map<usize, Ty>,
    types: &HashMap<usize, Ty>,
    out: &mut HashMap<Pos, (Ty, Ty)>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => {
                collect_call_trait_expr(value, call_trait_calls, types, out);
            }
            Stmt::Assign { at, value, .. } => {
                if let Some(pair) = at {
                    collect_call_trait_expr(&pair.0, call_trait_calls, types, out);
                    collect_call_trait_expr(&pair.1, call_trait_calls, types, out);
                }
                collect_call_trait_expr(value, call_trait_calls, types, out);
            }
            Stmt::Expr(e) => collect_call_trait_expr(e, call_trait_calls, types, out),
        }
    }
}

fn collect_call_trait_expr(
    expr: &Expr,
    call_trait_calls: &Map<usize, Ty>,
    types: &HashMap<usize, Ty>,
    out: &mut HashMap<Pos, (Ty, Ty)>,
) {
    match expr {
        Expr::Call(c) => {
            if let Some(recv_ty) = call_trait_calls.get(&addr(c)) {
                let arg_ty = match c.args.as_slice() {
                    [] => Some(Ty::Nothing),
                    [one] => types.get(&addr(&one.value)).cloned(),
                    many => many
                        .iter()
                        .map(|a| types.get(&addr(&a.value)).cloned())
                        .collect::<Option<Vec<_>>>()
                        .map(Ty::Tuple),
                };
                if let Some(arg_ty) = arg_ty {
                    out.entry(c.pos)
                        .or_insert_with(|| (recv_ty.clone(), arg_ty));
                }
            }
            if let Some(t) = &c.through {
                collect_call_trait_expr(t, call_trait_calls, types, out);
            }
            for a in &c.args {
                collect_call_trait_expr(&a.value, call_trait_calls, types, out);
            }
        }
        Expr::Arith { left, right, .. } => {
            collect_call_trait_expr(left, call_trait_calls, types, out);
            collect_call_trait_expr(right, call_trait_calls, types, out);
        }
        Expr::Field { of, .. } => collect_call_trait_expr(of, call_trait_calls, types, out),
        Expr::Case {
            payload: Some(p), ..
        } => collect_call_trait_expr(p, call_trait_calls, types, out),
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for it in items {
                collect_call_trait_expr(it, call_trait_calls, types, out);
            }
        }
        Expr::Index { of, index, .. } => {
            collect_call_trait_expr(of, call_trait_calls, types, out);
            collect_call_trait_expr(index, call_trait_calls, types, out);
        }
        Expr::Slice { of, from, to, .. } => {
            collect_call_trait_expr(of, call_trait_calls, types, out);
            if let Some(f) = from {
                collect_call_trait_expr(f, call_trait_calls, types, out);
            }
            if let Some(t) = to {
                collect_call_trait_expr(t, call_trait_calls, types, out);
            }
        }
        Expr::Match(m) => {
            collect_call_trait_expr(&m.of, call_trait_calls, types, out);
            for arm in &m.arms {
                collect_call_trait_stmts(&arm.body, call_trait_calls, types, out);
            }
        }
        Expr::Lambda(l) => collect_call_trait_stmts(&l.body, call_trait_calls, types, out),
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                collect_call_trait_expr(&r.from, call_trait_calls, types, out);
                collect_call_trait_expr(&r.to, call_trait_calls, types, out);
            }
            if let Some(o) = &l.over {
                collect_call_trait_expr(&o.value, call_trait_calls, types, out);
            }
            collect_call_trait_stmts(&l.body, call_trait_calls, types, out);
        }
        Expr::For(f) => collect_call_trait_stmts(&f.round.body, call_trait_calls, types, out),
        Expr::Return { value: Some(v), .. } => {
            collect_call_trait_expr(v, call_trait_calls, types, out);
        }
        Expr::Interp { parts, .. } => {
            for p in parts {
                if let crate::parser::Part::Expr(e) = p {
                    collect_call_trait_expr(e, call_trait_calls, types, out);
                }
            }
        }
        _ => {}
    }
}

fn collect_expr_types_stmts(
    stmts: &[Stmt],
    types: &HashMap<usize, Ty>,
    out: &mut HashMap<ExprKey, Ty>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => {
                collect_expr_types_expr(value, types, out);
            }
            Stmt::Assign { at, value, .. } => {
                if let Some(pair) = at {
                    collect_expr_types_expr(&pair.0, types, out);
                    collect_expr_types_expr(&pair.1, types, out);
                }
                collect_expr_types_expr(value, types, out);
            }
            Stmt::Expr(e) => collect_expr_types_expr(e, types, out),
        }
    }
}

fn collect_expr_types_expr(
    expr: &Expr,
    types: &HashMap<usize, Ty>,
    out: &mut HashMap<ExprKey, Ty>,
) {
    if let Some(ty) = types.get(&addr(expr)) {
        out.entry(expr_key(expr)).or_insert_with(|| ty.clone());
    }
    match expr {
        Expr::Call(c) => {
            if let Some(t) = &c.through {
                collect_expr_types_expr(t, types, out);
            }
            for a in &c.args {
                collect_expr_types_expr(&a.value, types, out);
            }
        }
        Expr::Arith { left, right, .. } => {
            collect_expr_types_expr(left, types, out);
            collect_expr_types_expr(right, types, out);
        }
        Expr::Field { of, .. } => collect_expr_types_expr(of, types, out),
        Expr::Case { payload, .. } => {
            if let Some(p) = payload {
                collect_expr_types_expr(p, types, out);
            }
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for it in items {
                collect_expr_types_expr(it, types, out);
            }
        }
        Expr::Index { of, index, .. } => {
            collect_expr_types_expr(of, types, out);
            collect_expr_types_expr(index, types, out);
        }
        Expr::Slice { of, from, to, .. } => {
            collect_expr_types_expr(of, types, out);
            if let Some(f) = from {
                collect_expr_types_expr(f, types, out);
            }
            if let Some(t) = to {
                collect_expr_types_expr(t, types, out);
            }
        }
        Expr::Match(m) => {
            collect_expr_types_expr(&m.of, types, out);
            for arm in &m.arms {
                collect_expr_types_stmts(&arm.body, types, out);
            }
        }
        Expr::Lambda(l) => collect_expr_types_stmts(&l.body, types, out),
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                collect_expr_types_expr(&r.from, types, out);
                collect_expr_types_expr(&r.to, types, out);
            }
            if let Some(o) = &l.over {
                collect_expr_types_expr(&o.value, types, out);
            }
            collect_expr_types_stmts(&l.body, types, out);
        }
        Expr::For(f) => collect_expr_types_stmts(&f.round.body, types, out),
        Expr::Interp { parts, .. } => {
            for p in parts {
                if let Part::Expr(e) = p {
                    collect_expr_types_expr(e, types, out);
                }
            }
        }
        Expr::Return { value, .. } => {
            if let Some(v) = value {
                collect_expr_types_expr(v, types, out);
            }
        }
        Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Name { .. }
        | Expr::Break { .. } => {}
    }
}

fn assign_target(
    slot: &mut Val,
    fields: &[(String, Pos)],
    idx_val: Option<Val>,
    value: Val,
    pos: Pos,
) -> Result<(), Control> {
    let mut cur = slot;
    for (fname, fpos) in fields {
        match cur {
            Val::Struct { fields: sfields } => {
                let Some((_, next)) = sfields.iter_mut().find(|(n, _)| n == fname) else {
                    return Err(Control::Error(Error::new(
                        *fpos,
                        format!("no field named `{fname}`"),
                    )));
                };
                cur = next;
            }
            Val::Tuple(items) => {
                let idx: usize = fname.parse().map_err(|_| {
                    Control::Error(Error::new(*fpos, format!("no tuple field `{fname}`")))
                })?;
                let Some(next) = items.get_mut(idx) else {
                    return Err(Control::Error(Error::new(
                        *fpos,
                        format!("tuple field `{fname}` out of bounds"),
                    )));
                };
                cur = next;
            }
            _ => {
                return Err(Control::Error(Error::new(
                    *fpos,
                    format!("cannot assign field `{fname}` during compile-time evaluation"),
                )));
            }
        }
    }
    if let Some(idx_v) = idx_val {
        let Val::Int(i) = idx_v else {
            return Err(Control::Error(Error::new(
                pos,
                "list index must be an integer",
            )));
        };
        let Val::List(items) = cur else {
            return Err(Control::Error(Error::new(
                pos,
                "cannot index non-list during compile-time evaluation",
            )));
        };
        if i < 0 || (i as usize) >= items.len() {
            return Err(Control::Error(Error::new(
                pos,
                "list index out of bounds during compile-time evaluation",
            )));
        }
        items[i as usize] = value;
    } else {
        *cur = value;
    }
    Ok(())
}

type FnInfo = (Vec<(String, Ty)>, Ty, Vec<Stmt>);

impl<'a> Evaluator<'a> {
    fn register_type(&mut self, ty: &Ty) -> String {
        let key = match ty {
            Ty::Float(Float::F32) => "f32".to_string(),
            Ty::Float(Float::F64) => "f64".to_string(),
            Ty::Text => "str".to_string(),
            Ty::Nothing => "()".to_string(),
            Ty::Int(int) => format!("{int:?}"),
            Ty::Struct(s, args) => {
                let name = self.defs.file.structs[*s].name.clone();
                if args.is_empty() {
                    name
                } else {
                    let parts: Vec<String> = args.iter().map(|a| self.register_type(a)).collect();
                    format!("{name}[{}]", parts.join(", "))
                }
            }
            Ty::Enum(e, args) => {
                let name = self.defs.file.enums[*e].name.clone();
                if args.is_empty() {
                    name
                } else {
                    let parts: Vec<String> = args.iter().map(|a| self.register_type(a)).collect();
                    format!("{name}[{}]", parts.join(", "))
                }
            }
            Ty::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(|a| self.register_type(a)).collect();
                format!("({})", parts.join(", "))
            }
            Ty::Fn(items) => {
                let parts: Vec<String> = items.iter().map(|a| self.register_type(a)).collect();
                if let Some((ret, params)) = parts.split_last() {
                    format!("fn({}) -> {ret}", params.join(", "))
                } else {
                    "fn()".to_string()
                }
            }
            Ty::Named(f) => {
                let items = self.defs.function_items(*f);
                return self.register_type(&Ty::Fn(items));
            }
            other => format!("{other:?}"),
        };
        self.type_table
            .entry(key.clone())
            .or_insert_with(|| ty.clone());
        key
    }

    fn ty_to_parser_type(&self, ty: &Ty, pos: Pos) -> Option<crate::parser::Type> {
        let mk =
            |name: String, args: Vec<crate::parser::Type>, function: bool| crate::parser::Type {
                name,
                pos,
                args,
                function,
                range: None,
                statement: None,
                sizes: Vec::new(),
                param_names: Vec::new(),
                unit: None,
            };
        match ty {
            Ty::Float(Float::F32) => Some(mk("f32".to_string(), Vec::new(), false)),
            Ty::Float(Float::F64) => Some(mk("f64".to_string(), Vec::new(), false)),
            Ty::Text => Some(mk("str".to_string(), Vec::new(), false)),
            Ty::Nothing => Some(mk(String::new(), Vec::new(), false)),
            Ty::Int(int) => {
                let name = match *int {
                    Int::I8 => Some("i8"),
                    Int::I16 => Some("i16"),
                    Int::I32 => Some("i32"),
                    Int::I64 => Some("i64"),
                    Int::U8 => Some("u8"),
                    Int::U16 => Some("u16"),
                    Int::U32 => Some("u32"),
                    Int::U64 => Some("u64"),
                    _ => None,
                };
                if let Some(name) = name {
                    Some(mk(name.to_string(), Vec::new(), false))
                } else {
                    let min = int.min();
                    let end = int.max().checked_add(1)?;
                    Some(crate::parser::Type {
                        name: crate::parser::RANGE.to_string(),
                        pos,
                        args: Vec::new(),
                        function: false,
                        range: Some((
                            crate::parser::Bound::Number(min),
                            crate::parser::Bound::Number(end),
                        )),
                        statement: None,
                        sizes: Vec::new(),
                        param_names: Vec::new(),
                        unit: None,
                    })
                }
            }
            Ty::Struct(s, args) => {
                let name = self.defs.file.structs[*s].name.clone();
                let mut pargs = Vec::with_capacity(args.len());
                for a in args {
                    pargs.push(self.ty_to_parser_type(a, pos)?);
                }
                Some(mk(name, pargs, false))
            }
            Ty::Enum(e, args) => {
                let name = self.defs.file.enums[*e].name.clone();
                let mut pargs = Vec::with_capacity(args.len());
                for a in args {
                    pargs.push(self.ty_to_parser_type(a, pos)?);
                }
                Some(mk(name, pargs, false))
            }
            Ty::Tuple(items) => {
                let mut pargs = Vec::with_capacity(items.len());
                for it in items {
                    pargs.push(self.ty_to_parser_type(it, pos)?);
                }
                Some(mk(String::new(), pargs, false))
            }
            Ty::List(of) => {
                let inner = self.ty_to_parser_type(of.first()?, pos)?;
                Some(mk("List".to_string(), vec![inner], false))
            }
            Ty::Array(of, n) => {
                let inner = self.ty_to_parser_type(of.first()?, pos)?;
                let mut t = mk(String::new(), vec![inner], false);
                t.sizes.push(crate::parser::ArraySize::Const(*n));
                Some(t)
            }
            Ty::Matrix(of, dims) => {
                let inner = self.ty_to_parser_type(of.first()?, pos)?;
                let mut t = mk(String::new(), vec![inner], false);
                t.sizes
                    .extend(dims.iter().copied().map(crate::parser::ArraySize::Const));
                Some(t)
            }
            Ty::Fn(items) => {
                let mut pargs = Vec::with_capacity(items.len());
                for it in items {
                    pargs.push(self.ty_to_parser_type(it, pos)?);
                }
                Some(mk(String::new(), pargs, true))
            }
            _ => None,
        }
    }

    fn resolve_fn_index(&self, cv: &CodeVal) -> Option<usize> {
        let expr = cv.as_expr()?;
        match expr {
            Expr::Name { name, pos } => self.defs.function(*pos, name),
            Expr::Call(c) => {
                if self.call_trait_pos.contains_key(&c.pos)
                    || c.qualifier.is_some()
                    || c.through.is_some()
                    || self
                        .defs
                        .struct_with_args_at(c.name_pos, &c.callee)
                        .is_some()
                {
                    return None;
                }
                self.defs.function(c.name_pos, &c.callee)
            }
            _ => None,
        }
    }

    fn resolve_fn_info(&self, cv: &CodeVal) -> Option<FnInfo> {
        let expr = cv.as_expr()?;
        match expr {
            Expr::Lambda(l) => {
                let ty = self.expr_types.get(&ExprKey::Lambda(l.pos, l.end))?;
                let Ty::Fn(items) = ty else {
                    return None;
                };
                let (ret, param_tys) = items.split_last()?;
                let params: Vec<(String, Ty)> = l
                    .params
                    .iter()
                    .zip(param_tys.iter())
                    .map(|((n, _), t)| (n.clone(), t.clone()))
                    .collect();
                Some((params, ret.clone(), l.body.clone()))
            }
            Expr::Name { name, pos } => {
                let f = self.defs.function(*pos, name)?;
                let sig = &self.defs.signatures[f];
                let func = &self.defs.file.functions[f];
                let params: Vec<(String, Ty)> = sig.params.clone();
                Some((params, sig.gives.clone(), func.body.clone()))
            }
            Expr::Field { of, name, pos } => {
                let Expr::Name { name: qual, .. } = of.as_ref() else {
                    return None;
                };
                let qualified = format!("{qual}.{name}");
                let f = self.defs.function(*pos, &qualified)?;
                let sig = &self.defs.signatures[f];
                let func = &self.defs.file.functions[f];
                Some((sig.params.clone(), sig.gives.clone(), func.body.clone()))
            }
            Expr::Call(c) => {
                if let Some((recv_ty, arg_ty)) = self.call_trait_pos.get(&c.pos) {
                    return self.resolve_call_trait_impl(recv_ty, arg_ty);
                }
                if c.qualifier.as_ref().is_some_and(|(q, _)| q == "Call")
                    && c.callee == "call"
                    && c.args.len() == 2
                {
                    let recv_ty = self.expr_types.get(&expr_key(&c.args[0].value))?;
                    let arg_ty = self.expr_types.get(&expr_key(&c.args[1].value))?;
                    return self.resolve_call_trait_impl(recv_ty, arg_ty);
                }
                if c.qualifier.is_some()
                    || c.through.is_some()
                    || self
                        .defs
                        .struct_with_args_at(c.name_pos, &c.callee)
                        .is_some()
                {
                    return None;
                }
                let f = self.defs.function(c.name_pos, &c.callee)?;
                let sig = &self.defs.signatures[f];
                let func = &self.defs.file.functions[f];
                let params: Vec<(String, Ty)> = sig.params.clone();
                Some((params, sig.gives.clone(), func.body.clone()))
            }
            _ => None,
        }
    }

    #[allow(clippy::type_complexity)]
    fn resolve_call_trait_impl(
        &self,
        recv_ty: &Ty,
        arg_ty: &Ty,
    ) -> Option<(Vec<(String, Ty)>, Ty, Vec<Stmt>)> {
        let k = self.defs.call;
        let types = vec![recv_ty.clone(), arg_ty.clone(), Ty::Unknown];
        let Found::Yes(all, traits::By::Impl(im, _)) =
            self.defs
                .find(k, &types, &Scope::default(), &mut Vec::new())
        else {
            return None;
        };
        let info = self.defs.impls[im].as_ref()?;
        let fi = traits::trait_function(&self.defs.file.traits[k], "call")?;
        let m = info.fns[fi]?;
        let func = &self.defs.file.impls[im].functions[m];
        let sig = &self.defs.trait_sigs[k][fi];
        let params: Vec<(String, Ty)> = func
            .params
            .iter()
            .zip(sig.params.iter())
            .map(|(p, (_, t))| (p.name.clone(), t.subst(&all)))
            .collect();
        let ret = all[2].clone();
        Some((params, ret, func.body.clone()))
    }

    fn expect_code(
        &mut self,
        expr: &Expr,
        env: &mut Vec<(String, Val, bool)>,
    ) -> Result<CodeVal, Control> {
        match self.eval_expr(expr, env)? {
            Val::Code(cv) => Ok(cv),
            _ => Err(Control::Error(Error::new(
                expr.pos(),
                "expected a `Code[...]` value",
            ))),
        }
    }

    fn expect_str(
        &mut self,
        expr: &Expr,
        env: &mut Vec<(String, Val, bool)>,
    ) -> Result<String, Control> {
        match self.eval_expr(expr, env)? {
            Val::Str(s) => Ok(s),
            _ => Err(Control::Error(Error::new(
                expr.pos(),
                "expected a `str` value",
            ))),
        }
    }

    fn eval_code_intrinsic(
        &mut self,
        c: &Call,
        env: &mut Vec<(String, Val, bool)>,
    ) -> Option<Result<Val, Control>> {
        let name = c.callee.as_str();
        if !name.starts_with("__code_") {
            return None;
        }
        Some(self.eval_code_intrinsic_inner(c, env))
    }

    fn eval_code_intrinsic_inner(
        &mut self,
        c: &Call,
        env: &mut Vec<(String, Val, bool)>,
    ) -> Result<Val, Control> {
        let pos = self.call_pos;
        match c.callee.as_str() {
            "__code_call_path" => {
                let m = module_of(pos);
                let path = self
                    .defs
                    .resolution
                    .sources
                    .get(&m)
                    .map(|(p, _)| p.clone())
                    .unwrap_or_default();
                Ok(Val::Str(path))
            }
            "__code_call_line" => Ok(Val::Int((pos.line % super::STEP) as i128)),
            "__code_call_column" => Ok(Val::Int(pos.col as i128)),
            "__code_call_type" => match self
                .expr_types
                .get(&ExprKey::Call(self.call_pos, self.call_end))
                .cloned()
            {
                Some(t) if !t.unknown() => Ok(Val::Str(self.register_type(&t))),
                _ => Ok(Val::Str(String::new())),
            },
            "__code_source" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let text = match cv.as_expr() {
                    Some(Expr::Lambda(l)) => {
                        let m = module_of(l.pos);
                        let src = self
                            .defs
                            .resolution
                            .sources
                            .get(&m)
                            .and_then(|(_, s)| s.as_deref())
                            .or(self.defs.file.text.as_deref())
                            .unwrap_or("");
                        let first = l.pos.line % super::STEP;
                        let last = l.end.line % super::STEP;
                        let mut parts = Vec::new();
                        for (n, line_text) in src.split('\n').enumerate() {
                            let n = n + 1;
                            if n < first || n > last {
                                continue;
                            }
                            let chars: Vec<char> = line_text.chars().collect();
                            let start = if n == first { l.pos.col } else { 0 };
                            let end = if n == last {
                                l.end.col.saturating_sub(1).min(chars.len())
                            } else {
                                chars.len()
                            };
                            let part: String = chars[start.min(end)..end].iter().collect();
                            let part = part.trim();
                            if !part.is_empty() {
                                parts.push(part.to_string());
                            }
                        }
                        parts.join(" ")
                    }
                    _ => cv.kind.1.clone(),
                };
                Ok(Val::Str(text))
            }
            "__code_kind" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                Ok(Val::Str(self.code_kind(&cv).0.to_string()))
            }
            "__code_label" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                Ok(Val::Str(self.code_kind(&cv).1))
            }
            "__code_type" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let ty = match cv.last_stmt() {
                    Some(Stmt::Expr(e)) => self.expr_types.get(&expr_key(e)).cloned(),
                    _ => None,
                };
                match ty {
                    Some(t) => Ok(Val::Str(self.register_type(&t))),
                    None => Ok(Val::Str(String::new())),
                }
            }
            "__code_type_arg" => {
                let Val::Int(n) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_type_arg` requires an integer index",
                    )));
                };
                let idx = usize::try_from(n).ok();
                match idx.and_then(|i| self.call_type_args.get(i)).cloned() {
                    Some(t) if !t.unknown() => Ok(Val::Str(self.register_type(&t))),
                    _ => Ok(Val::Str(String::new())),
                }
            }
            "__code_type_kind" => {
                let key = self.expect_str(&c.args[0].value, env)?;
                let kind = match self.type_table.get(&key) {
                    Some(Ty::Float(Float::F32)) => "f32",
                    Some(Ty::Float(Float::F64)) => "f64",
                    Some(Ty::Text) => "str",
                    Some(Ty::Int(i)) => {
                        if i.min() < 0 || i.max() <= i64::MAX as i128 {
                            "int"
                        } else {
                            "uint"
                        }
                    }
                    Some(ty) if *ty == self.defs.bool_ty() => "bool",
                    Some(Ty::Struct(_, _)) => "struct",
                    Some(Ty::Tuple(_)) => "tuple",
                    Some(Ty::Array(_, _)) => "array",
                    Some(Ty::Matrix(_, _)) => "matrix",
                    Some(Ty::Fn(_)) | Some(Ty::Named(_)) => "fn",
                    _ if key == "f32" => "f32",
                    _ if key == "f64" => "f64",
                    _ if key == "str" => "str",
                    _ if key == "bool" => "bool",
                    _ => "other",
                };
                Ok(Val::Str(kind.to_string()))
            }
            "__code_type_dims" => {
                let key = self.expect_str(&c.args[0].value, env)?;
                let dims = match self.type_table.get(&key) {
                    Some(Ty::Array(_, n)) => vec![Val::Int(*n as i128)],
                    Some(Ty::Matrix(_, ds)) => ds.iter().map(|&d| Val::Int(d as i128)).collect(),
                    _ => Vec::new(),
                };
                Ok(Val::List(dims))
            }
            "__code_type_elem" => {
                let key = self.expect_str(&c.args[0].value, env)?;
                let elem = match self.type_table.get(&key).cloned() {
                    Some(Ty::Array(of, _)) | Some(Ty::Matrix(of, _)) => self.register_type(&of[0]),
                    _ => String::new(),
                };
                Ok(Val::Str(elem))
            }
            "__code_type_is_vector" => {
                let key = self.expect_str(&c.args[0].value, env)?;
                let is_vec = self
                    .type_table
                    .get(&key)
                    .is_some_and(|ty| self.defs.vector_float(ty).is_some());
                Ok(Val::Bool(is_vec))
            }
            "__code_array_type" => {
                let Val::List(dim_vals) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_array_type` requires a list of dimensions",
                    )));
                };
                if dim_vals.is_empty() {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_array_type` requires at least one dimension",
                    )));
                }
                let mut dims = Vec::with_capacity(dim_vals.len());
                for dv in dim_vals {
                    let Val::Int(n) = dv else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_array_type` dimensions must be non-negative integers",
                        )));
                    };
                    if n < 0 {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_array_type` dimensions must be non-negative",
                        )));
                    }
                    dims.push(n as u64);
                }
                let elem_key = self.expect_str(&c.args[1].value, env)?;
                let elem_ty = self
                    .type_table
                    .get(&elem_key)
                    .cloned()
                    .or(match elem_key.as_str() {
                        "f32" => Some(Ty::Float(Float::F32)),
                        "f64" => Some(Ty::Float(Float::F64)),
                        "str" => Some(Ty::Text),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        Control::Error(Error::new(
                            c.pos,
                            format!("`__code_array_type`: unknown element type `{elem_key}`"),
                        ))
                    })?;
                let arr_ty = if dims.len() == 1 {
                    Ty::Array(vec![elem_ty], dims[0])
                } else {
                    Ty::Matrix(vec![elem_ty], dims)
                };
                Ok(Val::Str(self.register_type(&arr_ty)))
            }
            "__code_type_name" => {
                let key = self.expect_str(&c.args[0].value, env)?;
                let name = match self.type_table.get(&key) {
                    Some(Ty::Struct(s, _)) => self.defs.file.structs[*s].name.clone(),
                    _ => key,
                };
                Ok(Val::Str(name))
            }
            "__code_type_fields" => {
                let key = self.expect_str(&c.args[0].value, env)?;
                let ty = self.type_table.get(&key).cloned();
                let mut out = Vec::new();
                match ty {
                    Some(Ty::Struct(s, args)) => {
                        let def = &self.defs.file.structs[s];
                        let field_tys: Vec<(String, Ty)> = def
                            .fields
                            .iter()
                            .enumerate()
                            .map(|(i, f)| (f.name.clone(), self.defs.fields[s][i].subst(&args)))
                            .collect();
                        for (fname, fty) in field_tys {
                            let fkey = self.register_type(&fty);
                            out.push(Val::Tuple(vec![Val::Str(fname), Val::Str(fkey)]));
                        }
                    }
                    Some(Ty::Tuple(items)) => {
                        for (i, it) in items.iter().enumerate() {
                            let fkey = self.register_type(it);
                            out.push(Val::Tuple(vec![Val::Str(i.to_string()), Val::Str(fkey)]));
                        }
                    }
                    _ => {}
                }
                Ok(Val::List(out))
            }
            "__code_args" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some((first, rest)) = cv.stmts.split_first() {
                    match (&**first, rest.is_empty()) {
                        (Stmt::Define { value, .. }, _) => {
                            out.push(Val::Code(CodeVal::from_expr(
                                value.clone(),
                                self.defs,
                                self.value_calls,
                            )));
                            out.push(Val::Code(CodeVal::from_rc_stmts(
                                rest.to_vec(),
                                self.defs,
                                self.value_calls,
                            )));
                        }
                        (Stmt::Destructure { value, .. }, _) => {
                            out.push(Val::Code(CodeVal::from_expr(
                                value.clone(),
                                self.defs,
                                self.value_calls,
                            )));
                            out.push(Val::Code(CodeVal::from_rc_stmts(
                                rest.to_vec(),
                                self.defs,
                                self.value_calls,
                            )));
                        }
                        (Stmt::Expr(e), false) => {
                            out.push(Val::Code(CodeVal::from_expr(
                                e.clone(),
                                self.defs,
                                self.value_calls,
                            )));
                            out.push(Val::Code(CodeVal::from_rc_stmts(
                                rest.to_vec(),
                                self.defs,
                                self.value_calls,
                            )));
                        }
                        (Stmt::Expr(expr), true) => match expr {
                            Expr::Arith { left, right, .. } => {
                                out.push(Val::Code(CodeVal::from_expr(
                                    (**left).clone(),
                                    self.defs,
                                    self.value_calls,
                                )));
                                out.push(Val::Code(CodeVal::from_expr(
                                    (**right).clone(),
                                    self.defs,
                                    self.value_calls,
                                )));
                            }
                            Expr::Call(call) => {
                                if self.call_trait_pos.contains_key(&call.pos) {
                                    let recv = if let Some(through) = &call.through {
                                        (**through).clone()
                                    } else if let Some((q, qpos)) = &call.qualifier {
                                        Expr::Field {
                                            of: Box::new(Expr::Name {
                                                name: q.clone(),
                                                pos: *qpos,
                                            }),
                                            name: call.callee.clone(),
                                            pos: call.name_pos,
                                        }
                                    } else {
                                        Expr::Name {
                                            name: call.callee.clone(),
                                            pos: call.name_pos,
                                        }
                                    };
                                    let arg = match call.args.as_slice() {
                                        [] => Expr::Tuple {
                                            pos: call.pos,
                                            items: Vec::new(),
                                        },
                                        [one] => one.value.clone(),
                                        many => Expr::Tuple {
                                            pos: call.pos,
                                            items: many.iter().map(|a| a.value.clone()).collect(),
                                        },
                                    };
                                    out.push(Val::Code(CodeVal::from_expr(
                                        recv,
                                        self.defs,
                                        self.value_calls,
                                    )));
                                    out.push(Val::Code(CodeVal::from_expr(
                                        arg,
                                        self.defs,
                                        self.value_calls,
                                    )));
                                } else if call.qualifier.is_none()
                                    && call.through.is_none()
                                    && let Some(f) = self.defs.function(call.name_pos, &call.callee)
                                {
                                    let sig = &self.defs.signatures[f];
                                    let func = &self.defs.file.functions[f];
                                    if let Some(places) =
                                        params_of(&sig.params, sig.by_position(), &call.args)
                                    {
                                        let mut ordered: Vec<Option<Expr>> =
                                            vec![None; sig.params.len()];
                                        for (arg, at) in call.args.iter().zip(places) {
                                            ordered[at] = Some(arg.value.clone());
                                        }
                                        for (i, slot) in ordered.iter_mut().enumerate() {
                                            if slot.is_none()
                                                && let Some(def) = &func.params[i].default
                                            {
                                                *slot = Some(def.clone());
                                            }
                                        }
                                        for e in ordered.into_iter().flatten() {
                                            out.push(Val::Code(CodeVal::from_expr(
                                                e,
                                                self.defs,
                                                self.value_calls,
                                            )));
                                        }
                                    } else {
                                        for a in &call.args {
                                            out.push(Val::Code(CodeVal::from_expr(
                                                a.value.clone(),
                                                self.defs,
                                                self.value_calls,
                                            )));
                                        }
                                    }
                                } else {
                                    if let Some(through) = &call.through {
                                        out.push(Val::Code(CodeVal::from_expr(
                                            (**through).clone(),
                                            self.defs,
                                            self.value_calls,
                                        )));
                                    }
                                    for a in &call.args {
                                        out.push(Val::Code(CodeVal::from_expr(
                                            a.value.clone(),
                                            self.defs,
                                            self.value_calls,
                                        )));
                                    }
                                }
                            }
                            Expr::Interp { parts, .. } => {
                                for part in parts {
                                    if let Part::Expr(e) = part {
                                        out.push(Val::Code(CodeVal::from_expr(
                                            e.clone(),
                                            self.defs,
                                            self.value_calls,
                                        )));
                                    }
                                }
                            }
                            Expr::Field { of, .. } => {
                                out.push(Val::Code(CodeVal::from_expr(
                                    (**of).clone(),
                                    self.defs,
                                    self.value_calls,
                                )));
                            }
                            Expr::Index { of, index, .. } => {
                                out.push(Val::Code(CodeVal::from_expr(
                                    (**of).clone(),
                                    self.defs,
                                    self.value_calls,
                                )));
                                match &**index {
                                    Expr::Tuple { items, .. } => {
                                        for it in items {
                                            out.push(Val::Code(CodeVal::from_expr(
                                                it.clone(),
                                                self.defs,
                                                self.value_calls,
                                            )));
                                        }
                                    }
                                    other => {
                                        out.push(Val::Code(CodeVal::from_expr(
                                            other.clone(),
                                            self.defs,
                                            self.value_calls,
                                        )));
                                    }
                                }
                            }
                            Expr::Tuple { items, .. } | Expr::List { items, .. } => {
                                for it in items {
                                    out.push(Val::Code(CodeVal::from_expr(
                                        it.clone(),
                                        self.defs,
                                        self.value_calls,
                                    )));
                                }
                            }
                            Expr::Match(m) => {
                                if comparison_op(m).is_some()
                                    && let Expr::Call(c) = &m.of
                                {
                                    for a in &c.args {
                                        out.push(Val::Code(CodeVal::from_expr(
                                            a.value.clone(),
                                            self.defs,
                                            self.value_calls,
                                        )));
                                    }
                                } else {
                                    out.push(Val::Code(CodeVal::from_expr(
                                        m.of.clone(),
                                        self.defs,
                                        self.value_calls,
                                    )));
                                }
                            }
                            Expr::Case {
                                payload: Some(p), ..
                            } => {
                                out.push(Val::Code(CodeVal::from_expr(
                                    (**p).clone(),
                                    self.defs,
                                    self.value_calls,
                                )));
                            }
                            Expr::Slice { of, from, to, pos } => {
                                out.push(Val::Code(CodeVal::from_expr(
                                    (**of).clone(),
                                    self.defs,
                                    self.value_calls,
                                )));
                                let array_axis0 = match self.expr_types.get(&expr_key(of)) {
                                    Some(Ty::Array(_, n)) => Some(*n),
                                    Some(Ty::Matrix(_, sizes)) => sizes.first().copied(),
                                    _ => None,
                                };
                                match from {
                                    Some(f) => out.push(Val::Code(CodeVal::from_expr(
                                        (**f).clone(),
                                        self.defs,
                                        self.value_calls,
                                    ))),
                                    None if array_axis0.is_some() => {
                                        out.push(Val::Code(CodeVal::from_expr(
                                            Expr::Number {
                                                magnitude: 0,
                                                negative: false,
                                                text: "0".to_string(),
                                                pos: *pos,
                                            },
                                            self.defs,
                                            self.value_calls,
                                        )));
                                    }
                                    None => {}
                                }
                                match to {
                                    Some(t) => out.push(Val::Code(CodeVal::from_expr(
                                        (**t).clone(),
                                        self.defs,
                                        self.value_calls,
                                    ))),
                                    None if let Some(n) = array_axis0 => {
                                        out.push(Val::Code(CodeVal::from_expr(
                                            Expr::Number {
                                                magnitude: u128::from(n),
                                                negative: false,
                                                text: n.to_string(),
                                                pos: *pos,
                                            },
                                            self.defs,
                                            self.value_calls,
                                        )));
                                    }
                                    None => {}
                                }
                            }
                            Expr::Lambda(l) => {
                                out.push(Val::Code(CodeVal::from_stmts(
                                    l.body.clone(),
                                    self.defs,
                                    self.value_calls,
                                )));
                            }
                            _ => {}
                        },
                        _ => {}
                    }
                }
                Ok(Val::List(out))
            }
            "__code_make_fields" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some(expr) = cv.as_expr() {
                    match expr {
                        Expr::Call(call) if call.qualifier.is_none() && call.through.is_none() => {
                            if let Some((s, _)) =
                                self.defs.struct_with_args_at(call.name_pos, &call.callee)
                            {
                                let def = &self.defs.file.structs[s];
                                let base_expr = call.base().map(|b| &b.value);
                                for (idx, field) in def.fields.iter().enumerate() {
                                    let val_expr = if let Some(base) = base_expr {
                                        call.field_args()
                                            .iter()
                                            .find(|a| {
                                                a.name
                                                    .as_ref()
                                                    .is_some_and(|(n, _)| n == &field.name)
                                            })
                                            .map(|a| a.value.clone())
                                            .or_else(|| {
                                                Some(Expr::Field {
                                                    of: Box::new(base.clone()),
                                                    name: field.name.clone(),
                                                    pos: call.pos,
                                                })
                                            })
                                    } else {
                                        call.args
                                            .iter()
                                            .find(|a| {
                                                a.name
                                                    .as_ref()
                                                    .is_some_and(|(n, _)| n == &field.name)
                                            })
                                            .or_else(|| {
                                                call.args.get(idx).filter(|a| a.name.is_none())
                                            })
                                            .map(|a| a.value.clone())
                                            .or_else(|| field.default.clone())
                                    };
                                    if let Some(ve) = val_expr {
                                        out.push(Val::Tuple(vec![
                                            Val::Str(field.name.clone()),
                                            Val::Code(CodeVal::from_expr(
                                                ve,
                                                self.defs,
                                                self.value_calls,
                                            )),
                                        ]));
                                    }
                                }
                            }
                        }
                        Expr::Tuple { items, .. } => {
                            for (i, it) in items.iter().enumerate() {
                                out.push(Val::Tuple(vec![
                                    Val::Str(i.to_string()),
                                    Val::Code(CodeVal::from_expr(
                                        it.clone(),
                                        self.defs,
                                        self.value_calls,
                                    )),
                                ]));
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Val::List(out))
            }
            "__code_has_fn_body" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                Ok(Val::Bool(self.resolve_fn_info(&cv).is_some()))
            }
            "__code_fn_params" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some((params, _, _)) = self.resolve_fn_info(&cv) {
                    for (pname, pty) in params {
                        let key = self.register_type(&pty);
                        out.push(Val::Tuple(vec![Val::Str(pname), Val::Str(key)]));
                    }
                }
                Ok(Val::List(out))
            }
            "__code_fn_return" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                if let Some((_, ret, _)) = self.resolve_fn_info(&cv) {
                    Ok(Val::Str(self.register_type(&ret)))
                } else {
                    Ok(Val::Str(String::new()))
                }
            }
            "__code_fn_body" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                if let Some((_, _, body)) = self.resolve_fn_info(&cv) {
                    Ok(Val::Code(CodeVal::from_stmts(
                        body,
                        self.defs,
                        self.value_calls,
                    )))
                } else {
                    Err(Control::Error(Error::new(
                        c.pos,
                        "code value has no function body",
                    )))
                }
            }
            "__code_match_bodies" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some(Expr::Match(m)) = cv.as_expr() {
                    for arm in &m.arms {
                        out.push(Val::Code(CodeVal::from_stmts(
                            arm.body.clone(),
                            self.defs,
                            self.value_calls,
                        )));
                    }
                }
                Ok(Val::List(out))
            }
            "__code_match_patterns" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some(Expr::Match(m)) = cv.as_expr() {
                    for arm in &m.arms {
                        let (kind, val) = match &arm.pattern {
                            Pattern::Bind { name, .. } if name == "_" => {
                                ("wildcard", String::from("_"))
                            }
                            Pattern::Bind { name, .. } if name == "true" || name == "false" => {
                                ("bool", name.clone())
                            }
                            Pattern::Bind { name, .. } => ("bind", name.clone()),
                            Pattern::Case {
                                name, inner: None, ..
                            } if name == "true" || name == "false" => ("bool", name.clone()),
                            Pattern::Case {
                                name, inner: None, ..
                            } => ("case", format!(".{name}")),
                            Pattern::Case {
                                name,
                                inner: Some(inner),
                                ..
                            } => match inner.as_ref() {
                                Pattern::Bind { name: b, .. } if name == "some" => {
                                    ("case_some", b.clone())
                                }
                                Pattern::Bind { name: b, .. } => {
                                    ("case_bind", format!(".{name}:{b}"))
                                }
                                _ => ("other", String::new()),
                            },
                            Pattern::Number {
                                magnitude,
                                negative,
                                ..
                            } => (
                                "int",
                                if *negative {
                                    format!("-{magnitude}")
                                } else {
                                    magnitude.to_string()
                                },
                            ),
                            Pattern::Text { text, .. } => {
                                ("str", String::from_utf8_lossy(text).into_owned())
                            }
                            _ => ("other", String::new()),
                        };
                        out.push(Val::Tuple(vec![Val::Str(kind.to_string()), Val::Str(val)]));
                    }
                }
                Ok(Val::List(out))
            }
            "__code_lit_float" => {
                let text = self.expect_str(&c.args[0].value, env)?;
                let (negative, unsigned) = if let Some(rest) = text.strip_prefix('-') {
                    (true, rest.to_string())
                } else {
                    (false, text)
                };
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Float {
                        text: unsigned,
                        negative,
                        pos,
                    },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_lit_str" => {
                let text = self.expect_str(&c.args[0].value, env)?;
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Text {
                        text: text.into_bytes(),
                        pos,
                    },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_var" => {
                let vname = self.expect_str(&c.args[0].value, env)?;
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Name { name: vname, pos },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_binop" => {
                let op_str = self.expect_str(&c.args[0].value, env)?;
                let left = self.expect_code(&c.args[1].value, env)?.into_expr(pos);
                let right = self.expect_code(&c.args[2].value, env)?.into_expr(pos);
                let op = match op_str.as_str() {
                    "+" => ArithOp::Add,
                    "-" => ArithOp::Sub,
                    "*" => ArithOp::Mul,
                    "/" => ArithOp::Div,
                    "%" => ArithOp::Rem,
                    "^" => ArithOp::Pow,
                    _ => {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            format!("unsupported binary operator `{op_str}`"),
                        )));
                    }
                };
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Arith {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                        op_pos: pos,
                    },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_field" => {
                let target = self.expect_code(&c.args[0].value, env)?.into_expr(pos);
                let fname = self.expect_str(&c.args[1].value, env)?;
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Field {
                        of: Box::new(target),
                        name: fname,
                        pos,
                    },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_tuple" => {
                let Val::List(items) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_tuple` requires a list of `Code[...]`",
                    )));
                };
                let mut exprs = Vec::with_capacity(items.len());
                for it in items {
                    let Val::Code(cv) = it else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_tuple` elements must be `Code[...]`",
                        )));
                    };
                    exprs.push(cv.into_expr(pos));
                }
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Tuple { pos, items: exprs },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_struct" => {
                let sname = self.expect_str(&c.args[0].value, env)?;
                let Val::List(fields) = self.eval_expr(&c.args[1].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_struct` requires a list of `(str, Code[...])`",
                    )));
                };
                let mut args = Vec::with_capacity(fields.len());
                for item in fields {
                    let Val::Tuple(mut pair) = item else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_struct` field must be `(str, Code[...])`",
                        )));
                    };
                    if pair.len() != 2 {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_struct` field must be `(str, Code[...])`",
                        )));
                    }
                    let Val::Code(fval) = pair.pop().expect("2") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_struct` field value must be `Code[...]`",
                        )));
                    };
                    let Val::Str(fname) = pair.pop().expect("1") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_struct` field name must be `str`",
                        )));
                    };
                    args.push(Arg {
                        name: Some((fname, pos)),
                        value: fval.into_expr(pos),
                        after: false,
                        mutable: None,
                        given_back: false,
                        keeps: false,
                        take: None,
                        written: false,
                        piped: None,
                        spread: None,
                    });
                }
                let callee = if !sname.contains('@')
                    && self.defs.types.get_in(module_of(pos), &sname).is_none()
                    && let Some(s) = self.defs.file.structs.iter().find(|s| s.name == sname)
                    && let Some(home_mod) = self.defs.resolution.modules.get(&module_of(s.pos))
                {
                    format!("{sname}@{}", home_mod.name)
                } else {
                    sname
                };
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Call(Call {
                        through: None,
                        type_args: Vec::new(),
                        qualifier: None,
                        callee,
                        name_pos: pos,
                        args,
                        pos,
                        end: pos,
                    }),
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_bind" => {
                let bname = self.expect_str(&c.args[0].value, env)?;
                let val = self.expect_code(&c.args[1].value, env)?.into_expr(pos);
                let rest = self.expect_code(&c.args[2].value, env)?;
                Ok(Val::Code(CodeVal::prepend_stmt(
                    Stmt::Define {
                        name: bname,
                        pos,
                        var: false,
                        ty: None,
                        value: val,
                    },
                    rest,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_destructure_names" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some(Stmt::Destructure {
                    pattern: Pattern::Tuple { items, .. },
                    ..
                }) = cv.first_stmt()
                {
                    for pat in items {
                        if let Pattern::Bind { name, .. } = pat {
                            out.push(Val::Str(name.clone()));
                        } else {
                            out.push(Val::Str("_".to_string()));
                        }
                    }
                }
                Ok(Val::List(out))
            }
            "__code_destructure_leaves" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some(Stmt::Destructure {
                    pattern: pat @ Pattern::Tuple { .. },
                    ..
                }) = cv.first_stmt()
                {
                    fn collect_leaves(pat: &Pattern, prefix: &str, out: &mut Vec<Val>) {
                        match pat {
                            Pattern::Bind { name, .. } => {
                                out.push(Val::Tuple(vec![
                                    Val::Str(name.clone()),
                                    Val::Str(prefix.to_string()),
                                ]));
                            }
                            Pattern::Tuple { items, .. } => {
                                for (i, item) in items.iter().enumerate() {
                                    let next = if prefix.is_empty() {
                                        i.to_string()
                                    } else {
                                        format!("{prefix}.{i}")
                                    };
                                    collect_leaves(item, &next, out);
                                }
                            }
                            _ => {
                                out.push(Val::Tuple(vec![
                                    Val::Str("_".to_string()),
                                    Val::Str(prefix.to_string()),
                                ]));
                            }
                        }
                    }
                    collect_leaves(pat, "", &mut out);
                }
                Ok(Val::List(out))
            }
            "__code_bind_tuple" => {
                let Val::List(name_vals) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_bind_tuple` requires a list of names",
                    )));
                };
                let val = self.expect_code(&c.args[1].value, env)?.into_expr(pos);
                let rest = self.expect_code(&c.args[2].value, env)?;
                let mut pat_items = Vec::with_capacity(name_vals.len());
                for nv in name_vals {
                    let Val::Str(bname) = nv else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_bind_tuple` names must be `str`",
                        )));
                    };
                    pat_items.push(Pattern::Bind {
                        name: bname,
                        pos,
                        var: None,
                    });
                }
                Ok(Val::Code(CodeVal::prepend_stmt(
                    Stmt::Destructure {
                        pattern: Pattern::Tuple {
                            pos,
                            items: pat_items,
                        },
                        ty: None,
                        value: val,
                    },
                    rest,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_bind_typed" | "__code_bind_mut" => {
                let is_mut = c.callee == "__code_bind_mut";
                let bname = self.expect_str(&c.args[0].value, env)?;
                let tkey = self.expect_str(&c.args[1].value, env)?;
                let val = self.expect_code(&c.args[2].value, env)?.into_expr(pos);
                let rest = self.expect_code(&c.args[3].value, env)?;
                let bty = self
                    .type_table
                    .get(&tkey)
                    .and_then(|t| self.ty_to_parser_type(t, pos))
                    .or_else(|| match tkey.as_str() {
                        "f32" => self.ty_to_parser_type(&Ty::Float(Float::F32), pos),
                        "f64" => self.ty_to_parser_type(&Ty::Float(Float::F64), pos),
                        "Nat" => self.ty_to_parser_type(&Ty::Int(Int::U64), pos),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        Control::Error(Error::new(
                            c.pos,
                            format!("cannot construct binding type `{tkey}`"),
                        ))
                    })?;
                Ok(Val::Code(CodeVal::prepend_stmt(
                    Stmt::Define {
                        name: bname,
                        pos,
                        var: is_mut,
                        ty: Some(bty),
                        value: val,
                    },
                    rest,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_bind_like" => {
                let orig = self.expect_code(&c.args[0].value, env)?;
                let bname = self.expect_str(&c.args[1].value, env)?;
                let tkey = self.expect_str(&c.args[2].value, env)?;
                let val = self.expect_code(&c.args[3].value, env)?.into_expr(pos);
                let rest = self.expect_code(&c.args[4].value, env)?;
                let orig_ty = match orig.first_stmt() {
                    Some(Stmt::Define { ty: Some(t), .. }) => Some(t.clone()),
                    _ => None,
                };
                let bty = orig_ty.or_else(|| {
                    if tkey.is_empty() {
                        None
                    } else {
                        self.type_table
                            .get(&tkey)
                            .and_then(|t| self.ty_to_parser_type(t, pos))
                            .or_else(|| match tkey.as_str() {
                                "f32" => self.ty_to_parser_type(&Ty::Float(Float::F32), pos),
                                "f64" => self.ty_to_parser_type(&Ty::Float(Float::F64), pos),
                                "Nat" => self.ty_to_parser_type(&Ty::Int(Int::U64), pos),
                                _ => None,
                            })
                    }
                });
                Ok(Val::Code(CodeVal::prepend_stmt(
                    Stmt::Define {
                        name: bname,
                        pos,
                        var: false,
                        ty: bty,
                        value: val,
                    },
                    rest,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_assign" => {
                let target_name = self.expect_str(&c.args[0].value, env)?;
                let val = self.expect_code(&c.args[1].value, env)?.into_expr(pos);
                let rest = self.expect_code(&c.args[2].value, env)?;
                Ok(Val::Code(CodeVal::prepend_stmt(
                    Stmt::Assign {
                        name: target_name,
                        pos,
                        fields: Vec::new(),
                        at: None,
                        value: val,
                    },
                    rest,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_assign_index" => {
                let target_name = self.expect_str(&c.args[0].value, env)?;
                let Val::List(items) = self.eval_expr(&c.args[1].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_assign_index` requires a list of index `Code[...]`",
                    )));
                };
                if items.is_empty() {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_assign_index` requires at least one index",
                    )));
                }
                let mut idxs = Vec::with_capacity(items.len());
                for it in items {
                    let Val::Code(cv) = it else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_assign_index` indices must be `Code[...]`",
                        )));
                    };
                    idxs.push(cv.into_expr(pos));
                }
                let index_expr = if idxs.len() == 1 {
                    idxs.pop().expect("len 1")
                } else {
                    Expr::Tuple { pos, items: idxs }
                };
                let val = self.expect_code(&c.args[2].value, env)?.into_expr(pos);
                let rest = self.expect_code(&c.args[3].value, env)?;
                let target = Expr::Name {
                    name: target_name.clone(),
                    pos,
                };
                Ok(Val::Code(CodeVal::prepend_stmt(
                    Stmt::Assign {
                        name: target_name,
                        pos,
                        fields: Vec::new(),
                        at: Some(Box::new((target, index_expr))),
                        value: val,
                    },
                    rest,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_loop" => {
                let var_name = self.expect_str(&c.args[0].value, env)?;
                let Val::Int(bound) = self.eval_expr(&c.args[1].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_loop` requires an integer bound",
                    )));
                };
                if bound < 0 {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_loop` bound must be non-negative",
                    )));
                }
                let body = self.expect_code(&c.args[2].value, env)?;
                let rest = self.expect_code(&c.args[3].value, env)?;
                let body_stmts = if matches!(
                    body.as_expr(),
                    Some(Expr::Tuple { items, .. }) if items.is_empty()
                ) {
                    Vec::new()
                } else {
                    body.into_stmts()
                };
                let round = Loop {
                    pos,
                    range: Some(crate::parser::Range {
                        name: var_name,
                        pos,
                        from: Expr::Number {
                            text: "0".to_string(),
                            magnitude: 0,
                            negative: false,
                            pos,
                        },
                        to: Expr::Number {
                            text: bound.to_string(),
                            magnitude: bound as u128,
                            negative: false,
                            pos,
                        },
                    }),
                    over: None,
                    decreases: None,
                    invariants: Vec::new(),
                    body: body_stmts,
                    end: pos,
                };
                Ok(Val::Code(CodeVal::prepend_stmt(
                    Stmt::Expr(Expr::Loop(Box::new(round))),
                    rest,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_fn" => {
                let Val::List(param_list) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_fn` requires a list of `(str, str)` parameters",
                    )));
                };
                let ret_key = self.expect_str(&c.args[1].value, env)?;
                let body = self.expect_code(&c.args[2].value, env)?;
                let mut params = Vec::with_capacity(param_list.len());
                let mut types = Vec::with_capacity(param_list.len());
                let mut mutable = Vec::with_capacity(param_list.len());
                let mut takes = Vec::with_capacity(param_list.len());
                for item in param_list {
                    let Val::Tuple(mut pair) = item else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn` parameter must be `(str, str)`",
                        )));
                    };
                    if pair.len() != 2 {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn` parameter must be `(str, str)`",
                        )));
                    }
                    let Val::Str(tkey) = pair.pop().expect("2") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn` parameter type must be `str`",
                        )));
                    };
                    let Val::Str(pname) = pair.pop().expect("1") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn` parameter name must be `str`",
                        )));
                    };
                    let pty = if tkey.is_empty() {
                        None
                    } else {
                        Some(
                            self.type_table
                                .get(&tkey)
                                .and_then(|t| self.ty_to_parser_type(t, pos))
                                .ok_or_else(|| {
                                    Control::Error(Error::new(
                                        c.pos,
                                        format!("cannot construct parameter type `{tkey}`"),
                                    ))
                                })?,
                        )
                    };
                    params.push((pname, pos));
                    types.push(pty);
                    mutable.push(false);
                    takes.push(false);
                }
                let result = if ret_key.is_empty() {
                    None
                } else {
                    Some(
                        self.type_table
                            .get(&ret_key)
                            .and_then(|t| self.ty_to_parser_type(t, pos))
                            .ok_or_else(|| {
                                Control::Error(Error::new(
                                    c.pos,
                                    format!("cannot construct return type `{ret_key}`"),
                                ))
                            })?,
                    )
                };
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Lambda(Box::new(crate::parser::Lambda {
                        pos,
                        generics: Vec::new(),
                        params,
                        types,
                        mutable,
                        takes,
                        result,
                        body: body.into_stmts(),
                        end: pos,
                    })),
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_with_match_bodies" => {
                let orig = self.expect_code(&c.args[0].value, env)?;
                let scrutinee = self.expect_code(&c.args[1].value, env)?.into_expr(pos);
                let Val::List(new_bodies) = self.eval_expr(&c.args[2].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_with_match_bodies` requires a list of arm bodies",
                    )));
                };
                let Some(Expr::Match(m)) = orig.as_expr() else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_with_match_bodies` requires a `match` or `if` code node",
                    )));
                };
                if m.arms.len() != new_bodies.len() {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "arm count mismatch in `__code_with_match_bodies`",
                    )));
                }
                let mut arms = Vec::with_capacity(m.arms.len());
                for (arm, body_val) in m.arms.iter().zip(new_bodies) {
                    let Val::Code(bcv) = body_val else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "arm body must be `Code[...]`",
                        )));
                    };
                    arms.push(Arm {
                        pattern: arm.pattern.clone(),
                        body: bcv.into_stmts(),
                        end: pos,
                    });
                }
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Match(Box::new(Match {
                        pos,
                        of: scrutinee,
                        arms,
                        form: m.form,
                        checked: None,
                    })),
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_subst" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let Val::List(pairs) = self.eval_expr(&c.args[1].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_subst` requires a list of `(str, Code[...])`",
                    )));
                };
                let mut map = HashMap::new();
                for item in pairs {
                    let Val::Tuple(mut pair) = item else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_subst` entry must be `(str, Code[...])`",
                        )));
                    };
                    if pair.len() != 2 {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_subst` entry must be `(str, Code[...])`",
                        )));
                    }
                    let Val::Code(repl) = pair.pop().expect("2") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_subst` replacement must be `Code[...]`",
                        )));
                    };
                    let Val::Str(var) = pair.pop().expect("1") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_subst` variable name must be `str`",
                        )));
                    };
                    map.insert(var, repl.into_expr(pos));
                }
                let stmts = subst_stmts(&cv.to_stmts(), &map);
                Ok(Val::Code(CodeVal::from_stmts(
                    stmts,
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_for_indices" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let mut out = Vec::new();
                if let Some(Expr::For(f)) = cv.as_expr()
                    && let Some(ty) = self.expr_types.get(&ExprKey::For(f.pos))
                {
                    let dims: Vec<u64> = match ty {
                        Ty::Array(_, n) => vec![*n],
                        Ty::Matrix(_, ds) => ds.clone(),
                        _ => Vec::new(),
                    };
                    for ((name, _), size) in f.indices.iter().zip(dims) {
                        out.push(Val::Tuple(vec![
                            Val::Str(name.clone()),
                            Val::Int(size as i128),
                        ]));
                    }
                }
                Ok(Val::List(out))
            }
            "__code_for_body" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                if let Some(Expr::For(f)) = cv.as_expr() {
                    Ok(Val::Code(CodeVal::from_stmts(
                        f.round.body.clone(),
                        self.defs,
                        self.value_calls,
                    )))
                } else {
                    Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_for_body` requires a `for` code node",
                    )))
                }
            }
            "__code_lit_int" => {
                let Val::Int(n) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_lit_int` requires an integer",
                    )));
                };
                let negative = n < 0;
                let magnitude = n.unsigned_abs();
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Number {
                        text: magnitude.to_string(),
                        magnitude,
                        negative,
                        pos,
                    },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_index" => {
                let arr = self.expect_code(&c.args[0].value, env)?.into_expr(pos);
                let Val::List(items) = self.eval_expr(&c.args[1].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_index` requires a list of index `Code[...]`",
                    )));
                };
                let mut idxs = Vec::with_capacity(items.len());
                for it in items {
                    let Val::Code(cv) = it else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_index` indices must be `Code[...]`",
                        )));
                    };
                    idxs.push(cv.into_expr(pos));
                }
                let index_expr = if idxs.len() == 1 {
                    idxs.pop().expect("len 1")
                } else {
                    Expr::Tuple { pos, items: idxs }
                };
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Index {
                        of: Box::new(arr),
                        index: Box::new(index_expr),
                        pos,
                    },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_array" => {
                let Val::List(items) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_array` requires a list of `Code[...]`",
                    )));
                };
                let mut exprs = Vec::with_capacity(items.len());
                for it in items {
                    let Val::Code(cv) = it else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_array` elements must be `Code[...]`",
                        )));
                    };
                    exprs.push(cv.into_expr(pos));
                }
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::List { pos, items: exprs },
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_for" => {
                let Val::List(items) = self.eval_expr(&c.args[0].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_for` requires a list of index names",
                    )));
                };
                if items.is_empty() {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_for` requires at least one index name",
                    )));
                }
                let mut indices = Vec::with_capacity(items.len());
                for it in items {
                    let Val::Str(name) = it else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_for` index names must be strings",
                        )));
                    };
                    indices.push((name, pos));
                }
                let body = self.expect_code(&c.args[1].value, env)?;
                let (name, at) = indices[0].clone();
                let zero = || Expr::Number {
                    text: "0".to_string(),
                    magnitude: 0,
                    negative: false,
                    pos: at,
                };
                let round = Loop {
                    pos,
                    range: Some(crate::parser::Range {
                        name,
                        pos: at,
                        from: zero(),
                        to: zero(),
                    }),
                    over: None,
                    decreases: None,
                    invariants: Vec::new(),
                    body: body.into_stmts(),
                    end: pos,
                };
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::For(Box::new(crate::parser::For {
                        pos,
                        indices,
                        round,
                    })),
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_call" => {
                let target = self.expect_code(&c.args[0].value, env)?;
                let Val::List(items) = self.eval_expr(&c.args[1].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_call` requires a list of `Code[...]` arguments",
                    )));
                };
                let mut args = Vec::with_capacity(items.len());
                for it in items {
                    let Val::Code(cv) = it else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_call` arguments must be `Code[...]`",
                        )));
                    };
                    args.push(Arg {
                        name: None,
                        value: cv.into_expr(pos),
                        after: false,
                        mutable: None,
                        given_back: false,
                        keeps: false,
                        take: None,
                        written: true,
                        piped: None,
                        spread: None,
                    });
                }
                let call = match target.as_expr() {
                    Some(Expr::Call(orig)) => {
                        let mut cloned = orig.clone();
                        cloned.args = args;
                        cloned
                    }
                    Some(Expr::Name { name, pos: npos }) => {
                        let fn_id = self.defs.function(*npos, name);
                        if let Some(f) = fn_id {
                            for (arg, param) in
                                args.iter_mut().zip(&self.defs.file.functions[f].params)
                            {
                                if param.mutable && matches!(arg.value, Expr::Name { .. }) {
                                    arg.mutable = Some(pos);
                                } else if param.take
                                    && !param.mutable
                                    && matches!(arg.value, Expr::Name { .. })
                                {
                                    arg.take = Some(pos);
                                }
                            }
                        }
                        let callee = fn_id
                            .map(|f| self.defs.file.functions[f].name.clone())
                            .unwrap_or_else(|| name.clone());
                        Call {
                            through: None,
                            type_args: Vec::new(),
                            qualifier: None,
                            callee,
                            pos,
                            name_pos: *npos,
                            args,
                            end: pos,
                        }
                    }
                    Some(Expr::Slice { pos: spos, .. }) if args.len() == 3 => {
                        let mut it = args.into_iter();
                        let of = it.next().unwrap().value;
                        let from = it.next().unwrap().value;
                        let to = it.next().unwrap().value;
                        return Ok(Val::Code(CodeVal::from_expr(
                            Expr::Slice {
                                of: Box::new(of),
                                from: Some(Box::new(from)),
                                to: Some(Box::new(to)),
                                pos: *spos,
                            },
                            self.defs,
                            self.value_calls,
                        )));
                    }
                    _ => {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_call` requires a call or function name",
                        )));
                    }
                };
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Call(call),
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_fn_module" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let module = self
                    .resolve_fn_index(&cv)
                    .and_then(|f| {
                        let m = module_of(self.defs.file.functions[f].pos);
                        self.defs
                            .resolution
                            .modules
                            .get(&m)
                            .map(|md| md.name.clone())
                    })
                    .or_else(|| {
                        let Some(Expr::Call(call)) = cv.as_expr() else {
                            return None;
                        };
                        if let Some((q, _)) = &call.qualifier
                            && let Some(m) = prelude_trait_module(written_name(q))
                        {
                            return Some(m.to_string());
                        }
                        if let Some((home, _)) = self.defs.resolution.qualified(&call.callee) {
                            return self
                                .defs
                                .resolution
                                .modules
                                .get(&home)
                                .map(|md| md.name.clone());
                        }
                        let here = module_of(call.name_pos);
                        if let Some((home, _)) = self.defs.resolution.import_of(here, &call.callee)
                        {
                            return self
                                .defs
                                .resolution
                                .modules
                                .get(&home)
                                .map(|md| md.name.clone());
                        }
                        None
                    })
                    .unwrap_or_default();
                Ok(Val::Str(module))
            }
            "__code_has_trait_impl" => {
                let trait_name = self.expect_str(&c.args[0].value, env)?;
                let cv = self.expect_code(&c.args[1].value, env)?;
                let found = self
                    .resolve_fn_index(&cv)
                    .filter(|&f| self.defs.file.functions[f].generics.is_empty())
                    .and_then(|f| {
                        let k = self
                            .defs
                            .file
                            .traits
                            .iter()
                            .position(|t| written_name(&t.name) == trait_name)?;
                        let arity = self.defs.file.traits[k].generics.len();
                        let mut types = vec![Ty::Unknown; arity];
                        if !types.is_empty() {
                            types[0] = Ty::Named(f);
                        }
                        Some(matches!(
                            self.defs
                                .find(k, &types, &Scope::default(), &mut Vec::new()),
                            Found::Yes(_, traits::By::Impl(_, _))
                        ))
                    })
                    .unwrap_or(false);
                Ok(Val::Bool(found))
            }
            "__code_fn_args_struct" => {
                let target = self.expect_code(&c.args[0].value, env)?;
                let Val::List(entries) = self.eval_expr(&c.args[1].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_fn_args_struct` requires a list of `(str, Code[...])`",
                    )));
                };
                let Some(f) = self.resolve_fn_index(&target) else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_fn_args_struct` requires a function call or name",
                    )));
                };
                let Some(s) = self.defs.args_of(f) else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "function has no `Args` struct",
                    )));
                };
                let sdef = &self.defs.file.structs[s];
                let mut args = Vec::with_capacity(entries.len());
                for item in entries {
                    let Val::Tuple(mut pair) = item else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn_args_struct` entry must be `(str, Code[...])`",
                        )));
                    };
                    if pair.len() != 2 {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn_args_struct` entry must be `(str, Code[...])`",
                        )));
                    }
                    let Val::Code(val_cv) = pair.pop().expect("len 2") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn_args_struct` field value must be `Code[...]`",
                        )));
                    };
                    let Val::Str(fname) = pair.pop().expect("len 1") else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_fn_args_struct` field name must be `str`",
                        )));
                    };
                    args.push(Arg {
                        name: Some((fname, pos)),
                        value: val_cv.into_expr(pos),
                        after: false,
                        mutable: None,
                        given_back: false,
                        keeps: false,
                        take: None,
                        written: true,
                        piped: None,
                        spread: None,
                    });
                }
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Call(Call {
                        through: None,
                        type_args: Vec::new(),
                        qualifier: None,
                        callee: written_name(&sdef.name).to_string(),
                        pos,
                        name_pos: sdef.pos,
                        args,
                        end: pos,
                    }),
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_trait_call" => {
                let trait_name = self.expect_str(&c.args[0].value, env)?;
                let method_name = self.expect_str(&c.args[1].value, env)?;
                let target = self.expect_code(&c.args[2].value, env)?;
                let Val::List(items) = self.eval_expr(&c.args[3].value, env)? else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_trait_call` requires a list of `Code[...]` arguments",
                    )));
                };
                let Some(f) = self.resolve_fn_index(&target) else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        "`__code_trait_call` requires a function call or name",
                    )));
                };
                let Some(k) = self
                    .defs
                    .file
                    .traits
                    .iter()
                    .position(|t| written_name(&t.name) == trait_name)
                else {
                    return Err(Control::Error(Error::new(
                        c.pos,
                        format!("unknown trait `{trait_name}`"),
                    )));
                };
                let tdef = &self.defs.file.traits[k];
                let fdef = &self.defs.file.functions[f];
                let mut args = Vec::with_capacity(items.len());
                for it in items {
                    let Val::Code(cv) = it else {
                        return Err(Control::Error(Error::new(
                            c.pos,
                            "`__code_trait_call` arguments must be `Code[...]`",
                        )));
                    };
                    args.push(Arg {
                        name: None,
                        value: cv.into_expr(pos),
                        after: false,
                        mutable: None,
                        given_back: false,
                        keeps: false,
                        take: None,
                        written: true,
                        piped: None,
                        spread: None,
                    });
                }
                Ok(Val::Code(CodeVal::from_expr(
                    Expr::Call(Call {
                        through: None,
                        type_args: vec![Expr::Name {
                            name: written_name(&fdef.name).to_string(),
                            pos: fdef.pos,
                        }],
                        qualifier: Some((written_name(&tdef.name).to_string(), tdef.pos)),
                        callee: method_name,
                        pos,
                        name_pos: tdef.pos,
                        args,
                        end: pos,
                    }),
                    self.defs,
                    self.value_calls,
                )))
            }
            "__code_cast" => self.eval_expr(&c.args[0].value, env),
            "__code_error" => {
                let msg = self.expect_str(&c.args[0].value, env)?;
                Err(Control::Error(Error::new(self.call_pos, msg)))
            }
            "__code_error_at" => {
                let cv = self.expect_code(&c.args[0].value, env)?;
                let msg = self.expect_str(&c.args[1].value, env)?;
                let err_pos = match cv.first_stmt() {
                    Some(Stmt::Expr(e)) => e.pos(),
                    _ => self.call_pos,
                };
                Err(Control::Error(Error::new(err_pos, msg)))
            }
            _ => Err(Control::Error(Error::new(
                c.pos,
                format!("unknown code intrinsic `{}`", c.callee),
            ))),
        }
    }
}

fn subst_stmts(stmts: &[Stmt], map: &HashMap<String, Expr>) -> Vec<Stmt> {
    if map.is_empty() {
        return stmts.to_vec();
    }
    let mut cur = map.clone();
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        match stmt {
            Stmt::Define {
                name,
                pos,
                var,
                ty,
                value,
            } => {
                let value = subst_expr(value, &cur);
                cur.remove(name);
                out.push(Stmt::Define {
                    name: name.clone(),
                    pos: *pos,
                    var: *var,
                    ty: ty.clone(),
                    value,
                });
            }
            Stmt::Destructure { pattern, ty, value } => {
                let value = subst_expr(value, &cur);
                remove_pattern_names(pattern, &mut cur);
                out.push(Stmt::Destructure {
                    pattern: pattern.clone(),
                    ty: ty.clone(),
                    value,
                });
            }
            Stmt::Assign {
                name,
                pos,
                fields,
                at,
                value,
            } => {
                let at = at
                    .as_ref()
                    .map(|p| Box::new((subst_expr(&p.0, &cur), subst_expr(&p.1, &cur))));
                let value = subst_expr(value, &cur);
                out.push(Stmt::Assign {
                    name: name.clone(),
                    pos: *pos,
                    fields: fields.clone(),
                    at,
                    value,
                });
            }
            Stmt::Expr(e) => out.push(Stmt::Expr(subst_expr(e, &cur))),
        }
    }
    out
}

fn remove_pattern_names(pattern: &Pattern, map: &mut HashMap<String, Expr>) {
    match pattern {
        Pattern::Bind { name, .. } => {
            map.remove(name);
        }
        Pattern::Case { inner: Some(p), .. } => remove_pattern_names(p, map),
        Pattern::Tuple { items, .. } | Pattern::List { items, .. } => {
            for p in items {
                remove_pattern_names(p, map);
            }
        }
        _ => {}
    }
}

fn subst_expr(expr: &Expr, map: &HashMap<String, Expr>) -> Expr {
    if map.is_empty() {
        return expr.clone();
    }
    match expr {
        Expr::Name { name, .. } => map.get(name).cloned().unwrap_or_else(|| expr.clone()),
        Expr::Arith {
            op,
            left,
            right,
            op_pos,
        } => Expr::Arith {
            op: *op,
            left: Box::new(subst_expr(left, map)),
            right: Box::new(subst_expr(right, map)),
            op_pos: *op_pos,
        },
        Expr::Field { of, name, pos } => Expr::Field {
            of: Box::new(subst_expr(of, map)),
            name: name.clone(),
            pos: *pos,
        },
        Expr::Call(c) => {
            let mut new_c = c.clone();
            new_c.through = c.through.as_deref().map(|t| Box::new(subst_expr(t, map)));
            for a in &mut new_c.args {
                a.value = subst_expr(&a.value, map);
            }
            Expr::Call(new_c)
        }
        Expr::Tuple { pos, items } => Expr::Tuple {
            pos: *pos,
            items: items.iter().map(|i| subst_expr(i, map)).collect(),
        },
        Expr::List { pos, items } => Expr::List {
            pos: *pos,
            items: items.iter().map(|i| subst_expr(i, map)).collect(),
        },
        Expr::Case { name, pos, payload } => Expr::Case {
            name: name.clone(),
            pos: *pos,
            payload: payload.as_deref().map(|p| Box::new(subst_expr(p, map))),
        },
        Expr::Match(m) => {
            let of = subst_expr(&m.of, map);
            let arms = m
                .arms
                .iter()
                .map(|arm| {
                    let mut inner = map.clone();
                    remove_pattern_names(&arm.pattern, &mut inner);
                    Arm {
                        pattern: arm.pattern.clone(),
                        body: subst_stmts(&arm.body, &inner),
                        end: arm.end,
                    }
                })
                .collect();
            Expr::Match(Box::new(Match {
                pos: m.pos,
                of,
                arms,
                form: m.form,
                checked: m.checked.clone(),
            }))
        }
        Expr::Lambda(l) => {
            let mut inner = map.clone();
            for (p, _) in &l.params {
                inner.remove(p);
            }
            let mut new_l = (**l).clone();
            new_l.body = subst_stmts(&l.body, &inner);
            Expr::Lambda(Box::new(new_l))
        }
        Expr::Index { of, index, pos } => Expr::Index {
            of: Box::new(subst_expr(of, map)),
            index: Box::new(subst_expr(index, map)),
            pos: *pos,
        },
        other => other.clone(),
    }
}
