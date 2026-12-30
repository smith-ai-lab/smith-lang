//! Checks `match` expressions, patterns, exhaustiveness, and unreachable
//! patterns.

use super::*;

/// The return type that `try` in `body` produces on `.stop`: for a function
/// whose `mut` parameters lowered its signature to `(Mut..., OwnResult)`, this
/// is `OwnResult` (or `()` if it gives nothing besides its `mut` parameters);
/// otherwise it is `body.returns`.
pub(super) fn try_return_ty(body: &Body<'_>) -> Ty {
    if body.lambdas == 0
        && let Some(f) = body.f
        && f.params.iter().any(|p| p.mutable)
    {
        if crate::parser::own_result(f).is_some()
            && let Ty::Tuple(items) = &body.returns
            && let Some(own) = items.last()
        {
            return own.clone();
        }
        return Ty::Nothing;
    }
    body.returns.clone()
}

/// If `lhs` of `??` is a direct prelude `Try` case literal (`.some`, `.none`,
/// `.ok`, `.err`, `.go`, `.stop`, unqualified or qualified with `Option`,
/// `Result`, or `Flow`), returns its case name and whether its `Go` type `T`
/// must be inferred from the right-hand side when no outer type is expected.
fn fallback_lhs_kind(lhs: &Expr) -> Option<(&str, bool)> {
    let name = match lhs {
        Expr::Case { name, .. } => name.as_str(),
        Expr::Field { of, name, .. }
            if matches!(
                of.as_ref(),
                Expr::Name { name, .. } if matches!(name.as_str(), "Option" | "Result" | "Flow")
            ) =>
        {
            name.as_str()
        }
        Expr::Call(c)
            if matches!(
                c.qualifier.as_ref().map(|(q, _)| q.as_str()),
                Some("Option" | "Result" | "Flow")
            ) =>
        {
            c.callee.as_str()
        }
        _ => return None,
    };
    match name {
        "some" | "ok" | "go" => Some((name, false)),
        "none" | "err" | "stop" => Some((name, true)),
        _ => None,
    }
}

/// Every enum named in a pattern, as in `b.T.case` or `T.case`.
pub(super) fn pattern_types_in(pattern: &Pattern, out: &mut dyn FnMut(&str, Pos)) {
    match pattern {
        Pattern::Case {
            qualifier, inner, ..
        } => {
            if let Some((q, pos)) = qualifier.as_deref() {
                out(q, *pos);
            }
            if let Some(inner) = inner {
                pattern_types_in(inner, out);
            }
        }
        Pattern::Tuple { items, .. } | Pattern::List { items, .. } => {
            for item in items {
                pattern_types_in(item, out);
            }
        }
        Pattern::Bind { .. }
        | Pattern::Number { .. }
        | Pattern::Text { .. }
        | Pattern::Code { .. } => {}
    }
}

/// Each bare name in a pattern, with where it is, from left to right.
pub(super) fn pattern_names(pattern: &Pattern) -> Vec<(&str, Pos)> {
    match pattern {
        Pattern::Bind { name, pos, .. } => vec![(name.as_str(), *pos)],
        Pattern::Case { inner, .. } => inner.as_deref().map_or(Vec::new(), pattern_names),
        Pattern::Tuple { items, .. } | Pattern::List { items, .. } => {
            items.iter().flat_map(pattern_names).collect()
        }
        Pattern::Code { body, .. } => code::pattern_run_names(body),
        Pattern::Number { .. } | Pattern::Text { .. } => Vec::new(),
    }
}

/// A pattern once checked: `Any` matches every value, as a bare name does,
/// `Case` matches one case of an enum, by its place, and what it holds if a
/// pattern for it is given, and `Tuple` matches a tuple whose elements its
/// patterns match.
///
/// `Int` matches the whole number equal to it, and `Text` the text equal to
/// it, and `List` a list of as many elements as it has patterns, whose
/// elements they match.
pub(super) enum Pat {
    Any,
    Case(usize, Option<Box<Pat>>),
    Tuple(Vec<Pat>),
    List(Vec<Pat>),
    Int(i128),
    Text(Vec<u8>),
    Code,
}

const ANY: Pat = Pat::Any;

/// Rows of patterns, one column for each value matched at once.
type Rows<'p> = Vec<Vec<&'p Pat>>;

/// The rows whose first pattern matches case `k`, with that pattern
/// replaced by the one for what the case holds, if it `holds` something. A
/// pattern that matches anything matches what it holds with anything too.
fn specialize<'p>(rows: &[Vec<&'p Pat>], k: usize, holds: bool) -> Rows<'p> {
    (rows.iter())
        .filter_map(|r| {
            let inner = match r[0] {
                Pat::Any => &ANY,
                Pat::Case(j, inner) if *j == k => inner.as_deref().unwrap_or(&ANY),
                Pat::Case(..)
                | Pat::Tuple(_)
                | Pat::List(_)
                | Pat::Int(_)
                | Pat::Text(_)
                | Pat::Code => {
                    return None;
                }
            };
            let mut row = if holds { vec![inner] } else { Vec::new() };
            row.extend(&r[1..]);
            Some(row)
        })
        .collect()
}

/// The rows with their first pattern, which matches a tuple of `n`,
/// replaced by a pattern for each of its elements.
fn spread<'p>(rows: &[Vec<&'p Pat>], n: usize) -> Rows<'p> {
    (rows.iter())
        .map(|r| {
            let mut row: Vec<&Pat> = match r[0] {
                Pat::Tuple(items) => items.iter().collect(),
                _ => vec![&ANY; n],
            };
            row.extend(&r[1..]);
            row
        })
        .collect()
}

/// The rows whose first pattern matches a list of `n` elements, with that
/// pattern replaced by a pattern for each element. A pattern that matches
/// anything matches each element with anything too.
fn elements<'p>(rows: &[Vec<&'p Pat>], n: usize) -> Rows<'p> {
    (rows.iter())
        .filter_map(|r| {
            let mut row: Vec<&Pat> = match r[0] {
                Pat::Any => vec![&ANY; n],
                Pat::List(items) if items.len() == n => items.iter().collect(),
                _ => return None,
            };
            row.extend(&r[1..]);
            Some(row)
        })
        .collect()
}

