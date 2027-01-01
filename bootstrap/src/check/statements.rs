//! Compound statements built from data: tuples (`P and Q`), enums (`P or Q`
//! and `Never`), and function types that may name their parameters (`P gives Q`
//! and `for every x, P`).

use std::collections::HashSet;

use super::*;
use crate::parser::{Arm, Match};

/// A statement as a type, built from boolean expressions, tuples, enums, and
/// function types whose result is a statement.
#[derive(Clone, Debug)]
pub(super) enum Prop {
    /// A boolean expression `e`, the statement that `e` is true.
    Bool {
        expr: Box<Expr>,
        /// Evaluated in the scope where this proof was introduced, if any.
        held: Option<proof_functions::Held>,
    },
    /// P and Q: a tuple of statements `(P, Q, ...)`.
    Tuple(Vec<Prop>),
    /// P or Q, or Never when `cases` is empty: an enum whose cases all hold
    /// statements (or an enum with no case).
    Enum {
        def: usize,
        cases: Vec<(String, Prop)>,
    },
    /// P gives Q, or for every `x`, P: a function type whose result is a
    /// statement that may name its parameters.
    Fn {
        params: Vec<PropParam>,
        result: Box<Prop>,
    },
}

/// One parameter of a `Prop::Fn`.
#[derive(Clone, Debug)]
pub(super) struct PropParam {
    pub(super) name: Option<String>,
    pub(super) ty: Ty,
    pub(super) prop: Option<Prop>,
}

impl Prop {
    /// Whether this is `Never` (an enum with no case).
    pub(super) fn is_never(&self) -> bool {
        matches!(self, Prop::Enum { cases, .. } if cases.is_empty())
    }
}

impl Defs<'_> {
    /// Whether `ty` is a proof type, which is erased before code generation
    /// and takes zero scalars in every executable.
    pub(super) fn is_proof_ty(&self, ty: &Ty) -> bool {
        self.is_proof_ty_seen(ty, &mut Vec::new())
    }

    fn is_proof_ty_seen(&self, ty: &Ty, seen: &mut Vec<usize>) -> bool {
        match ty {
            Ty::Proof => true,
            Ty::Tuple(items) => {
                !items.is_empty() && items.iter().all(|t| self.is_proof_ty_seen(t, seen))
            }
            Ty::Fn(items) => items.last().is_some_and(|r| self.is_proof_ty_seen(r, seen)),
            Ty::Enum(e, args) => {
                let def = &self.file.enums[*e];
                if def.cases.is_empty() {
                    return true;
                }
                if seen.contains(e) {
                    return false;
                }
                seen.push(*e);
                let all_proof = self.cases[*e].iter().all(|c| {
                    c.as_ref()
                        .is_some_and(|t| self.is_proof_ty_seen(&t.subst(args), seen))
                });
                seen.pop();
                all_proof
            }
            _ => false,
        }
    }

    /// Builds the `Prop` of a syntactic `Type`, if it is a statement type.
    pub(super) fn prop_of(
        &self,
        t: &Type,
        scope: &Scope,
        type_args: &[Option<Prop>],
    ) -> Option<Prop> {
        self.prop_of_depth(t, scope, type_args, 0)
    }

    fn prop_of_depth(
        &self,
        t: &Type,
        scope: &Scope,
        type_args: &[Option<Prop>],
        depth: usize,
    ) -> Option<Prop> {
        if depth > 32 {
            return None;
        }
        if let Some(expr) = &t.statement {
            return Some(Prop::Bool {
                expr: expr.clone(),
                held: None,
            });
        }
        if t.name.is_empty() && !t.function {
            if t.args.is_empty() {
                return None;
            }
            let items: Option<Vec<Prop>> = t
                .args
                .iter()
                .map(|a| self.prop_of_depth(a, scope, type_args, depth + 1))
                .collect();
            return items.map(Prop::Tuple);
        }
        if t.function {
            let (res_ty, param_tys) = t.args.split_last()?;
            let result = self.prop_of_depth(res_ty, scope, type_args, depth + 1)?;
            let mut params = Vec::with_capacity(param_tys.len());
            for (i, pt) in param_tys.iter().enumerate() {
                let name = t.param_names.get(i).cloned().flatten();
                let mut errs = Vec::new();
                let ty = self.resolve(pt, scope, &mut errs);
                let prop = self.prop_of_depth(pt, scope, type_args, depth + 1);
                params.push(PropParam { name, ty, prop });
            }
            return Some(Prop::Fn {
                params,
                result: Box::new(result),
            });
        }
        if let Some(idx) = scope.names.iter().position(|n| n == &t.name) {
            return type_args.get(idx).cloned().flatten();
        }
        match self.type_at(t.pos, &t.name)? {
            Item::Enum(e) => {
                let def = &self.file.enums[e];
                if def.cases.is_empty() {
                    return Some(Prop::Enum {
                        def: e,
                        cases: Vec::new(),
                    });
                }
                let arg_props: Vec<Option<Prop>> = t
                    .args
                    .iter()
                    .map(|a| self.prop_of_depth(a, scope, type_args, depth + 1))
                    .collect();
                let mut cases = Vec::with_capacity(def.cases.len());
                for c in &def.cases {
                    let case_ty = c.ty.as_ref()?;
                    let case_prop =
                        self.prop_of_depth(case_ty, &self.enum_scopes[e], &arg_props, depth + 1)?;
                    cases.push((c.name.clone(), case_prop));
                }
                Some(Prop::Enum { def: e, cases })
            }
            Item::Struct(s) => {
                let def = &self.file.structs[s];
                let alias = def.alias.as_ref()?;
                let arg_props: Vec<Option<Prop>> = t
                    .args
                    .iter()
                    .map(|a| self.prop_of_depth(a, scope, type_args, depth + 1))
                    .collect();
                self.prop_of_depth(alias, &self.struct_scopes[s], &arg_props, depth + 1)
            }
            _ => None,
        }
    }

    /// The `Prop::Fn` of a function definition when used as a first-class proof
    /// function value. A function with `requires` preconditions or effects
    /// cannot satisfy a `Prop::Fn` that omits them.
    pub(super) fn fn_prop(&self, f: usize) -> Option<Prop> {
        let def = &self.file.functions[f];
        let proof_params = def
            .params
            .iter()
            .filter(|p| p.ty.statement.is_some())
            .count();
        if def.requires.len() > proof_params || !def.effects.is_empty() {
            return None;
        }
        self.fn_prop_for_call(f)
    }

    /// The `Prop::Fn` of a top-level proof function definition for a direct
    /// call (which checks `def.requires` and `def.decreases` separately).
    pub(super) fn fn_prop_for_call(&self, f: usize) -> Option<Prop> {
        let def = &self.file.functions[f];
        let sig = &self.signatures[f];
        let result_ty = def.result.as_ref()?;
        let result = self.prop_of(result_ty, &sig.scope, &[])?;
        let mut params = Vec::with_capacity(def.params.len());
        for (i, p) in def.params.iter().enumerate() {
            let ty = sig.params[i].1.clone();
            let prop = self.prop_of(&p.ty, &sig.scope, &[]);
            params.push(PropParam {
                name: Some(p.name.clone()),
                ty,
                prop,
            });
        }
        Some(Prop::Fn {
            params,
            result: Box::new(result),
        })
    }

    /// Whether a function definition returns any proof type (boolean statement,
    /// tuple of statements, proof enum, `Never`, or proof function).
    pub(super) fn is_proof_fn_def(&self, f: usize) -> bool {
        self.is_proof_ty(&self.signatures[f].gives)
    }

    /// Whether a proof function should be checked by the compound-statement
    /// checker rather than the kernel-step proof checker.
    pub(super) fn is_compound_proof_fn(&self, f: usize) -> bool {
        let def = &self.file.functions[f];
        let sig = &self.signatures[f];
        let Some(res) = def.result.as_ref() else {
            return false;
        };
        if !self.is_proof_ty(&sig.gives) {
            return false;
        }
        // Any non-boolean proof result (tuple, enum, Never, proof fn)
        if res.statement.is_none() {
            return true;
        }
        // Any parameter with a non-boolean compound proof type (tuple, enum, Never, proof fn)
        if def
            .params
            .iter()
            .any(|p| p.ty.statement.is_none() && self.prop_of(&p.ty, &sig.scope, &[]).is_some())
        {
            return true;
        }
        // Or a body that uses compound proof constructs (bare `arith`, `match` on enum,
        // tuples, cases, lambdas, destructuring, field calls)
        body_uses_compound_proof(&def.body)
    }
}