/// Whether some row's first pattern names a case.
fn names_a_case(rows: &[Vec<&Pat>]) -> bool {
    rows.iter().any(|r| matches!(r[0], Pat::Case(..)))
}

/// The values of types `tys` that none of the rows matches, as the
/// patterns that match them are written, one for each type, in the order
/// the enums declare their cases. A value no row matches any part of is a
/// bare name, and a case none of the rows names is one pattern, with a bare
/// name for what it holds.
fn missing_rows(defs: &Defs, rows: &[Vec<&Pat>], tys: &[Ty]) -> Vec<Vec<String>> {
    let Some((ty, rest)) = tys.split_first() else {
        return if rows.is_empty() {
            vec![Vec::new()]
        } else {
            Vec::new()
        };
    };
    let any = |n: usize| vec!["_".to_string(); n];
    match ty {
        Ty::Tuple(_) if rows.is_empty() => vec![any(tys.len())],
        Ty::Tuple(items) => {
            let tys: Vec<Ty> = items.iter().chain(rest).cloned().collect();
            (missing_rows(defs, &spread(rows, items.len()), &tys).into_iter())
                .map(|left| {
                    let (first, after) = left.split_at(items.len());
                    let mut out = vec![format!("({})", first.join(", "))];
                    out.extend_from_slice(after);
                    out
                })
                .collect()
        }
        Ty::Enum(e, args) if rows.is_empty() || names_a_case(rows) => {
            let mut out = Vec::new();
            for (k, case) in defs.file.enums[*e].cases.iter().enumerate() {
                let holds = defs.cases[*e][k].as_ref().map(|t| t.subst(args));
                let tys: Vec<Ty> = holds.iter().chain(rest).cloned().collect();
                let inside = specialize(rows, k, holds.is_some());
                let left = if inside.is_empty() {
                    vec![any(tys.len())]
                } else {
                    missing_rows(defs, &inside, &tys)
                };
                for left in left {
                    let (first, after) = match holds {
                        Some(_) => (format!(".{}({})", case.name, left[0]), &left[1..]),
                        // The cases of `bool` are written as bare names.
                        None if *e == defs.boolean => (case.name.clone(), &left[..]),
                        None => (format!(".{}", case.name), &left[..]),
                    };
                    let mut row = vec![first];
                    row.extend_from_slice(after);
                    out.push(row);
                }
            }
            out
        }
        // No list of literals or code patterns covers every value without `_`.
        Ty::Int(_) | Ty::Flex(_) | Ty::Text | Ty::List(_) => {
            let rows: Rows = (rows.iter())
                .filter(|r| matches!(r[0], Pat::Any))
                .map(|r| r[1..].to_vec())
                .collect();
            (missing_rows(defs, &rows, rest).into_iter())
                .map(|left| {
                    let mut row = vec!["_".to_string()];
                    row.extend(left);
                    row
                })
                .collect()
        }
        _ if rows.iter().any(|r| matches!(r[0], Pat::Code)) => {
            let rows: Rows = (rows.iter())
                .filter(|r| matches!(r[0], Pat::Any))
                .map(|r| r[1..].to_vec())
                .collect();
            (missing_rows(defs, &rows, rest).into_iter())
                .map(|left| {
                    let mut row = vec!["_".to_string()];
                    row.extend(left);
                    row
                })
                .collect()
        }
        _ => {
            let rows: Rows = rows.iter().map(|r| r[1..].to_vec()).collect();
            (missing_rows(defs, &rows, rest).into_iter())
                .map(|left| {
                    let mut row = vec!["_".to_string()];
                    row.extend(left);
                    row
                })
                .collect()
        }
    }
}

/// The values of type `ty` that none of the patterns matches, as the
/// patterns that match them are written.
fn missing(defs: &Defs, patterns: &[&Pat], ty: &Ty) -> Vec<String> {
    let rows: Rows = patterns.iter().map(|p| vec![*p]).collect();
    (missing_rows(defs, &rows, std::slice::from_ref(ty)).into_iter())
        .map(|mut left| left.remove(0))
        .collect()
}

/// Whether `row` matches some values of types `tys` that none of `rows`
/// matches.
fn useful_row(defs: &Defs, rows: &[Vec<&Pat>], row: &[&Pat], tys: &[Ty]) -> bool {
    let Some((ty, rest)) = tys.split_first() else {
        return rows.is_empty();
    };
    match (row[0], ty) {
        (_, Ty::Tuple(items)) => {
            let tys: Vec<Ty> = items.iter().chain(rest).cloned().collect();
            let rows = spread(rows, items.len());
            let row = spread(&[row.to_vec()], items.len()).remove(0);
            useful_row(defs, &rows, &row, &tys)
        }
        (Pat::Case(k, _), Ty::Enum(e, args)) => {
            let holds = defs.cases[*e][*k].as_ref().map(|t| t.subst(args));
            let tys: Vec<Ty> = holds.iter().chain(rest).cloned().collect();
            let rows = specialize(rows, *k, holds.is_some());
            let row = specialize(&[row.to_vec()], *k, holds.is_some()).remove(0);
            useful_row(defs, &rows, &row, &tys)
        }
        (Pat::Any, Ty::Enum(e, args)) if names_a_case(rows) => (0..defs.file.enums[*e].cases.len())
            .any(|k| {
                let holds = defs.cases[*e][k].as_ref().map(|t| t.subst(args));
                let tys: Vec<Ty> = holds.iter().chain(rest).cloned().collect();
                let rows = specialize(rows, k, holds.is_some());
                let row = specialize(&[row.to_vec()], k, holds.is_some()).remove(0);
                useful_row(defs, &rows, &row, &tys)
            }),
        (Pat::List(items), Ty::List(of)) => {
            let n = items.len();
            let tys: Vec<Ty> = (0..n)
                .map(|_| of[0].clone())
                .chain(rest.iter().cloned())
                .collect();
            let rows = elements(rows, n);
            let row = elements(&[row.to_vec()], n).remove(0);
            useful_row(defs, &rows, &row, &tys)
        }
        (_, Ty::Int(_) | Ty::Flex(_) | Ty::Text | Ty::List(_)) => {
            // A literal is matched again by the same literal and by a bare
            // name, and a bare name only by a bare name.
            let same = |p: &Pat| match (row[0], p) {
                (_, Pat::Any) => true,
                (Pat::Int(a), Pat::Int(b)) => a == b,
                (Pat::Text(a), Pat::Text(b)) => a == b,
                _ => false,
            };
            let rows: Rows = (rows.iter())
                .filter(|r| same(r[0]))
                .map(|r| r[1..].to_vec())
                .collect();
            useful_row(defs, &rows, &row[1..], rest)
        }
        (Pat::Code, _) => {
            let rows: Rows = (rows.iter())
                .filter(|r| matches!(r[0], Pat::Any))
                .map(|r| r[1..].to_vec())
                .collect();
            useful_row(defs, &rows, &row[1..], rest)
        }
        _ if rows.iter().any(|r| matches!(r[0], Pat::Code)) => {
            let rows: Rows = (rows.iter())
                .filter(|r| matches!(r[0], Pat::Any))
                .map(|r| r[1..].to_vec())
                .collect();
            useful_row(defs, &rows, &row[1..], rest)
        }
        _ => {
            let rows: Rows = rows.iter().map(|r| r[1..].to_vec()).collect();
            useful_row(defs, &rows, &row[1..], rest)
        }
    }
}

/// Whether the pattern matches some value of type `ty` that none of the
/// patterns before it matches.
fn useful(defs: &Defs, before: &[&Pat], pattern: &Pat, ty: &Ty) -> bool {
    let rows: Rows = before.iter().map(|p| vec![*p]).collect();
    useful_row(defs, &rows, &[pattern], std::slice::from_ref(ty))
}

impl<'a> Checker<'a> {
    /// Checks a `match`: the value it takes apart, each pattern against
    /// the value's type, each block, and that the patterns cover every
    /// value once with none that is never reached. Used as an expression,
    /// its blocks give the same type, which it gives.
    pub(super) fn match_expr(&mut self, body: &mut Body<'a>, m: &Match, want: &Want) -> Ty {
        let defs = self.defs;
        if let Expr::Name { name, pos } = &m.of {
            if let Some(prop) = body.lookup_prop(name) {
                if matches!(prop, statements::Prop::Enum { .. }) && matches!(m.form, Form::Match) {
                    // A `match` on a proof enum may use each case's statement
                    // in its arm, and gives no value that reaches the executable.
                    if let Want::Ty(t) = want
                        && !t.unknown()
                        && !defs.is_proof_ty(t)
                        && *t != Ty::Nothing
                    {
                        self.errors.push(Error::new(
                            *pos,
                            format!(
                                "`{name}` is a proof, which is erased, so no `match` picks a value of {} by it",
                                defs.describe(t, body.scope)
                            ),
                        ));
                        return Ty::Unknown;
                    }
                    let res = self.check_proof_match(body, m, None);
                    return match res {
                        Some(p) => self.prop_ty(&p),
                        None => Ty::Nothing,
                    };
                }
                self.errors.push(
                    Error::new(
                        *pos,
                        format!(
                            "`{name}` is a proof, which is erased, so no `match` or `if` picks a value by it"
                        ),
                    )
                    .with_fix("test the statement with `check`, which gives the proof where it holds"),
                );
                return Ty::Unknown;
            }
            if body.proofs.iter().any(|(n, _)| n == name) {
                self.errors.push(
                    Error::new(
                        *pos,
                        format!(
                            "`{name}` is a proof, which is erased, so no `match` or `if` picks a value by it"
                        ),
                    )
                    .with_fix("test the statement with `check`, which gives the proof where it holds"),
                );
                return Ty::Unknown;
            }
        }
        match m.form {
            Form::Match | Form::Try | Form::Fallback => {}
            Form::If { otherwise } => return self.if_expr(body, m, otherwise, want),
            Form::Not | Form::And | Form::Or => return self.logic(body, m),
            Form::Is => return self.is_expr(body, m),
        }
        // What `try` splits is what the function it is written in gives
        // when it leaves.
        let try_ret = try_return_ty(body);
        let split = match m.form {
            Form::Try => {
                let go_want = match want {
                    Want::Ty(t) if !t.unknown() => t.clone(),
                    _ => Ty::Unknown,
                };
                Want::Ty(Ty::Enum(defs.flow, vec![go_want, try_ret.clone()]))
            }
            Form::Match => self.match_scrutinee_want(body, m, want),
            _ => Want::Any,
        };
        let mut fallback_hint = None;
        if matches!(m.form, Form::Try)
            && let Want::Ty(t) = want
            && !t.unknown()
            && let Expr::Call(split_call) = &m.of
            && let Some(arg) = split_call.args.first()
            && matches!(&arg.value, Expr::Call(_))
        {
            fallback_hint = match &try_ret {
                Ty::Enum(e, _) if *e == defs.result => {
                    Some(Ty::Enum(defs.result, vec![t.clone(), Ty::Unknown]))
                }
                Ty::Enum(e, _) if *e == defs.option => Some(Ty::Enum(defs.option, vec![t.clone()])),
                Ty::Enum(e, _) if *e == defs.flow => {
                    Some(Ty::Enum(defs.flow, vec![t.clone(), Ty::Unknown]))
                }
                _ => None,
            };
        }
        if matches!(m.form, Form::Fallback)
            && let Expr::Call(split_call) = &m.of
            && let Some(arg) = split_call.args.first()
            && let Some((case_name, needs_t)) = fallback_lhs_kind(&arg.value)
        {
            let want_ty = match want {
                Want::Ty(t) if !t.unknown() => Some(t.clone()),
                _ => None,
            };
            let t_hint = if let Some(t) = want_ty {
                t
            } else if needs_t {
                self.probe_fallback_rhs_ty(body, &m.arms[1], want)
            } else {
                Ty::Unknown
            };
            fallback_hint = Some(match case_name {
                "some" | "none" => Ty::Enum(defs.option, vec![t_hint]),
                "ok" => Ty::Enum(defs.result, vec![t_hint, Ty::Nothing]),
                "err" => Ty::Enum(defs.result, vec![t_hint, Ty::Unknown]),
                "go" => Ty::Enum(defs.flow, vec![t_hint, Ty::Nothing]),
                "stop" => Ty::Enum(defs.flow, vec![t_hint, Ty::Unknown]),
                _ => unreachable!(),
            });
        }
        let errors = self.errors.len();
        let prev_fallback = std::mem::replace(
            &mut self.in_fallback_split,
            matches!(m.form, Form::Fallback),
        );
        let prev_hint = std::mem::replace(&mut self.fallback_lhs_want, fallback_hint);
        let mut of = self.expr(body, &m.of, &split);
        self.in_fallback_split = prev_fallback;
        self.fallback_lhs_want = prev_hint;
        if defs.is_proof_ty(&of) {
            if matches!(m.form, Form::Match) && matches!(of, Ty::Enum(..)) {
                if let Want::Ty(t) = want
                    && !t.unknown()
                    && !defs.is_proof_ty(t)
                    && *t != Ty::Nothing
                {
                    self.errors.push(Error::new(
                        m.of.pos(),
                        format!(
                            "this is a proof, which is erased, so no `match` picks a value of {} by it",
                            defs.describe(t, body.scope)
                        ),
                    ));
                    return Ty::Unknown;
                }
                let res = self.check_proof_match(body, m, None);
                return match res {
                    Some(p) => self.prop_ty(&p),
                    None => Ty::Nothing,
                };
            }
            self.errors.push(
                Error::new(
                    m.of.pos(),
                    "this is a proof, which is erased, so no `match` or `if` picks a value by it",
                )
                .with_fix("test the statement with `check`, which gives the proof where it holds"),
            );
            return Ty::Unknown;
        }
        // A `try` that is refused still gives what the step holds when it
        // succeeds, so that what a block of it gives is known.
        if matches!(m.form, Form::Try)
            && self.errors.len() > errors
            && of.unknown()
            && let Expr::Call(split) = &m.of
            && let Some(Ty::Enum(_, held)) = self.types.get(&addr(&split.args[0].value))
            && let Some(kept) = held.first()
        {
            of = Ty::Enum(defs.flow, vec![kept.clone(), Ty::Unknown]);
        }
        let whole = self.whole_or_part(body, &m.of);
        let outer = body.names.len();
        let vars = body.vars.len();
        let known = body.facts.mark();
        let blocks: Vec<&[Stmt]> = m.arms.iter().map(|a| a.body.as_slice()).collect();
        let assigned = self.assigned_vars(body, &blocks);
        let (mut paths, mut excluded) = (Vec::new(), false);
        let mut patterns: Vec<Option<Pat>> = Vec::new();
        let mut first: Option<Ty> = None;
        let mut later = Vec::new();
        let mut ends = Vec::new();
        let what = if matches!(m.form, Form::Fallback) {
            "a `??`"
        } else {
            "a `match`"
        };
        let mut block_ok = None;
        for arm in &m.arms {
            let mut binds = Vec::new();
            let pattern = self.pattern(body, &arm.pattern, &of, &mut binds, None);
            if let Some(p) = &pattern
                && !of.unknown()
                && patterns.iter().all(Option::is_some)
            {
                let before: Vec<&Pat> = patterns.iter().flatten().collect();
                if !useful(defs, &before, p, &of) {
                    self.errors.push(Error::new(
                        arm.pattern.pos(),
                        "this pattern is never reached, as the patterns before it match \
                         everything it matches",
                    ));
                }
            }
            patterns.push(pattern);
            body.define(binds);
            self.assume_match_ensures(body, &m.of, &arm.pattern, outer);
            self.assume_ok_fact(body, m, &arm.pattern, &of);
            // What a case holds is a part of the value matched, and so is
            // each element of a tuple or a list.
            if let Some(k) = whole
                && !matches!(arm.pattern, Pattern::Bind { .. })
            {
                body.parts
                    .extend((outer..body.names.len()).map(|at| (at, k)));
            }
            self.arm(
                body,
                outer,
                arm,
                want,
                (&mut first, &mut later, &mut ends),
                what,
            );
            if proof::ends_in_exit(&arm.body) {
                excluded = true;
            } else {
                if m.arms.len() == 1
                    && matches!(m.form, Form::Match)
                    && let Some(Stmt::Expr(tail)) = arm.body.last()
                {
                    block_ok = self.block_ok_formula(body, tail, &known, outer);
                }
                paths.push(self.leave_arm(body, &known, &assigned));
            }
            body.truncate_names(outer);
            body.vars.truncate(vars);
            body.facts.reset(&known);
        }
        self.settle(body, later, &mut first);
        self.join(body, outer, paths, &assigned, excluded);
        if !of.unknown() && patterns.iter().all(Option::is_some) {
            let all: Vec<&Pat> = patterns.iter().flatten().collect();
            let left = missing(defs, &all, &of);
            if left == ["_"] {
                self.errors.push(
                    Error::new(m.pos, "this `match` does not cover the rest of the values")
                        .with_fix("end with a bare name that covers the rest"),
                );
            } else if !left.is_empty() {
                let left: Vec<&str> = left.iter().map(String::as_str).collect();
                let blocks = if left.len() == 1 { "a block" } else { "blocks" };
                let left = names(&left);
                self.errors.push(
                    Error::new(m.pos, format!("this `match` does not cover {left}")).with_fix(
                        format!(
                            "add {blocks} for {left}, or end with a bare name that covers the rest"
                        ),
                    ),
                );
            }
        }
        let res_ty = match want {
            Want::Unused => Ty::Nothing,
            Want::Ty(t) if !t.unknown() => t.clone(),
            _ => first.unwrap_or(Ty::Nothing),
        };
        self.record_ok_match(body, m, &res_ty, block_ok);
        res_ty
    }