fn body_uses_compound_proof(stmts: &[Stmt]) -> bool {
    for stmt in stmts {
        match stmt {
            Stmt::Destructure { .. } => return true,
            Stmt::Define { value, .. } | Stmt::Expr(value) if expr_uses_compound_proof(value) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn expr_uses_compound_proof(expr: &Expr) -> bool {
    match expr {
        Expr::Name { name, .. } if name == "arith" => true,
        Expr::Tuple { .. } | Expr::Case { .. } | Expr::Lambda(_) => true,
        Expr::Match(m) => match m.form {
            Form::Match => true,
            Form::If { .. } => m.arms.iter().any(|a| body_uses_compound_proof(&a.body)),
            _ => false,
        },
        Expr::Call(c) if c.through.is_some() => true,
        Expr::Field { .. } => true,
        _ => false,
    }
}

/// Substitutes free occurrences of names in `map` inside `expr`.
pub(super) fn subst_expr(expr: &Expr, map: &HashMap<String, Expr>) -> Expr {
    if map.is_empty() {
        return expr.clone();
    }
    match expr {
        Expr::Name { name, .. } => map.get(name).cloned().unwrap_or_else(|| expr.clone()),
        Expr::Field { of, name, pos } => Expr::Field {
            of: Box::new(subst_expr(of, map)),
            name: name.clone(),
            pos: *pos,
        },
        Expr::Index { of, index, pos } => Expr::Index {
            of: Box::new(subst_expr(of, map)),
            index: Box::new(subst_expr(index, map)),
            pos: *pos,
        },
        Expr::Slice { of, from, to, pos } => Expr::Slice {
            of: Box::new(subst_expr(of, map)),
            from: from.as_ref().map(|e| Box::new(subst_expr(e, map))),
            to: to.as_ref().map(|e| Box::new(subst_expr(e, map))),
            pos: *pos,
        },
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
        Expr::Tuple { pos, items } => Expr::Tuple {
            pos: *pos,
            items: items.iter().map(|e| subst_expr(e, map)).collect(),
        },
        Expr::List { pos, items } => Expr::List {
            pos: *pos,
            items: items.iter().map(|e| subst_expr(e, map)).collect(),
        },
        Expr::Case { name, pos, payload } => Expr::Case {
            name: name.clone(),
            pos: *pos,
            payload: payload.as_ref().map(|e| Box::new(subst_expr(e, map))),
        },
        Expr::Call(c) => Expr::Call(Call {
            qualifier: c.qualifier.clone(),
            callee: c.callee.clone(),
            through: c.through.as_ref().map(|e| Box::new(subst_expr(e, map))),
            pos: c.pos,
            name_pos: c.name_pos,
            type_args: c.type_args.clone(),
            args: c
                .args
                .iter()
                .map(|a| crate::parser::Arg {
                    name: a.name.clone(),
                    value: subst_expr(&a.value, map),
                    after: a.after,
                    take: a.take,
                    mutable: a.mutable,
                    given_back: a.given_back,
                    keeps: a.keeps,
                    written: a.written,
                    piped: a.piped,
                    spread: a.spread,
                })
                .collect(),
            end: c.end,
        }),
        Expr::Match(m) => Expr::Match(Box::new(Match {
            pos: m.pos,
            of: subst_expr(&m.of, map),
            arms: m
                .arms
                .iter()
                .map(|a| Arm {
                    pattern: a.pattern.clone(),
                    body: a
                        .body
                        .iter()
                        .map(|s| match s {
                            Stmt::Expr(e) => Stmt::Expr(subst_expr(e, map)),
                            other => other.clone(),
                        })
                        .collect(),
                    end: a.end,
                })
                .collect(),
            form: m.form,
            checked: m.checked.clone(),
        })),
        _ => expr.clone(),
    }
}

/// Collects all identifier names appearing in `expr`.
fn free_vars_expr(expr: &Expr, out: &mut HashSet<String>) {
    match expr {
        Expr::Name { name, .. } => {
            out.insert(name.clone());
        }
        Expr::Field { of, .. } => free_vars_expr(of, out),
        Expr::Index { of, index, .. } => {
            free_vars_expr(of, out);
            free_vars_expr(index, out);
        }
        Expr::Slice { of, from, to, .. } => {
            free_vars_expr(of, out);
            if let Some(f) = from {
                free_vars_expr(f, out);
            }
            if let Some(t) = to {
                free_vars_expr(t, out);
            }
        }
        Expr::Arith { left, right, .. } => {
            free_vars_expr(left, out);
            free_vars_expr(right, out);
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for item in items {
                free_vars_expr(item, out);
            }
        }
        Expr::Case {
            payload: Some(p), ..
        } => free_vars_expr(p, out),
        Expr::Call(c) => {
            if let Some(t) = &c.through {
                free_vars_expr(t, out);
            }
            for a in &c.args {
                free_vars_expr(&a.value, out);
            }
        }
        Expr::Match(m) => {
            free_vars_expr(&m.of, out);
            for a in &m.arms {
                for s in &a.body {
                    if let Stmt::Expr(e) = s {
                        free_vars_expr(e, out);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Collects all free variable names appearing in `prop`.
fn free_vars_prop(prop: &Prop, out: &mut HashSet<String>) {
    match prop {
        Prop::Bool { expr, .. } => free_vars_expr(expr, out),
        Prop::Tuple(items) => {
            for item in items {
                free_vars_prop(item, out);
            }
        }
        Prop::Enum { cases, .. } => {
            for (_, p) in cases {
                free_vars_prop(p, out);
            }
        }
        Prop::Fn { params, result } => {
            let mut bound = HashSet::new();
            for p in params {
                if let Some(pr) = &p.prop {
                    let mut sub = HashSet::new();
                    free_vars_prop(pr, &mut sub);
                    for v in sub {
                        if !bound.contains(&v) {
                            out.insert(v);
                        }
                    }
                }
                if let Some(name) = &p.name {
                    bound.insert(name.clone());
                }
            }
            let mut sub = HashSet::new();
            free_vars_prop(result, &mut sub);
            for v in sub {
                if !bound.contains(&v) {
                    out.insert(v);
                }
            }
        }
    }
}

/// Collects all variable names (both free and bound) appearing in `prop`.
fn all_vars_prop(prop: &Prop, out: &mut HashSet<String>) {
    match prop {
        Prop::Bool { expr, .. } => free_vars_expr(expr, out),
        Prop::Tuple(items) => {
            for item in items {
                all_vars_prop(item, out);
            }
        }
        Prop::Enum { cases, .. } => {
            for (_, p) in cases {
                all_vars_prop(p, out);
            }
        }
        Prop::Fn { params, result } => {
            for p in params {
                if let Some(pr) = &p.prop {
                    all_vars_prop(pr, out);
                }
                if let Some(name) = &p.name {
                    out.insert(name.clone());
                }
            }
            all_vars_prop(result, out);
        }
    }
}

/// Substitutes type parameters in `Prop::Fn` parameter types using `sol`.
pub(super) fn subst_prop_ty(prop: &Prop, sol: &[Option<Ty>]) -> Prop {
    if sol.is_empty() {
        return prop.clone();
    }
    match prop {
        Prop::Bool { .. } => prop.clone(),
        Prop::Tuple(items) => Prop::Tuple(items.iter().map(|p| subst_prop_ty(p, sol)).collect()),
        Prop::Enum { def, cases } => Prop::Enum {
            def: *def,
            cases: cases
                .iter()
                .map(|(n, p)| (n.clone(), subst_prop_ty(p, sol)))
                .collect(),
        },
        Prop::Fn { params, result } => Prop::Fn {
            params: params
                .iter()
                .map(|p| PropParam {
                    name: p.name.clone(),
                    ty: p.ty.partial(sol),
                    prop: p.prop.as_ref().map(|pr| subst_prop_ty(pr, sol)),
                })
                .collect(),
            result: Box::new(subst_prop_ty(result, sol)),
        },
    }
}

/// Capture-avoiding substitution of free names in `prop`.
pub(super) fn subst_prop(prop: &Prop, map: &HashMap<String, Expr>) -> Prop {
    if map.is_empty() {
        return prop.clone();
    }
    match prop {
        Prop::Bool { expr, .. } => Prop::Bool {
            expr: Box::new(subst_expr(expr, map)),
            held: None,
        },
        Prop::Tuple(items) => Prop::Tuple(items.iter().map(|p| subst_prop(p, map)).collect()),
        Prop::Enum { def, cases } => Prop::Enum {
            def: *def,
            cases: cases
                .iter()
                .map(|(n, p)| (n.clone(), subst_prop(p, map)))
                .collect(),
        },
        Prop::Fn { params, result } => {
            let mut used = HashSet::new();
            all_vars_prop(prop, &mut used);
            for e in map.values() {
                free_vars_expr(e, &mut used);
            }
            let mut inner = map.clone();
            let mut new_params = Vec::with_capacity(params.len());
            for p in params {
                let prop = p.prop.as_ref().map(|pr| subst_prop(pr, &inner));
                let new_name = if let Some(name) = &p.name {
                    inner.remove(name);
                    let captured = inner.values().any(|e| {
                        let mut fvs = HashSet::new();
                        free_vars_expr(e, &mut fvs);
                        fvs.contains(name)
                    });
                    if captured {
                        let mut k = 0usize;
                        let fresh = loop {
                            let cand = format!("{name}$cap{k}");
                            if used.insert(cand.clone()) {
                                break cand;
                            }
                            k += 1;
                        };
                        inner.insert(
                            name.clone(),
                            Expr::Name {
                                name: fresh.clone(),
                                pos: Pos::START,
                            },
                        );
                        Some(fresh)
                    } else {
                        Some(name.clone())
                    }
                } else {
                    None
                };
                new_params.push(PropParam {
                    name: new_name,
                    ty: p.ty.clone(),
                    prop,
                });
            }
            Prop::Fn {
                params: new_params,
                result: Box::new(subst_prop(result, &inner)),
            }
        }
    }
}

/// Structural equality of two expressions ignoring source positions.
pub(super) fn exprs_alpha_eq(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::Name { name: a, .. }, Expr::Name { name: b, .. }) => a == b,
        (
            Expr::Number {
                magnitude: m1,
                negative: n1,
                ..
            },
            Expr::Number {
                magnitude: m2,
                negative: n2,
                ..
            },
        ) => m1 == m2 && n1 == n2,
        (Expr::Text { text: a, .. }, Expr::Text { text: b, .. }) => a == b,
        (
            Expr::Float {
                text: t1,
                negative: n1,
                ..
            },
            Expr::Float {
                text: t2,
                negative: n2,
                ..
            },
        ) => t1 == t2 && n1 == n2,
        (
            Expr::Field {
                of: o1, name: n1, ..
            },
            Expr::Field {
                of: o2, name: n2, ..
            },
        ) => n1 == n2 && exprs_alpha_eq(o1, o2),
        (
            Expr::Index {
                of: o1, index: i1, ..
            },
            Expr::Index {
                of: o2, index: i2, ..
            },
        ) => exprs_alpha_eq(o1, o2) && exprs_alpha_eq(i1, i2),
        (
            Expr::Slice {
                of: o1,
                from: f1,
                to: t1,
                ..
            },
            Expr::Slice {
                of: o2,
                from: f2,
                to: t2,
                ..
            },
        ) => {
            exprs_alpha_eq(o1, o2)
                && opt_expr_eq(f1.as_deref(), f2.as_deref())
                && opt_expr_eq(t1.as_deref(), t2.as_deref())
        }
        (
            Expr::Arith {
                op: op1,
                left: l1,
                right: r1,
                ..
            },
            Expr::Arith {
                op: op2,
                left: l2,
                right: r2,
                ..
            },
        ) => op1 == op2 && exprs_alpha_eq(l1, l2) && exprs_alpha_eq(r1, r2),
        (Expr::Tuple { items: a, .. }, Expr::Tuple { items: b, .. })
        | (Expr::List { items: a, .. }, Expr::List { items: b, .. }) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| exprs_alpha_eq(x, y))
        }
        (
            Expr::Case {
                name: n1,
                payload: p1,
                ..
            },
            Expr::Case {
                name: n2,
                payload: p2,
                ..
            },
        ) => n1 == n2 && opt_expr_eq(p1.as_deref(), p2.as_deref()),
        (Expr::Call(c1), Expr::Call(c2)) => {
            c1.callee == c2.callee
                && c1.qualifier.as_ref().map(|(q, _)| q) == c2.qualifier.as_ref().map(|(q, _)| q)
                && opt_expr_eq(c1.through.as_deref(), c2.through.as_deref())
                && c1.args.len() == c2.args.len()
                && c1
                    .args
                    .iter()
                    .zip(&c2.args)
                    .all(|(x, y)| exprs_alpha_eq(&x.value, &y.value))
        }
        (Expr::Match(m1), Expr::Match(m2)) => {
            m1.form == m2.form
                && exprs_alpha_eq(&m1.of, &m2.of)
                && m1.arms.len() == m2.arms.len()
                && m1.arms.iter().zip(&m2.arms).all(|(a1, a2)| {
                    patterns_eq(&a1.pattern, &a2.pattern)
                        && a1.body.len() == a2.body.len()
                        && a1.body.iter().zip(&a2.body).all(|(s1, s2)| match (s1, s2) {
                            (Stmt::Expr(e1), Stmt::Expr(e2)) => exprs_alpha_eq(e1, e2),
                            _ => false,
                        })
                })
        }
        _ => false,
    }
}

fn opt_expr_eq(a: Option<&Expr>, b: Option<&Expr>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => exprs_alpha_eq(x, y),
        (None, None) => true,
        _ => false,
    }
}

fn patterns_eq(a: &Pattern, b: &Pattern) -> bool {
    match (a, b) {
        (Pattern::Bind { name: a, .. }, Pattern::Bind { name: b, .. }) => a == b,
        (
            Pattern::Case {
                name: n1,
                inner: p1,
                ..
            },
            Pattern::Case {
                name: n2,
                inner: p2,
                ..
            },
        ) => {
            n1 == n2
                && match (p1, p2) {
                    (Some(x), Some(y)) => patterns_eq(x, y),
                    (None, None) => true,
                    _ => false,
                }
        }
        (
            Pattern::Number {
                magnitude: m1,
                negative: n1,
                ..
            },
            Pattern::Number {
                magnitude: m2,
                negative: n2,
                ..
            },
        ) => m1 == m2 && n1 == n2,
        (Pattern::Text { text: a, .. }, Pattern::Text { text: b, .. }) => a == b,
        (Pattern::Tuple { items: a, .. }, Pattern::Tuple { items: b, .. }) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| patterns_eq(x, y))
        }
        _ => false,
    }
}

/// Whether two `Prop`s are alpha-equivalent (equal after renaming bound
/// parameter names of `Prop::Fn`).
pub(super) fn props_eq(a: &Prop, b: &Prop) -> bool {
    props_eq_at(a, b, 0)
}

fn props_eq_at(a: &Prop, b: &Prop, next_id: usize) -> bool {
    match (a, b) {
        (Prop::Bool { expr: e1, .. }, Prop::Bool { expr: e2, .. }) => exprs_alpha_eq(e1, e2),
        (Prop::Tuple(t1), Prop::Tuple(t2)) => {
            t1.len() == t2.len() && t1.iter().zip(t2).all(|(x, y)| props_eq_at(x, y, next_id))
        }
        (Prop::Enum { def: d1, cases: c1 }, Prop::Enum { def: d2, cases: c2 }) => {
            d1 == d2
                && c1.len() == c2.len()
                && c1
                    .iter()
                    .zip(c2)
                    .all(|((n1, p1), (n2, p2))| n1 == n2 && props_eq_at(p1, p2, next_id))
        }
        (
            Prop::Fn {
                params: p1,
                result: r1,
            },
            Prop::Fn {
                params: p2,
                result: r2,
            },
        ) => {
            if p1.len() != p2.len() {
                return false;
            }
            let mut m1 = HashMap::new();
            let mut m2 = HashMap::new();
            let mut id = next_id;
            for (a_p, b_p) in p1.iter().zip(p2) {
                if a_p.ty != b_p.ty {
                    return false;
                }
                match (&a_p.prop, &b_p.prop) {
                    (Some(pa), Some(pb)) => {
                        if !props_eq_at(&subst_prop(pa, &m1), &subst_prop(pb, &m2), id) {
                            return false;
                        }
                    }
                    (None, None) => {}
                    _ => return false,
                }
                let canon = Expr::Name {
                    name: format!("@{id}"),
                    pos: Pos::START,
                };
                id += 1;
                if let Some(n) = &a_p.name {
                    m1.insert(n.clone(), canon.clone());
                }
                if let Some(n) = &b_p.name {
                    m2.insert(n.clone(), canon);
                }
            }
            props_eq_at(&subst_prop(r1, &m1), &subst_prop(r2, &m2), id)
        }
        _ => false,
    }
}

/// Strips synthetic compiler suffixes (`@outerN`, `$capN`) so user-facing
/// diagnostics always show the original source name.
pub(super) fn clean_name(n: &str) -> Option<String> {
    if let Some((base, _)) = n.split_once("@outer") {
        Some(base.to_string())
    } else if let Some((base, _)) = n.split_once("$cap") {
        Some(base.to_string())
    } else {
        None
    }
}

/// Human-readable form of a `Prop` for diagnostics.
pub(super) fn written_prop(prop: &Prop, defs: &Defs) -> String {
    match prop {
        Prop::Bool { expr, .. } => proof::written_contract(&clean_name, expr),
        Prop::Tuple(items) => {
            let parts: Vec<String> = items.iter().map(|p| written_prop(p, defs)).collect();
            format!("({})", parts.join(", "))
        }
        Prop::Enum { def, cases } => {
            let name = written_name(&defs.file.enums[*def].name);
            if cases.is_empty() {
                name.to_string()
            } else {
                let parts: Vec<String> = cases
                    .iter()
                    .map(|(n, p)| format!("{n}: {}", written_prop(p, defs)))
                    .collect();
                format!("{name}({})", parts.join(" | "))
            }
        }
        Prop::Fn { params, result } => {
            let parts: Vec<String> = params
                .iter()
                .map(|p| {
                    let ty = match &p.prop {
                        Some(pr) => written_prop(pr, defs),
                        None => defs.describe(&p.ty, &Scope::default()),
                    };
                    match &p.name {
                        Some(n) => {
                            let shown = clean_name(n);
                            format!("{}: {ty}", shown.as_deref().unwrap_or(n))
                        }
                        None => ty,
                    }
                })
                .collect();
            format!("fn({}) -> {}", parts.join(", "), written_prop(result, defs))
        }
    }
}

impl<'a> Checker<'a> {
    /// Assumes all boolean facts directly guaranteed by `prop` (including both
    /// halves of a tuple of proofs).
    pub(super) fn assume_prop(&mut self, body: &mut Body<'a>, prop: &Prop) {
        match prop {
            Prop::Bool { expr, .. } => {
                let was_contract = std::mem::replace(&mut body.contract, true);
                let errors_before = self.errors.len();
                self.condition(body, expr);
                self.errors.truncate(errors_before);
                body.contract = was_contract;
                self.assume(body, expr, true);
            }
            Prop::Tuple(items) => {
                for item in items {
                    self.assume_prop(body, item);
                }
            }
            Prop::Enum { .. } | Prop::Fn { .. } => {}
        }
    }

    /// Type-checks all boolean expressions inside `prop` in `body` (with
    /// `body.contract = true`), introducing bound parameter names of `Prop::Fn`.
    pub(super) fn check_prop_well_formed(&mut self, body: &mut Body<'a>, prop: &Prop) {
        let was_contract = std::mem::replace(&mut body.contract, true);
        match prop {
            Prop::Bool { expr, .. } => {
                self.condition(body, expr);
            }
            Prop::Tuple(items) => {
                for item in items {
                    self.check_prop_well_formed(body, item);
                }
            }
            Prop::Enum { cases, .. } => {
                for (_, p) in cases {
                    self.check_prop_well_formed(body, p);
                }
            }
            Prop::Fn { params, result } => {
                let names_mark = body.names.len();
                let facts_mark = body.facts.mark();
                for p in params {
                    if let Some(pr) = &p.prop {
                        self.check_prop_well_formed(body, pr);
                        self.assume_prop(body, pr);
                    }
                    if let Some(name) = &p.name {
                        body.names.push((name.clone(), p.ty.clone()));
                    }
                }
                self.check_prop_well_formed(body, result);
                body.truncate_names(names_mark);
                body.facts.reset(&facts_mark);
            }
        }
        body.contract = was_contract;
    }

    /// Evaluates a `Prop::Bool` in `body` so it carries its `Held` formula.
    pub(super) fn evaluate_prop(&mut self, body: &mut Body<'a>, prop: &Prop) -> Prop {
        match prop {
            Prop::Bool { expr, held: None } => Prop::Bool {
                expr: expr.clone(),
                held: Some(self.held(body, expr)),
            },
            Prop::Tuple(items) => {
                Prop::Tuple(items.iter().map(|p| self.evaluate_prop(body, p)).collect())
            }
            other => other.clone(),
        }
    }

    /// Checks that a proof value of statement `given` satisfies `owed`,
    /// reporting an error at `pos` otherwise.
    pub(super) fn check_prop_satisfies(
        &mut self,
        body: &mut Body<'a>,
        pos: Pos,
        given: &Prop,
        owed: &Prop,
    ) -> bool {
        // Ex falso: a value of an enum with no case proves any statement.
        if given.is_never() {
            return true;
        }
        match (given, owed) {
            (Prop::Bool { expr: g_expr, held }, Prop::Bool { expr: o_expr, .. }) => {
                if exprs_alpha_eq(g_expr, o_expr) {
                    return true;
                }
                let g_held = match held {
                    Some(h) => h.clone(),
                    None => self.held(body, g_expr),
                };
                let o_held = self.held(body, o_expr);
                if let (Some(gf), Some(of)) = (&g_held.formula, &o_held.formula)
                    && proof::arith_proves_from(body, gf, of)
                {
                    return true;
                }
                self.errors.push(Error::new(
                    pos,
                    format!(
                        "this is a proof of `{}`, not of `{}`",
                        g_held.text, o_held.text
                    ),
                ));
                false
            }
            (Prop::Tuple(gs), Prop::Tuple(os)) if gs.len() == os.len() => gs
                .iter()
                .zip(os)
                .all(|(g, o)| self.check_prop_satisfies(body, pos, g, o)),
            (Prop::Enum { def: d1, cases: c1 }, Prop::Enum { def: d2, cases: c2 })
                if d1 == d2 && c1.len() == c2.len() =>
            {
                c1.iter()
                    .zip(c2)
                    .all(|((_, g), (_, o))| self.check_prop_satisfies(body, pos, g, o))
            }
            (Prop::Fn { .. }, Prop::Fn { .. }) if props_eq(given, owed) => true,
            _ => {
                self.errors.push(Error::new(
                    pos,
                    format!(
                        "this proves `{}`, not `{}`",
                        written_prop(given, self.defs),
                        written_prop(owed, self.defs)
                    ),
                ));
                false
            }
        }
    }

    /// Checks a call to a value whose proof type is `Prop::Fn`, returning the
    /// substituted result `Prop` and assuming its facts in `body`.
    pub(super) fn check_prop_call(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        fn_prop: &Prop,
    ) -> Option<Prop> {
        let sol: Vec<Option<Ty>> = (0..body.scope.names.len())
            .map(|i| Some(Ty::Param(i)))
            .collect();
        self.check_prop_call_in_scope(body, call, fn_prop, body.scope, sol)
    }

    /// Checks a call to a value whose proof type is `Prop::Fn` with parameter
    /// types resolved in `vars` and instantiated by `sol`.
    pub(super) fn check_prop_call_in_scope(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        fn_prop: &Prop,
        vars: &Scope,
        mut sol: Vec<Option<Ty>>,
    ) -> Option<Prop> {
        sol.resize(vars.names.len(), None);
        let (res, _) = self.check_prop_call_args(body, call, fn_prop, vars, &mut sol)?;
        let res = self.evaluate_prop(body, &res);
        self.assume_prop(body, &res);
        body.expr_props.insert(addr(call), res.clone());
        Some(res)
    }

    /// Checks a direct call to a top-level proof function `f`, enforcing both
    /// `f.requires` (with arguments substituted in) and `f.decreases`
    /// (termination on recursive calls) *before* assuming the callee's result.
    pub(super) fn check_top_proof_call(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        f: usize,
    ) -> Option<Prop> {
        let fn_prop = self.defs.fn_prop_for_call(f)?;
        let sig = &self.defs.signatures[f];
        let mut sol = vec![None; sig.scope.names.len()];
        let (res, map) = self.check_prop_call_args(body, call, &fn_prop, &sig.scope, &mut sol)?;
        let def = &self.defs.file.functions[f];
        let proof_params = def
            .params
            .iter()
            .filter(|p| p.ty.statement.is_some())
            .count();
        for req in def.requires.iter().skip(proof_params) {
            let goal = subst_expr(req, &map);
            self.prove_bool_with_arith(body, call.pos, &goal);
        }
        self.call_decreases(body, call, f, sig);
        let res = self.evaluate_prop(body, &res);
        self.assume_prop(body, &res);
        body.expr_props.insert(addr(call), res.clone());
        Some(res)
    }

    fn check_prop_call_args(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        fn_prop: &Prop,
        vars: &Scope,
        sol: &mut [Option<Ty>],
    ) -> Option<(Prop, HashMap<String, Expr>)> {
        let Prop::Fn { params, result } = fn_prop else {
            return None;
        };
        if call.args.len() != params.len() {
            self.errors.push(Error::new(
                call.pos,
                format!(
                    "this proof function takes {}, and this gives {}",
                    count(params.len(), "argument"),
                    call.args.len()
                ),
            ));
            return None;
        }
        let mut map = HashMap::new();
        for (arg, param) in call.args.iter().zip(params) {
            if let Some(param_prop) = &param.prop {
                let expected = subst_prop(param_prop, &map);
                self.check_proof_expr(body, &arg.value, &expected);
            } else {
                let expected = param.ty.partial(sol);
                let wanted = if expected.unknown() {
                    Want::Any
                } else {
                    Want::Ty(expected)
                };
                let gives = self.expr(body, &arg.value, &wanted);
                if !gives.unknown() && !param.ty.unknown() {
                    self.fit(body, &arg.value, &gives, &param.ty, sol, vars);
                }
                // A statement names no `mut`.
                if let Some(name) = &param.name {
                    self.refuse_mut_in_proof_arg(body, &arg.value);
                    map.insert(name.clone(), arg.value.clone());
                }
            }
        }
        let res = subst_prop(result, &map);
        Some((res, map))
    }

    /// Refuses an argument that names a `mut` when passed into a statement.
    fn refuse_mut_in_proof_arg(&mut self, body: &Body<'a>, arg: &Expr) {
        let mut all = Vec::new();
        walk(arg, &mut all);
        for e in all {
            if let Expr::Name { name, pos } = e
                && body.vars.contains(name)
            {
                self.errors.push(
                    Error::new(
                        *pos,
                        format!(
                            "a proof is of a statement that names no `mut`, and `{name}` is one"
                        ),
                    )
                    .with_fix("bind its value to a name that is not a `mut` first"),
                );
            }
        }
    }

    /// Checks an expression `expr` against an owed statement `owed`.
    pub(super) fn check_proof_expr(
        &mut self,
        body: &mut Body<'a>,
        expr: &Expr,
        owed: &Prop,
    ) -> Option<Prop> {
        let owed_ty = self.prop_ty(owed);
        self.types.insert(addr(expr), owed_ty.clone());
        if let Expr::Call(call) = expr {
            self.types.insert(addr(call), owed_ty);
        }
        match expr {
            Expr::Hole { name, pos } => {
                body.has_hole = true;
                self.record_proof_hole(*pos, name, written_prop(owed, self.defs));
                return Some(owed.clone());
            }
            Expr::Name { name, pos } if name == "arith" => match owed {
                Prop::Bool { expr: goal, .. } => {
                    self.prove_bool_with_arith(body, *pos, goal);
                    let evaluated = self.evaluate_prop(body, owed);
                    body.expr_props.insert(addr(expr), evaluated.clone());
                    return Some(evaluated);
                }
                _ => {
                    self.errors.push(Error::new(
                        *pos,
                        format!(
                            "`arith` only proves a boolean statement, not `{}`",
                            written_prop(owed, self.defs)
                        ),
                    ));
                    return None;
                }
            },
            Expr::Name { name, pos } => {
                // Local proof in scope?
                if let Some(prop) = body.lookup_prop(name) {
                    self.proof_names.insert(addr(expr));
                    if self.check_prop_satisfies(body, *pos, &prop, owed) {
                        body.expr_props.insert(addr(expr), prop.clone());
                        return Some(prop);
                    }
                    return None;
                }
                // Top-level proof function passed as a value of a `Prop::Fn`?
                if let Some(f) = self.defs.function(*pos, name)
                    && let Some(fn_prop) = self.defs.fn_prop(f)
                {
                    self.proof_names.insert(addr(expr));
                    if self.check_prop_satisfies(body, *pos, &fn_prop, owed) {
                        body.expr_props.insert(addr(expr), fn_prop.clone());
                        return Some(fn_prop);
                    }
                    return None;
                }
                self.errors.push(Error::new(
                    *pos,
                    format!(
                        "`{name}` is not a proof of `{}`",
                        written_prop(owed, self.defs)
                    ),
                ));
                return None;
            }
            Expr::Tuple { items, pos } => {
                let Prop::Tuple(owed_items) = owed else {
                    self.errors.push(Error::new(
                        *pos,
                        format!(
                            "a tuple proves a tuple of statements, not `{}`",
                            written_prop(owed, self.defs)
                        ),
                    ));
                    return None;
                };
                if items.len() != owed_items.len() {
                    self.errors.push(Error::new(
                        *pos,
                        format!(
                            "expected {} proofs in tuple, got {}",
                            owed_items.len(),
                            items.len()
                        ),
                    ));
                    return None;
                }
                let mut results = Vec::with_capacity(items.len());
                for (item, owed_item) in items.iter().zip(owed_items) {
                    results.push(self.check_proof_expr(body, item, owed_item)?);
                }
                let res = Prop::Tuple(results);
                body.expr_props.insert(addr(expr), res.clone());
                return Some(res);
            }
            Expr::Case { name, pos, payload } => {
                let Prop::Enum { def, cases } = owed else {
                    self.errors.push(Error::new(
                        *pos,
                        format!(
                            "`.{name}` proves an enum of statements, not `{}`",
                            written_prop(owed, self.defs)
                        ),
                    ));
                    return None;
                };
                let Some((_, case_prop)) = cases.iter().find(|(n, _)| n == name) else {
                    let ename = written_name(&self.defs.file.enums[*def].name);
                    self.errors.push(Error::new(
                        *pos,
                        format!("`{ename}` has no case named `{name}`"),
                    ));
                    return None;
                };
                let Some(inner) = payload.as_deref() else {
                    self.errors.push(Error::new(
                        *pos,
                        format!(
                            "case `.{name}` needs a proof of `{}`",
                            written_prop(case_prop, self.defs)
                        ),
                    ));
                    return None;
                };
                self.check_proof_expr(body, inner, case_prop)?;
                body.expr_props.insert(addr(expr), owed.clone());
                return Some(owed.clone());
            }
            Expr::Field { of, name, pos } => {
                // Tuple projection: `pair.0`, `pair.1` or struct proof field `s.ordered`
                let got = self.infer_proof_expr(body, expr)?;
                if self.check_prop_satisfies(body, *pos, &got, owed) {
                    body.expr_props.insert(addr(expr), got.clone());
                    return Some(got);
                }
                let _ = (of, name);
                return None;
            }
            Expr::Call(call) => {
                let got = self.infer_proof_expr(body, expr)?;
                if self.check_prop_satisfies(body, call.pos, &got, owed) {
                    body.expr_props.insert(addr(expr), got.clone());
                    return Some(got);
                }
                return None;
            }
            Expr::Lambda(l) => {
                let Prop::Fn { params, result } = owed else {
                    self.errors.push(Error::new(
                        l.pos,
                        format!(
                            "a function proves a function statement, not `{}`",
                            written_prop(owed, self.defs)
                        ),
                    ));
                    return None;
                };
                return self.check_proof_lambda(body, l, params, result, owed);
            }
            Expr::Match(m) => {
                let got = self.check_proof_match(body, m, Some(owed))?;
                if self.check_prop_satisfies(body, m.pos, &got, owed) {
                    body.expr_props.insert(addr(expr), got.clone());
                    return Some(got);
                }
                return None;
            }
            _ => {}
        }
        self.errors.push(Error::new(
            expr.pos(),
            format!("expected a proof of `{}`", written_prop(owed, self.defs)),
        ));
        None
    }

    /// Infers the `Prop` of a proof expression (such as a proof name, tuple of
    /// proofs, proof field access, or call of a proof function).
    pub(super) fn infer_proof_expr(&mut self, body: &mut Body<'a>, expr: &Expr) -> Option<Prop> {
        if let Some(p) = body.expr_props.get(&addr(expr)).cloned() {
            return Some(p);
        }
        match expr {
            Expr::Name { name, pos } => {
                if let Some(prop) = body.lookup_prop(name) {
                    self.proof_names.insert(addr(expr));
                    body.expr_props.insert(addr(expr), prop.clone());
                    return Some(prop);
                }
                if let Some(f) = self.defs.function(*pos, name)
                    && let Some(fn_prop) = self.defs.fn_prop(f)
                {
                    self.proof_names.insert(addr(expr));
                    body.expr_props.insert(addr(expr), fn_prop.clone());
                    return Some(fn_prop);
                }
                None
            }
            Expr::Tuple { items, .. } => {
                let props: Option<Vec<Prop>> = items
                    .iter()
                    .map(|it| self.infer_proof_expr(body, it))
                    .collect();
                let res = Prop::Tuple(props?);
                body.expr_props.insert(addr(expr), res.clone());
                Some(res)
            }
            Expr::Field { of, name, pos } => {
                // Struct proof field, e.g. `s.ordered`
                let of_ty = self.expr(body, of, &Want::Any);
                if let Ty::Struct(s, type_args) = of_ty {
                    let def = &self.defs.file.structs[s];
                    let fi = def.fields.iter().position(|f| &f.name == name)?;
                    let raw =
                        self.defs
                            .prop_of(&def.fields[fi].ty, &self.defs.struct_scopes[s], &[])?;
                    // Substitute each data field name `f` with `of.f`
                    let mut map = HashMap::new();
                    for f in &def.fields {
                        map.insert(
                            f.name.clone(),
                            Expr::Field {
                                of: of.clone(),
                                name: f.name.clone(),
                                pos: *pos,
                            },
                        );
                    }
                    let mut sol: Vec<Option<Ty>> = type_args.into_iter().map(Some).collect();
                    sol.resize(self.defs.struct_scopes[s].names.len(), None);
                    let res = subst_prop_ty(&subst_prop(&raw, &map), &sol);
                    body.expr_props.insert(addr(expr), res.clone());
                    return Some(res);
                }
                // Tuple projection on a proof tuple?
                if let Some(Prop::Tuple(items)) = self.infer_proof_expr(body, of)
                    && let Ok(idx) = name.parse::<usize>()
                    && let Some(item) = items.get(idx)
                {
                    body.expr_props.insert(addr(expr), item.clone());
                    return Some(item.clone());
                }
                None
            }
            Expr::Call(call) => {
                if let Some(p) = body.expr_props.get(&addr(call)).cloned() {
                    return Some(p);
                }
                // 1. Calling a struct proof field: `s.ordered(i, j, p)`
                if let Some(Expr::Field { of, .. }) = call.through.as_deref() {
                    let of_ty = self.expr(body, of, &Want::Any);
                    if let Ty::Struct(s, type_args) = of_ty {
                        let def = &self.defs.file.structs[s];
                        if let Some(fi) = def.fields.iter().position(|f| f.name == call.callee)
                            && let Some(raw) = self.defs.prop_of(
                                &def.fields[fi].ty,
                                &self.defs.struct_scopes[s],
                                &[],
                            )
                        {
                            let mut map = HashMap::new();
                            for f in &def.fields {
                                map.insert(
                                    f.name.clone(),
                                    Expr::Field {
                                        of: of.clone(),
                                        name: f.name.clone(),
                                        pos: call.name_pos,
                                    },
                                );
                            }
                            let fn_prop = subst_prop(&raw, &map);
                            let sol = type_args.into_iter().map(Some).collect();
                            return self.check_prop_call_in_scope(
                                body,
                                call,
                                &fn_prop,
                                &self.defs.struct_scopes[s],
                                sol,
                            );
                        }
                    }
                }
                // 2. Calling a local proof-function binding: `f(i, j, p)`
                if call.qualifier.is_none()
                    && call.through.is_none()
                    && let Some(fn_prop) = body.lookup_prop(&call.callee)
                    && matches!(fn_prop, Prop::Fn { .. })
                {
                    return self.check_prop_call(body, call, &fn_prop);
                }
                // 3. Calling a top-level proof function
                if call.qualifier.is_none()
                    && call.through.is_none()
                    && let Some(f) = self.defs.function(call.name_pos, &call.callee)
                {
                    return self.check_top_proof_call(body, call, f);
                }
                None
            }
            Expr::Match(m) => self.check_proof_match(body, m, None),
            _ => None,
        }
    }

    /// Checks a lambda against an expected `Prop::Fn`.
    fn check_proof_lambda(
        &mut self,
        body: &mut Body<'a>,
        l: &Lambda,
        params: &[PropParam],
        result: &Prop,
        owed: &Prop,
    ) -> Option<Prop> {
        if l.params.len() != params.len() {
            self.errors.push(Error::new(
                l.pos,
                format!(
                    "expected a proof function of {}, got {}",
                    count(params.len(), "parameter"),
                    l.params.len()
                ),
            ));
            return None;
        }
        let names_mark = body.names.len();
        let props_mark = body.props.len();
        let proofs_mark = body.proofs.len();
        let facts_mark = body.facts.mark();
        // If any lambda parameter name collides with a free variable of the
        // expected `Prop::Fn`, bind a fresh alias for the outer variable before
        // pushing the lambda parameters so the lambda parameter cannot capture
        // the outer free variable.
        let mut free_in_owed = HashSet::new();
        free_vars_prop(owed, &mut free_in_owed);
        let mut outer_rename = HashMap::new();
        for (lname, _) in &l.params {
            if free_in_owed.contains(lname) && !outer_rename.contains_key(lname) {
                let outer_name = format!("{lname}@outer{}", body.names.len());
                let outer_ty = body
                    .names
                    .iter()
                    .rev()
                    .find(|(n, _)| n == lname)
                    .map(|(_, t)| t.clone())
                    .unwrap_or(Ty::Unknown);
                body.names.push((outer_name.clone(), outer_ty.clone()));
                if matches!(outer_ty, Ty::Int(_)) {
                    let eq_expr = Expr::Call(Call {
                        qualifier: Some(("Eq".to_string(), Pos::START)),
                        callee: "eq".to_string(),
                        through: None,
                        pos: Pos::START,
                        name_pos: Pos::START,
                        type_args: Vec::new(),
                        args: vec![
                            crate::parser::Arg {
                                name: None,
                                value: Expr::Name {
                                    name: outer_name.clone(),
                                    pos: Pos::START,
                                },
                                after: false,
                                take: None,
                                mutable: None,
                                given_back: false,
                                keeps: false,
                                written: false,
                                piped: None,
                                spread: None,
                            },
                            crate::parser::Arg {
                                name: None,
                                value: Expr::Name {
                                    name: lname.clone(),
                                    pos: Pos::START,
                                },
                                after: false,
                                take: None,
                                mutable: None,
                                given_back: false,
                                keeps: false,
                                written: false,
                                piped: None,
                                spread: None,
                            },
                        ],
                        end: Pos::START,
                    });
                    self.assume_prop(
                        body,
                        &Prop::Bool {
                            expr: Box::new(eq_expr),
                            held: None,
                        },
                    );
                }
                outer_rename.insert(
                    lname.clone(),
                    Expr::Name {
                        name: outer_name,
                        pos: Pos::START,
                    },
                );
            }
        }
        let renamed_owed = if outer_rename.is_empty() {
            None
        } else {
            Some(subst_prop(owed, &outer_rename))
        };
        let (params, result) = match &renamed_owed {
            Some(Prop::Fn {
                params: rp,
                result: rr,
            }) => (rp.as_slice(), rr.as_ref()),
            _ => (params, result),
        };
        let mut rename = HashMap::new();
        for (i, ((lname, lpos), expected_p)) in l.params.iter().zip(params).enumerate() {
            let expected_prop = expected_p.prop.as_ref().map(|p| subst_prop(p, &rename));
            // If the lambda wrote a type for this parameter, check it matches.
            if let Some(Some(written_ty)) = l.types.get(i) {
                if let Some(ep) = &expected_prop {
                    if let Some(gp) = self.defs.prop_of(written_ty, body.scope, &[]) {
                        if !props_eq(&gp, ep) {
                            self.errors.push(Error::new(
                                *lpos,
                                format!(
                                    "parameter `{lname}` has statement `{}`, expected `{}`",
                                    written_prop(&gp, self.defs),
                                    written_prop(ep, self.defs)
                                ),
                            ));
                        }
                    } else {
                        self.errors.push(Error::new(
                            *lpos,
                            format!(
                                "parameter `{lname}` must be a proof of `{}`",
                                written_prop(ep, self.defs)
                            ),
                        ));
                    }
                } else {
                    let mut errs = Vec::new();
                    let resolved = self.defs.resolve(written_ty, body.scope, &mut errs);
                    self.errors.extend(errs);
                    if !resolved.unknown() && !expected_p.ty.unknown() && resolved != expected_p.ty
                    {
                        self.errors.push(Error::new(
                            *lpos,
                            format!(
                                "parameter `{lname}` has type {}, expected {}",
                                self.defs.describe(&resolved, body.scope),
                                self.defs.describe(&expected_p.ty, body.scope)
                            ),
                        ));
                    }
                }
            }
            body.names.push((lname.clone(), expected_p.ty.clone()));
            if let Some(ep) = expected_prop {
                let ep = self.evaluate_prop(body, &ep);
                self.assume_prop(body, &ep);
                if let Prop::Bool { held: Some(h), .. } = &ep {
                    body.proofs.push((lname.clone(), h.clone()));
                }
                body.push_prop(lname.clone(), ep);
            }
            if let Some(ename) = &expected_p.name {
                rename.insert(
                    ename.clone(),
                    Expr::Name {
                        name: lname.clone(),
                        pos: *lpos,
                    },
                );
            }
        }
        let expected_res = subst_prop(result, &rename);
        if let Some(written_res) = &l.result {
            match self.defs.prop_of(written_res, body.scope, &[]) {
                Some(gp) if props_eq(&gp, &expected_res) => {}
                Some(gp) => {
                    self.errors.push(Error::new(
                        written_res.pos,
                        format!(
                            "this proves `{}`, not `{}`",
                            written_prop(&gp, self.defs),
                            written_prop(&expected_res, self.defs)
                        ),
                    ));
                }
                None => {
                    self.errors.push(Error::new(
                        written_res.pos,
                        format!(
                            "expected statement `{}`",
                            written_prop(&expected_res, self.defs)
                        ),
                    ));
                }
            }
        }
        body.lambdas += 1;
        self.check_proof_stmts(body, &l.body, &expected_res);
        body.lambdas -= 1;
        body.truncate_names(names_mark);
        body.props.truncate(props_mark);
        body.proofs.truncate(proofs_mark);
        body.facts.reset(&facts_mark);
        Some(owed.clone())
    }

    /// Checks a block of statements in a proof context against `owed`.
    pub(super) fn check_proof_stmts(&mut self, body: &mut Body<'a>, stmts: &[Stmt], owed: &Prop) {
        let names_mark = body.names.len();
        let props_mark = body.props.len();
        let proofs_mark = body.proofs.len();
        let facts_mark = body.facts.mark();
        let Some((last, init)) = stmts.split_last() else {
            self.errors.push(Error::new(
                Pos::START,
                format!("expected a proof of `{}`", written_prop(owed, self.defs)),
            ));
            return;
        };
        for stmt in init {
            self.check_proof_step_stmt(body, stmt);
        }
        match last {
            Stmt::Expr(e) => {
                self.check_proof_expr(body, e, owed);
            }
            _ => {
                self.errors.push(Error::new(
                    Pos::START,
                    format!("expected a proof of `{}`", written_prop(owed, self.defs)),
                ));
            }
        }
        body.truncate_names(names_mark);
        body.props.truncate(props_mark);
        body.proofs.truncate(proofs_mark);
        body.facts.reset(&facts_mark);
    }

    /// Checks a non-final statement inside a proof block (e.g. a proof call,
    /// a binding of a proof, or destructuring a proof tuple).
    fn check_proof_step_stmt(&mut self, body: &mut Body<'a>, stmt: &Stmt) {
        match stmt {
            Stmt::Define {
                name,
                ty,
                var: false,
                value,
                pos,
                ..
            } => {
                let errors_before = self.errors.len();
                let prop = if let Some(t) = ty
                    && let Some(owed) = self.defs.prop_of(t, body.scope, &[])
                {
                    self.check_proof_expr(body, value, &owed)
                } else {
                    self.infer_proof_expr(body, value)
                };
                if let Some(p) = prop {
                    let p = self.evaluate_prop(body, &p);
                    self.assume_prop(body, &p);
                    if let Prop::Bool { held: Some(h), .. } = &p {
                        body.proofs.push((name.clone(), h.clone()));
                    }
                    body.names.push((name.clone(), Ty::Proof));
                    body.push_prop(name.clone(), p);
                } else if self.errors.len() == errors_before {
                    self.errors.push(Error::new(
                        *pos,
                        "a proof block only holds proofs, as a proof is erased",
                    ));
                }
            }
            Stmt::Define { var: true, pos, .. } => {
                self.errors.push(Error::new(
                    *pos,
                    "a proof cannot define a `mut`, as a proof is erased",
                ));
            }
            Stmt::Destructure { pattern, value, .. } => {
                let errors_before = self.errors.len();
                if let Some(p) = self.infer_proof_expr(body, value) {
                    self.bind_proof_pattern(body, pattern, &p);
                } else if self.errors.len() == errors_before {
                    self.errors.push(Error::new(
                        pattern.pos(),
                        "a proof block only destructures proofs, as a proof is erased",
                    ));
                }
            }
            Stmt::Assign { pos, .. } => {
                self.errors.push(Error::new(
                    *pos,
                    "a proof cannot assign a `mut`, as a proof is erased",
                ));
            }
            Stmt::Expr(Expr::Return { pos, .. }) => {
                self.errors.push(Error::new(
                    *pos,
                    "a proof cannot `return` a value, as a proof is erased",
                ));
            }
            Stmt::Expr(Expr::Break { pos }) => {
                self.errors.push(Error::new(
                    *pos,
                    "a proof cannot `break`, as a proof is erased",
                ));
            }
            Stmt::Expr(e) => {
                let errors_before = self.errors.len();
                if self.infer_proof_expr(body, e).is_none() && self.errors.len() == errors_before {
                    self.errors.push(Error::new(
                        e.pos(),
                        "this is not a proof, and a proof block cannot run code that reaches the executable",
                    ));
                }
            }
        }
    }

    /// Binds names in `pattern` to the corresponding parts of `prop`.
    pub(super) fn bind_proof_pattern(
        &mut self,
        body: &mut Body<'a>,
        pattern: &Pattern,
        prop: &Prop,
    ) {
        match (pattern, prop) {
            (Pattern::Bind { name, .. }, _) if name == "_" => {}
            (Pattern::Bind { name, .. }, p) => {
                let p = self.evaluate_prop(body, p);
                self.assume_prop(body, &p);
                if let Prop::Bool { held: Some(h), .. } = &p {
                    body.proofs.push((name.clone(), h.clone()));
                }
                body.names.push((name.clone(), Ty::Proof));
                body.push_prop(name.clone(), p);
            }
            (Pattern::Tuple { items, .. }, Prop::Tuple(props)) if items.len() == props.len() => {
                for (pat, pr) in items.iter().zip(props) {
                    self.bind_proof_pattern(body, pat, pr);
                }
            }
            _ => {}
        }
    }

    /// Records proof facts for names already bound by `body.define(binds)` in
    /// a `Stmt::Destructure`.
    pub(super) fn bind_proof_pattern_facts(
        &mut self,
        body: &mut Body<'a>,
        pattern: &Pattern,
        prop: &Prop,
    ) {
        match (pattern, prop) {
            (Pattern::Bind { name, .. }, _) if name == "_" => {}
            (Pattern::Bind { name, .. }, p) => {
                let p = self.evaluate_prop(body, p);
                self.assume_prop(body, &p);
                if let Prop::Bool { held: Some(h), .. } = &p {
                    body.proofs.push((name.clone(), h.clone()));
                }
                body.push_prop(name.clone(), p);
            }
            (Pattern::Tuple { items, .. }, Prop::Tuple(props)) if items.len() == props.len() => {
                for (pat, pr) in items.iter().zip(props) {
                    self.bind_proof_pattern_facts(body, pat, pr);
                }
            }
            _ => {}
        }
    }

    /// The `Ty` corresponding to a `Prop`.
    pub(super) fn prop_ty(&self, prop: &Prop) -> Ty {
        match prop {
            Prop::Bool { .. } => Ty::Proof,
            Prop::Tuple(items) => Ty::Tuple(items.iter().map(|p| self.prop_ty(p)).collect()),
            Prop::Enum { def, .. } => Ty::Enum(
                *def,
                vec![Ty::Proof; self.defs.file.enums[*def].generics.len()],
            ),
            Prop::Fn { params, result } => {
                let mut items: Vec<Ty> = params.iter().map(|p| p.ty.clone()).collect();
                items.push(self.prop_ty(result));
                Ty::Fn(items)
            }
        }
    }

    /// Checks compound proof arguments of a function call (parameters whose
    /// type is a tuple of proofs, proof enum, `Never`, or proof function),
    /// with the call's value arguments substituted in.
    pub(super) fn check_compound_proof_args(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        callee: &Function,
        sig: &Signature,
    ) {
        let has_compound = callee
            .params
            .iter()
            .enumerate()
            .any(|(i, p)| p.ty.statement.is_none() && self.defs.is_proof_ty(&sig.params[i].1));
        if !has_compound {
            return;
        }
        let Some(order) = params_of(&sig.params, sig.by_position(), &call.args) else {
            return;
        };
        let mut map = HashMap::new();
        for (arg, place) in call.args.iter().zip(&order) {
            let i = *place;
            if !self.defs.is_proof_ty(&sig.params[i].1) {
                map.insert(callee.params[i].name.clone(), arg.value.clone());
            }
        }
        for (arg, place) in call.args.iter().zip(&order) {
            let i = *place;
            if callee.params[i].ty.statement.is_some() {
                continue;
            }
            let Some(raw) = self.defs.prop_of(&callee.params[i].ty, &sig.scope, &[]) else {
                continue;
            };
            let expected = subst_prop(&raw, &map);
            self.check_proof_expr(body, &arg.value, &expected);
        }
    }

    /// Checks compound proof fields of a struct construction (such as
    /// `ordered` in `Sorted`), with the data field arguments substituted in.
    pub(super) fn check_struct_proof_fields(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        s: usize,
        sol: &[Option<Ty>],
    ) {
        let def = &self.defs.file.structs[s];
        let mut map = HashMap::new();
        for arg in call.field_args() {
            if let Some((name, _)) = &arg.name
                && let Some(i) = def.fields.iter().position(|f| &f.name == name)
                && !self.defs.is_proof_ty(&self.defs.fields[s][i])
            {
                map.insert(name.clone(), arg.value.clone());
            }
        }
        if let Some(base) = call.base() {
            for (i, field) in def.fields.iter().enumerate() {
                if !self.defs.is_proof_ty(&self.defs.fields[s][i]) && !map.contains_key(&field.name)
                {
                    map.insert(
                        field.name.clone(),
                        Expr::Field {
                            of: Box::new(base.value.clone()),
                            name: field.name.clone(),
                            pos: base.value.pos(),
                        },
                    );
                }
            }
        }
        let mut padded = sol.to_vec();
        padded.resize(self.defs.struct_scopes[s].names.len(), None);
        for arg in call.field_args() {
            if let Some((name, _)) = &arg.name
                && let Some(i) = def.fields.iter().position(|f| &f.name == name)
                && def.fields[i].ty.statement.is_none()
                && let Some(raw) =
                    self.defs
                        .prop_of(&def.fields[i].ty, &self.defs.struct_scopes[s], &[])
            {
                let expected = subst_prop_ty(&subst_prop(&raw, &map), &padded);
                self.check_proof_expr(body, &arg.value, &expected);
            }
        }
    }

    /// Checks well-formedness of compound proof fields on struct `s` (such as
    /// `Sorted.ordered`), with all struct fields in scope.
    pub(super) fn check_struct_compound_proof_defs(&mut self, s: usize) {
        let defs = self.defs;
        let def = &defs.file.structs[s];
        let scope = &defs.struct_scopes[s];
        let has_compound = def
            .fields
            .iter()
            .enumerate()
            .any(|(i, f)| f.ty.statement.is_none() && defs.is_proof_ty(&defs.fields[s][i]));
        if !has_compound {
            return;
        }
        let mut body = Body {
            f: None,
            default: None,
            scope,
            listed: vec![Effect::Named("Alloc".to_string())],
            extra: Vec::new(),
            unknown_effect: false,
            missing: Vec::new(),
            missing_at: Vec::new(),
            used: Vec::new(),
            names: def
                .fields
                .iter()
                .zip(&defs.fields[s])
                .map(|(f, t)| (f.name.clone(), t.clone()))
                .collect(),
            params: def.fields.len(),
            vars: Vec::new(),
            numbers: Numbers::Off,
            decided: HashMap::new(),
            facts: proof::Facts::default(),
            tails: Vec::new(),
            gives: Ty::Nothing,
            contract: true,
            loops: 0,
            outer_loops: 0,
            returns: Ty::Nothing,
            returned: None,
            lambdas: 0,
            kept: 0,
            proofs: Vec::new(),
            call_proofs: HashMap::new(),
            props: Vec::new(),
            expr_props: HashMap::new(),
            parts: Vec::new(),
            has_hole: false,
            skip_proofs: false,
            comptime_names: Vec::new(),
            const_ints: Vec::new(),
            comptime_known: Set::default(),
            in_code: 0,
            is_code_fn: false,
            owner: None,
        };
        for (i, field) in def.fields.iter().enumerate() {
            if field.ty.statement.is_none()
                && defs.is_proof_ty(&defs.fields[s][i])
                && let Some(prop) = defs.prop_of(&field.ty, scope, &[])
            {
                self.check_prop_well_formed(&mut body, &prop);
            }
        }
    }

    /// Checks a `match` on a proof enum (`P or Q` or `Never`) in a proof
    /// context (or inside a normal function when it gives a proof).
    pub(super) fn check_proof_match(
        &mut self,
        body: &mut Body<'a>,
        m: &Match,
        owed: Option<&Prop>,
    ) -> Option<Prop> {
        let of_prop = self.infer_proof_expr(body, &m.of)?;
        let Prop::Enum { def, cases } = of_prop else {
            self.errors.push(
                Error::new(
                    m.of.pos(),
                    "this is a proof, which is erased, so no `match` or `if` picks a value by it",
                )
                .with_fix("test the statement with `check`, which gives the proof where it holds"),
            );
            return None;
        };
        let mut covered = vec![false; cases.len()];
        let mut inferred: Option<Prop> = owed.cloned();
        for arm in &m.arms {
            let names_mark = body.names.len();
            let props_mark = body.props.len();
            let proofs_mark = body.proofs.len();
            let facts_mark = body.facts.mark();
            match &arm.pattern {
                Pattern::Case {
                    name, pos, inner, ..
                } => {
                    let Some(ci) = cases.iter().position(|(n, _)| n == name) else {
                        let ename = written_name(&self.defs.file.enums[def].name);
                        self.errors.push(Error::new(
                            *pos,
                            format!("`{ename}` has no case named `{name}`"),
                        ));
                        continue;
                    };
                    covered[ci] = true;
                    if let Some(payload_pat) = inner {
                        self.bind_proof_pattern(body, payload_pat, &cases[ci].1);
                    } else {
                        self.assume_prop(body, &cases[ci].1);
                    }
                }
                Pattern::Bind { .. } => {
                    covered.fill(true);
                }
                _ => {
                    self.errors.push(Error::new(
                        arm.pattern.pos(),
                        "a `match` on a proof enum matches its cases",
                    ));
                }
            }
            // Check arm body: no runtime effects, no `mut` assignments, no
            // runtime return/break/continue.
            for s in statements(&arm.body) {
                match s {
                    Stmt::Assign { pos, .. } => {
                        self.errors.push(Error::new(
                            *pos,
                            "a `match` on a proof cannot assign a `mut`, as a proof is erased",
                        ));
                    }
                    Stmt::Expr(Expr::Return { pos, .. }) => {
                        self.errors.push(Error::new(
                            *pos,
                            "a `match` on a proof cannot `return` a value, as a proof is erased",
                        ));
                    }
                    Stmt::Expr(Expr::Break { pos }) => {
                        self.errors.push(Error::new(
                            *pos,
                            "a `match` on a proof cannot `break`, as a proof is erased",
                        ));
                    }
                    _ => {}
                }
            }
            if let Some(target) = &inferred {
                self.check_proof_stmts(body, &arm.body, target);
            } else if let Some((last, init)) = arm.body.split_last() {
                for s in init {
                    self.check_proof_step_stmt(body, s);
                }
                match last {
                    Stmt::Expr(last) => {
                        if let Some(p) = self.infer_proof_expr(body, last) {
                            inferred = Some(p);
                        } else {
                            self.errors.push(Error::new(
                                last.pos(),
                                "a `match` on a proof gives a proof and no value that reaches the executable",
                            ));
                        }
                    }
                    _ => {
                        self.check_proof_step_stmt(body, last);
                    }
                }
            } else {
                self.errors.push(Error::new(
                    arm.end,
                    "a `match` on a proof gives a proof and no value that reaches the executable",
                ));
            }
            body.truncate_names(names_mark);
            body.props.truncate(props_mark);
            body.proofs.truncate(proofs_mark);
            body.facts.reset(&facts_mark);
        }
        let missing: Vec<&str> = cases
            .iter()
            .zip(&covered)
            .filter(|(_, cov)| !**cov)
            .map(|((n, _), _)| n.as_str())
            .collect();
        if !missing.is_empty() {
            let ename = written_name(&self.defs.file.enums[def].name);
            self.errors.push(Error::new(
                m.pos,
                format!(
                    "this `match` on `{ename}` does not cover {}",
                    missing
                        .iter()
                        .map(|n| format!("`.{n}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        if let Some(res) = &inferred {
            self.assume_prop(body, res);
            body.expr_props.insert(addr(m), res.clone());
        }
        inferred
    }
}