    /// Checks `e is p`: evaluates `e`, refuses any variable binding inside `p`,
    /// checks `p` against `e`'s type, checks the synthetic `true`/`false` arms
    /// so their types are recorded for lowering, and gives `bool`.
    fn is_expr(&mut self, body: &mut Body<'a>, m: &Match) -> Ty {
        let defs = self.defs;
        let truth = defs.bool_ty();
        let of = self.expr(body, &m.of, &Want::Any);
        if defs.is_proof_ty(&of) {
            self.errors.push(
                Error::new(
                    m.of.pos(),
                    "this is a proof, which is erased, so no `match` or `if` picks a value by it",
                )
                .with_fix("test the statement with `check`, which gives the proof where it holds"),
            );
            return Ty::Unknown;
        }
        let errors_before = self.errors.len();
        self.check_is_pattern_no_bindings(&m.arms[0].pattern);
        if self.errors.len() > errors_before {
            return truth;
        }
        for arm in &m.arms {
            let mut binds = Vec::new();
            self.pattern(body, &arm.pattern, &of, &mut binds, None);
            for (name, _, _) in binds {
                self.errors.push(
                    Error::new(
                        arm.pattern.pos(),
                        format!("an `is` pattern cannot bind a name (`{name}`)"),
                    )
                    .with_fix("use `_` to ignore the value, or use `match` to bind it"),
                );
            }
            self.block(body, &arm.body, &Want::Ty(truth.clone()));
        }
        truth
    }

    /// Refuses any variable binding inside the pattern of an `is` expression.
    fn check_is_pattern_no_bindings(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Bind { name, pos, var } => {
                if name != "_" || var.is_some() {
                    let at = var.unwrap_or(*pos);
                    self.errors.push(
                        Error::new(at, format!("an `is` pattern cannot bind a name (`{name}`)"))
                            .with_fix("use `_` to ignore the value, or use `match` to bind it"),
                    );
                }
            }
            Pattern::Case { inner, .. } => {
                if let Some(inner) = inner {
                    self.check_is_pattern_no_bindings(inner);
                }
            }
            Pattern::Tuple { items, .. } | Pattern::List { items, .. } => {
                for item in items {
                    self.check_is_pattern_no_bindings(item);
                }
            }
            Pattern::Number { .. } | Pattern::Text { .. } | Pattern::Code { .. } => {}
        }
    }

    /// Probes the type of the right-hand arm of `??` in an isolated checker so
    /// untyped `.none`, `.err(...)`, or `.stop(...)` left-hand sides can infer
    /// their `Go` type without reusing stale pre-LHS facts or mutating `self`
    /// or `body`.
    fn probe_fallback_rhs_ty(&self, body: &Body<'a>, arm: &Arm, want: &Want) -> Ty {
        let mut probe = Checker::new(self.defs, Vec::new());
        probe.probing = true;
        let mut probe_body = Body {
            f: body.f,
            default: body.default.clone(),
            scope: body.scope,
            listed: body.listed.clone(),
            extra: body.extra.clone(),
            unknown_effect: true,
            missing: Vec::new(),
            missing_at: Vec::new(),
            used: Vec::new(),
            names: body.names.clone(),
            params: body.params,
            vars: body.vars.clone(),
            numbers: Numbers::Off,
            decided: body.decided.clone(),
            facts: proof::Facts::default(),
            tails: Vec::new(),
            gives: body.gives.clone(),
            contract: body.contract,
            loops: body.loops,
            outer_loops: body.outer_loops,
            returns: body.returns.clone(),
            returned: None,
            lambdas: body.lambdas,
            kept: body.kept,
            proofs: Vec::new(),
            call_proofs: HashMap::new(),
            props: Vec::new(),
            expr_props: HashMap::new(),
            parts: Vec::new(),
            has_hole: false,
            skip_proofs: true,
            comptime_names: Vec::new(),
            const_ints: Vec::new(),
            comptime_known: Set::default(),
            in_code: body.in_code,
            is_code_fn: body.is_code_fn,
            owner: body.owner,
        };
        let mut first = None;
        let mut later = Vec::new();
        let mut ends = Vec::new();
        let outer = probe_body.names.len();
        probe.arm(
            &mut probe_body,
            outer,
            arm,
            want,
            (&mut first, &mut later, &mut ends),
            "a `??`",
        );
        probe.settle(&mut probe_body, later, &mut first);
        first.unwrap_or(Ty::Unknown)
    }

    /// Infers an expected `Result[T, _]`, `Option[T]`, or `Flow[T, _]` type for
    /// a generic call in a `match` scrutinee (such as `match json.from_json(raw)`),
    /// using the match's expected type, sibling arms, or direct typed uses of the
    /// payload binding inside its arm.
    fn match_scrutinee_want(&mut self, body: &Body<'a>, m: &Match, want: &Want) -> Want {
        if self.probing {
            return Want::Any;
        }
        let Expr::Call(call) = &m.of else {
            return Want::Any;
        };
        if !call.type_args.is_empty() {
            return Want::Any;
        }
        let defs = self.defs;
        let mut family: Option<usize> = None;
        let mut payload_arm: Option<(usize, &str)> = None;
        for (i, arm) in m.arms.iter().enumerate() {
            let Pattern::Case {
                qualifier: None,
                name,
                inner,
                ..
            } = &arm.pattern
            else {
                continue;
            };
            let (kind, is_payload) = match name.as_str() {
                "ok" => (defs.result, true),
                "err" => (defs.result, false),
                "some" => (defs.option, true),
                "none" => (defs.option, false),
                "go" => (defs.flow, true),
                "stop" => (defs.flow, false),
                _ => return Want::Any,
            };
            if let Some(prev) = family {
                if prev != kind {
                    return Want::Any;
                }
            } else {
                family = Some(kind);
            }
            if is_payload
                && payload_arm.is_none()
                && let Some(Pattern::Bind { name: var, .. }) = inner.as_deref()
                && var != "_"
            {
                payload_arm = Some((i, var.as_str()));
            }
        }
        let (Some(enum_id), Some((arm_idx, var))) = (family, payload_arm) else {
            return Want::Any;
        };
        let arm = &m.arms[arm_idx];
        let hint = self
            .infer_var_from_arm_result(body, m, arm_idx, var, want)
            .or_else(|| self.infer_var_from_arm_body(body, &arm.body, var));
        let Some(ty) = hint.filter(|t| !t.unknown() && !matches!(t, Ty::Flex(_))) else {
            return Want::Any;
        };
        if enum_id == defs.option {
            Want::Ty(Ty::Enum(defs.option, vec![ty]))
        } else {
            Want::Ty(Ty::Enum(enum_id, vec![ty, Ty::Unknown]))
        }
    }

    /// Infers the type of payload binding `var` from how arm `arm_idx` produces
    /// the `match` result (or returns from the enclosing function).
    fn infer_var_from_arm_result(
        &self,
        body: &Body<'a>,
        m: &Match,
        arm_idx: usize,
        var: &str,
        want: &Want,
    ) -> Option<Ty> {
        let Some(Stmt::Expr(last)) = m.arms[arm_idx].body.last() else {
            return None;
        };
        let extract = |expr: &Expr, expected: &Ty| -> Option<Ty> {
            if expected.unknown() {
                return None;
            }
            match expr {
                Expr::Name { name, .. } if name == var => Some(expected.clone()),
                Expr::Case {
                    name,
                    payload: Some(inner),
                    ..
                } if matches!(inner.as_ref(), Expr::Name { name: n, .. } if n == var) => {
                    let Ty::Enum(e, args) = expected else {
                        return None;
                    };
                    match name.as_str() {
                        "some" if *e == self.defs.option => args.first().cloned(),
                        "ok" if *e == self.defs.result => args.first().cloned(),
                        "err" if *e == self.defs.result => args.get(1).cloned(),
                        "go" if *e == self.defs.flow => args.first().cloned(),
                        "stop" if *e == self.defs.flow => args.get(1).cloned(),
                        _ => None,
                    }
                }
                _ => None,
            }
        };
        if let Expr::Return {
            value: Some(ret), ..
        } = last
        {
            return extract(ret, &body.returns);
        }
        if let Want::Ty(expected) = want
            && let Some(ty) = extract(last, expected)
        {
            return Some(ty);
        }
        // When the match has no outer expected type (e.g. `x = match ...`),
        // if this arm returns `var` directly, probe a sibling arm that does not
        // depend on `var` (such as `.err(_) { default() }` or `.none { default() }`).
        if matches!(last, Expr::Name { name, .. } if name == var) {
            for (i, other) in m.arms.iter().enumerate() {
                if i == arm_idx {
                    continue;
                }
                if matches!(&other.pattern, Pattern::Case { inner: None, .. })
                    || matches!(
                        &other.pattern,
                        Pattern::Case {
                            inner: Some(inner),
                            ..
                        } if matches!(inner.as_ref(), Pattern::Bind { name, .. } if name == "_")
                    )
                {
                    let probed = self.probe_fallback_rhs_ty(body, other, want);
                    if !probed.unknown() && !matches!(probed, Ty::Flex(_)) {
                        return Some(probed);
                    }
                }
            }
        }
        None
    }

    /// Infers the type of payload binding `var` from a direct typed use inside
    /// `stmts`: a typed binding, an assignment to an existing `mut`, or an
    /// argument to a concrete function or struct constructor.
    fn infer_var_from_arm_body(
        &mut self,
        body: &Body<'a>,
        stmts: &[Stmt],
        var: &str,
    ) -> Option<Ty> {
        for stmt in stmts {
            match stmt {
                Stmt::Define {
                    ty: Some(t),
                    value: Expr::Name { name, .. },
                    ..
                } if name == var => {
                    let before = self.errors.len();
                    let ty = self.ty_in_body(body, t);
                    self.errors.truncate(before);
                    if !ty.unknown() {
                        return Some(ty);
                    }
                }
                Stmt::Define {
                    name: target,
                    ty: None,
                    var: false,
                    value: Expr::Name { name, .. },
                    ..
                } if name == var && body.vars.iter().any(|v| v == target) => {
                    if let Some((_, ty)) = body.names.iter().rfind(|(n, _)| n == target)
                        && !ty.unknown()
                    {
                        return Some(ty.clone());
                    }
                }
                Stmt::Define { value, .. }
                | Stmt::Destructure { value, .. }
                | Stmt::Assign { value, .. }
                | Stmt::Expr(value) => {
                    if let Some(ty) = self.infer_var_from_expr(body, value, var) {
                        return Some(ty);
                    }
                }
            }
        }
        None
    }

    fn infer_var_from_expr(&mut self, body: &Body<'a>, expr: &Expr, var: &str) -> Option<Ty> {
        let mut all = Vec::new();
        walk(expr, &mut all);
        for e in all {
            let Expr::Call(call) = e else {
                continue;
            };
            if call.qualifier.is_some() {
                continue;
            }
            for (idx, arg) in call.args.iter().enumerate() {
                let Expr::Name { name, .. } = &arg.value else {
                    continue;
                };
                if name != var {
                    continue;
                }
                if let Some(f) = self.defs.function(call.name_pos, &call.callee)
                    && self.defs.file.functions[f].generics.is_empty()
                {
                    let func = &self.defs.file.functions[f];
                    let param_idx = match &arg.name {
                        Some((pname, _)) => func.params.iter().position(|p| p.name == *pname),
                        None => Some(idx),
                    };
                    if let Some(pi) = param_idx
                        && let Some((_, ty)) = self.defs.signatures[f].params.get(pi)
                        && !ty.unknown()
                    {
                        return Some(ty.clone());
                    }
                }
                if let Some(s) = self.defs.struct_at(call.name_pos, &call.callee)
                    && self.defs.file.structs[s].generics.is_empty()
                    && let Some((fname, _)) = &arg.name
                {
                    let st = &self.defs.file.structs[s];
                    if let Some(fi) = st.fields.iter().position(|f| f.name == *fname) {
                        let ty = self
                            .defs
                            .quietly(&st.fields[fi].ty, &self.defs.struct_scopes[s]);
                        if !ty.unknown() {
                            return Some(ty);
                        }
                    }
                }
            }
        }
        let _ = body;
        None
    }

    /// Checks a pattern against the type of what it matches, and gives it
    /// as checked, or `None` if it holds a mistake. Each bare name it
    /// defines goes in `binds`, with the type of what it names and whether
    /// it is a `mut`.
    ///
    /// In a `match`, `assigned` is `None` and a bare name always defines a
    /// name. In a binding, a bare name that is already a `mut` is assigned
    /// and goes in `assigned`, and a case is not built yet.
    pub(super) fn pattern(
        &mut self,
        body: &mut Body<'a>,
        pattern: &Pattern,
        ty: &Ty,
        binds: &mut Vec<(String, Ty, bool)>,
        mut assigned: Option<&mut Vec<String>>,
    ) -> Option<Pat> {
        let defs = self.defs;
        let quietly = |checker: &mut Self,
                       body: &mut Body<'a>,
                       binds: &mut Vec<(String, Ty, bool)>,
                       assigned: Option<&mut Vec<String>>,
                       inner: &[&Pattern]| {
            let mut assigned = assigned;
            for inner in inner {
                checker.pattern(body, inner, &Ty::Unknown, binds, assigned.as_deref_mut());
            }
            None
        };
        match pattern {
            Pattern::Bind { name, pos, var } => {
                if name == "_" && var.is_none() {
                    return Some(Pat::Any);
                }
                let defined = body.names.iter().position(|(n, _)| n == name);
                let in_pattern = binds.iter().any(|(n, ..)| n == name);
                let is_var = body.vars.contains(name);
                match (defined, &mut assigned) {
                    (Some(at), Some(assigned)) if var.is_none() && !in_pattern => {
                        if !is_var {
                            self.errors.push(not_a_var(body, name, *pos, at));
                            return None;
                        }
                        if assigned.contains(name) {
                            self.errors.push(Error::new(
                                *pos,
                                format!("this pattern names `{name}` twice"),
                            ));
                            return None;
                        }
                        assigned.push(name.clone());
                        let holds = &body.names[at].1;
                        if !agrees(holds, ty) {
                            self.errors.push(Error::new(
                                *pos,
                                format!(
                                    "`{name}` is a `mut` that holds {}, and this pattern gives \
                                     it {}",
                                    defs.describe(holds, body.scope),
                                    defs.describe(ty, body.scope)
                                ),
                            ));
                            return None;
                        }
                        Some(Pat::Any)
                    }
                    _ if defined.is_some() || in_pattern => {
                        // The name stands for what it matches all the same, as
                        // not known, so that nothing it explains is reported.
                        self.errors.push(self.defined_twice(body, name, *pos));
                        binds.push((name.clone(), Ty::Unknown, var.is_some()));
                        None
                    }
                    _ => {
                        binds.push((name.clone(), ty.clone(), var.is_some()));
                        Some(Pat::Any)
                    }
                }
            }
            Pattern::Tuple { pos, items } => {
                let inner: Vec<&Pattern> = items.iter().collect();
                let of = match ty {
                    Ty::Tuple(of) if of.len() == items.len() => of,
                    Ty::Unknown => return quietly(self, body, binds, assigned, &inner),
                    other => {
                        self.errors.push(Error::new(
                            *pos,
                            format!(
                                "this pattern takes apart a tuple of {}, and it matches {}",
                                items.len(),
                                defs.describe(other, body.scope)
                            ),
                        ));
                        return quietly(self, body, binds, assigned, &inner);
                    }
                };
                let mut out = Some(Vec::new());
                for (item, t) in items.iter().zip(of) {
                    let item = self.pattern(body, item, t, binds, assigned.as_deref_mut());
                    out = out.zip(item).map(|(mut out, item)| {
                        out.push(item);
                        out
                    });
                }
                out.map(Pat::Tuple)
            }
            Pattern::List { pos, items } => {
                let inner: Vec<&Pattern> = items.iter().collect();
                if assigned.is_some() {
                    self.errors
                        .push(Error::unsupported(*pos, "a list in a binding's pattern"));
                    return quietly(self, body, binds, assigned, &inner);
                }
                let element = match ty {
                    Ty::List(of) => &of[0],
                    Ty::Unknown => return quietly(self, body, binds, assigned, &inner),
                    other => {
                        self.errors.push(Error::new(
                            *pos,
                            format!(
                                "this pattern takes apart a list, and it matches {}",
                                defs.describe(other, body.scope)
                            ),
                        ));
                        return quietly(self, body, binds, assigned, &inner);
                    }
                };
                let mut out = Some(Vec::new());
                for part in items {
                    let before = binds.len();
                    let item = self.pattern(body, part, element, binds, None);
                    // A name holds a copy of its element, as the list keeps
                    // the element.
                    for (name, ty, _) in &binds[before..] {
                        if name != "_"
                            && *ty != Ty::Unknown
                            && !ownership::copies(defs, body.scope, ty)
                        {
                            self.errors.push(Error::new(
                                part.pos(),
                                format!(
                                    "`{name}` would hold {}, which a list keeps and cannot copy",
                                    defs.describe(ty, body.scope)
                                ),
                            ));
                        }
                    }
                    out = out.zip(item).map(|(mut out, item)| {
                        out.push(item);
                        out
                    });
                }
                out.map(Pat::List)
            }
            Pattern::Number {
                text,
                magnitude,
                negative,
                pos,
            } => {
                if assigned.is_some() {
                    self.errors
                        .push(Error::unsupported(*pos, "a literal in a binding's pattern"));
                    return None;
                }
                let literal = Expr::Number {
                    text: text.clone(),
                    magnitude: *magnitude,
                    negative: *negative,
                    pos: *pos,
                };
                match ty {
                    Ty::Unknown => None,
                    Ty::Int(_) | Ty::Flex(_) => {
                        let errors = self.errors.len();
                        self.number(
                            body,
                            &literal,
                            *magnitude,
                            *negative,
                            *pos,
                            &Want::Ty(ty.clone()),
                        );
                        if self.errors.len() > errors {
                            return None;
                        }
                        let value = i128::try_from(*magnitude).ok()?;
                        Some(Pat::Int(if *negative { -value } else { value }))
                    }
                    other => {
                        self.errors.push(Error::new(
                            *pos,
                            format!(
                                "this is a number, and this matches {}",
                                defs.describe(other, body.scope)
                            ),
                        ));
                        None
                    }
                }
            }
            Pattern::Text { text, pos } => {
                if assigned.is_some() {
                    self.errors
                        .push(Error::unsupported(*pos, "a literal in a binding's pattern"));
                    return None;
                }
                match ty {
                    Ty::Unknown => None,
                    Ty::Text => Some(Pat::Text(text.clone())),
                    other => {
                        self.errors.push(Error::new(
                            *pos,
                            format!(
                                "this is a text, and this matches {}",
                                defs.describe(other, body.scope)
                            ),
                        ));
                        None
                    }
                }
            }
            Pattern::Code {
                pos,
                body: pat_body,
            } => {
                if !body.is_code_fn {
                    self.errors.push(Error::new(
                        *pos,
                        "`code { ... }` patterns can only be used inside a function over code",
                    ));
                    return None;
                }
                if assigned.is_some() {
                    self.errors.push(Error::unsupported(
                        *pos,
                        "a `code` pattern in a binding's pattern",
                    ));
                    return None;
                }
                let Some(inner_ty) = code::code_inner(defs, ty) else {
                    if !ty.unknown() {
                        self.errors.push(Error::new(
                            *pos,
                            format!(
                                "a `code` pattern matches a `Code[...]` value, and this matches {}",
                                defs.describe(ty, body.scope)
                            ),
                        ));
                    }
                    return None;
                };
                let inferred = code::infer_pattern_run_types(defs, pat_body, inner_ty);
                let mut pat_binds: Vec<(String, Ty)> = Vec::new();
                for (name, at) in code::pattern_run_names(pat_body) {
                    let var_inner = inferred.get(name).cloned().unwrap_or(Ty::Unknown);
                    let var_ty = Ty::Enum(defs.code, vec![var_inner]);
                    if body.names.iter().any(|(n, _)| n == name)
                        || binds.iter().any(|(n, _, _)| n == name)
                    {
                        self.errors
                            .push(Error::new(at, format!("`{name}` is already defined")));
                    } else {
                        pat_binds.push((name.to_string(), var_ty.clone()));
                    }
                    binds.push((name.to_string(), var_ty, false));
                }
                // Type-check the pattern body itself against `inner_ty` with
                // the `run(...)` bindings temporarily in scope.
                let mark = body.names.len();
                body.names.extend(pat_binds);
                body.in_code += 1;
                let pat_want = if inner_ty.unknown() {
                    Want::Any
                } else {
                    Want::Ty(inner_ty.clone())
                };
                let pat_end = self.block(body, pat_body, &pat_want);
                body.in_code -= 1;
                body.truncate_names(mark);
                if let End::Value(pat_ty, tail) = pat_end
                    && !pat_ty.unknown()
                    && !inner_ty.unknown()
                    && !(matches!(pat_ty, Ty::Int(_)) && matches!(inner_ty, Ty::Int(_)))
                {
                    self.expect(body, tail, &pat_ty, inner_ty);
                }
                Some(Pat::Code)
            }
            Pattern::Case {
                qualifier,
                name,
                pos,
                inner,
            } => {
                let inner_list: Vec<&Pattern> = inner.as_deref().into_iter().collect();
                if assigned.is_some() {
                    self.errors
                        .push(Error::unsupported(*pos, "a case in a binding's pattern"));
                    return quietly(self, body, binds, assigned, &inner_list);
                }
                let expected = if let Some((q_name, q_pos)) = qualifier.as_deref() {
                    if q_name.contains('@') && defs.refused_qualified.contains(q_pos) {
                        return quietly(self, body, binds, assigned, &inner_list);
                    }
                    if !q_name.contains('@')
                        && let Some((module, _)) = q_name.split_once('.')
                    {
                        self.errors.push(
                            Error::new(*q_pos, format!("`{module}` is not an imported module"))
                                .with_fix(
                                    "to write a name after a module, import the module with `use`",
                                ),
                        );
                        return quietly(self, body, binds, assigned, &inner_list);
                    }
                    let Some((qe, q_args)) = defs.enum_with_args_at(*q_pos, q_name) else {
                        let shown = written_name(q_name);
                        self.errors.push(
                            if matches!(defs.type_at(*q_pos, q_name), Some(Item::Struct(_)))
                                || defs.trait_at(*q_pos, q_name).is_some()
                                || defs.function(*q_pos, q_name).is_some()
                            {
                                Error::new(*q_pos, format!("`{shown}` is not an enum"))
                            } else {
                                Error::new(*q_pos, format!("there is no enum named `{shown}`"))
                            },
                        );
                        return quietly(self, body, binds, assigned, &inner_list);
                    };
                    Some((qe, q_args, *q_pos, q_name))
                } else {
                    None
                };
                let (e, args) = match ty {
                    Ty::Enum(e, args) => (*e, args),
                    Ty::Unknown => return quietly(self, body, binds, assigned, &inner_list),
                    other => {
                        self.errors.push(Error::new(
                            *pos,
                            format!(
                                "`.{name}` is a case, and this matches {}, which is not an enum",
                                defs.describe(other, body.scope)
                            ),
                        ));
                        return quietly(self, body, binds, assigned, &inner_list);
                    }
                };
                if let Some((qe, q_args, q_pos, q_name)) = expected {
                    let args_mismatch = q_args.as_ref().is_some_and(|qa| {
                        qa.len() != args.len()
                            || qa
                                .iter()
                                .zip(args)
                                .any(|(a, b)| !a.unknown() && !agrees(a, b))
                    });
                    if qe != e || args_mismatch {
                        let expected_desc = match q_args {
                            Some(qa) if !qa.is_empty() && !qa.iter().any(Ty::unknown) => {
                                defs.describe(&Ty::Enum(qe, qa), body.scope)
                            }
                            _ => format!("`{}`", written_name(&defs.file.enums[qe].name)),
                        };
                        let shown = written_name(q_name);
                        self.errors.push(Error::new(
                            q_pos,
                            format!(
                                "`{shown}.{name}` is a case of {expected_desc}, and this matches {}",
                                defs.describe(ty, body.scope)
                            ),
                        ));
                        return quietly(self, body, binds, assigned, &inner_list);
                    }
                }
                let Some(k) = defs.case_of(e, name) else {
                    let at = Pos {
                        line: pos.line,
                        col: pos.col + 1,
                    };
                    self.errors.push(Error::new(
                        at,
                        format!(
                            "`{}` has no case named `{name}`",
                            written_name(&defs.file.enums[e].name)
                        ),
                    ));
                    return quietly(self, body, binds, assigned, &inner_list);
                };
                match (&defs.cases[e][k], inner) {
                    (Some(holds), Some(inner)) => {
                        let inner = self.pattern(body, inner, &holds.subst(args), binds, None)?;
                        Some(Pat::Case(k, Some(Box::new(inner))))
                    }
                    (Some(holds), None) if holds.subst(args) == Ty::Nothing => {
                        Some(Pat::Case(k, Some(Box::new(Pat::Any))))
                    }
                    (Some(holds), None) => {
                        self.errors.push(
                            Error::new(
                                *pos,
                                format!(
                                    "`.{name}` holds {}, and its pattern gives none for it",
                                    defs.describe(&holds.subst(args), body.scope)
                                ),
                            )
                            .with_fix(format!("write `.{name}(x)` to name what it holds")),
                        );
                        None
                    }
                    (None, Some(inner)) => {
                        self.errors.push(Error::new(
                            inner.pos(),
                            format!("`.{name}` holds nothing, so its pattern takes none"),
                        ));
                        None
                    }
                    (None, None) => Some(Pat::Case(k, None)),
                }
            }
        }
    }
}
