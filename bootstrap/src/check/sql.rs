//! Compile-time SQL predicate, projection, and fragment lowering for `std.sql`.
//!
//! Each call to `sql.where(q) { u -> ... }` is rewritten before typechecking
//! into `sql.__where_ast(q, { u -> ... }, <lowered Expr>)`, and each call to
//! `sql.order_by(q, dir) { u -> u.col }` into
//! `sql.__order_by_ast(q, dir, { u -> u.col }, "col")`.
//!
//! Keeping the original lambda as a typecheck witness means Smith's normal
//! checker verifies `u.field`, comparison operand types, and boolean return
//! type without duplicating typechecking logic, while the lowered `Expr` /
//! column string is built purely at compile time and unsupported expressions
//! (function calls, indexing, mutations, dynamic SQL fragments) are refused
//! with compile-time diagnostics.

use crate::diag::{Error, Pos};
use crate::parser::{Arg, Call, Expr, Form, Function, Loop, Pattern, Stmt};

/// What the file calls the compiler-assisted functions of `std.sql`.
pub(super) struct Names {
    pub(super) where_fn: Vec<String>,
    pub(super) order_by: Vec<String>,
    pub(super) fragment: Vec<String>,
    pub(super) sql_text: Vec<String>,
}

/// Lowers `std.sql` predicate/projection lambdas and validates `fragment` /
/// `sql_text` string-literal arguments in `f`.
pub(super) fn expand(f: &mut Function, names: &Names, made: &mut usize, errors: &mut Vec<Error>) {
    let mut writer = Writer {
        names,
        made,
        errors,
    };
    for stmt in &mut f.body {
        writer.stmt(stmt);
    }
}

/// Distinct synthetic column offset past any real source line, matching `expect`.
const MADE: usize = 1 << 25;

struct Writer<'a> {
    names: &'a Names,
    made: &'a mut usize,
    errors: &'a mut Vec<Error>,
}

impl Writer<'_> {
    fn stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => self.expr(value),
            Stmt::Assign { at, value, .. } => {
                if let Some(at) = at {
                    self.expr(&mut at.0);
                    self.expr(&mut at.1);
                }
                self.expr(value);
            }
            Stmt::Expr(e) => self.expr(e),
        }
    }

    fn block(&mut self, body: &mut [Stmt]) {
        for stmt in body {
            self.stmt(stmt);
        }
    }

    fn expr(&mut self, e: &mut Expr) {
        if let Expr::Call(c) = e
            && c.qualifier.is_none()
            && c.through.is_none()
        {
            if self.names.where_fn.contains(&c.callee) {
                if let Some(first) = c.args.first_mut() {
                    self.expr(&mut first.value);
                }
                if let Some(written) = self.expand_where(c) {
                    *e = written;
                }
                return;
            }
            if self.names.order_by.contains(&c.callee) {
                for a in c.args.iter_mut().take(2) {
                    self.expr(&mut a.value);
                }
                if let Some(written) = self.expand_order_by(c) {
                    *e = written;
                }
                return;
            }
            if self.names.fragment.contains(&c.callee) {
                self.check_literal_arg(c, 0, "fragment");
                for a in &mut c.args {
                    self.expr(&mut a.value);
                }
                return;
            }
            if self.names.sql_text.contains(&c.callee) {
                self.check_literal_arg(c, 1, "sql_text");
                for a in &mut c.args {
                    self.expr(&mut a.value);
                }
                return;
            }
        }
        match e {
            Expr::Unbuilt { .. }
            | Expr::Hole { .. }
            | Expr::Text { .. }
            | Expr::Number { .. }
            | Expr::Float { .. }
            | Expr::Break { .. } => {}
            Expr::Name { name, pos } => {
                if self.names.where_fn.contains(name)
                    || self.names.order_by.contains(name)
                    || self.names.fragment.contains(name)
                    || self.names.sql_text.contains(name)
                {
                    let short = name.split('@').next().unwrap_or(name);
                    self.errors.push(
                        Error::new(
                            *pos,
                            format!(
                                "`{short}` is checked at compile time and must be called directly, not passed as a function value"
                            ),
                        )
                        .with_fix(format!("call `{short}(...)` directly")),
                    );
                }
            }
            Expr::Interp { parts, .. } => {
                for part in parts {
                    if let crate::parser::Part::Expr(e) = part {
                        self.expr(e);
                    }
                }
            }
            Expr::Call(c) => {
                if let Some(through) = &mut c.through {
                    self.expr(through);
                }
                for a in &mut c.type_args {
                    self.expr(a);
                }
                for a in &mut c.args {
                    self.expr(&mut a.value);
                }
            }
            Expr::Field { of, .. } => self.expr(of),
            Expr::Case { payload, .. } => {
                if let Some(p) = payload {
                    self.expr(p);
                }
            }
            Expr::Match(m) => {
                self.expr(&mut m.of);
                for arm in &mut m.arms {
                    self.block(&mut arm.body);
                }
            }
            Expr::Arith { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Tuple { items, .. } | Expr::List { items, .. } => {
                for item in items {
                    self.expr(item);
                }
            }
            Expr::Lambda(l) => self.block(&mut l.body),
            Expr::Index { of, index, .. } => {
                self.expr(of);
                self.expr(index);
            }
            Expr::Slice { of, from, to, .. } => {
                self.expr(of);
                for e in [from, to].into_iter().flatten() {
                    self.expr(e);
                }
            }
            Expr::Loop(l) => self.round(l),
            Expr::For(f) => self.round(&mut f.round),
            Expr::Return { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
                }
            }
        }
    }

    fn round(&mut self, l: &mut Loop) {
        if let Some(r) = &mut l.range {
            self.expr(&mut r.from);
            self.expr(&mut r.to);
        }
        if let Some(o) = &mut l.over {
            self.expr(&mut o.value);
        }
        if let Some(d) = &mut l.decreases {
            self.expr(d);
        }
        for i in &mut l.invariants {
            self.expr(i);
        }
        self.block(&mut l.body);
    }

    fn place(&mut self, at: Pos) -> Pos {
        *self.made += 1;
        Pos {
            line: at.line,
            col: MADE + *self.made,
        }
    }

    fn check_literal_arg(&mut self, call: &Call, index: usize, fn_name: &str) {
        let arg = call
            .args
            .iter()
            .find(|a| a.name.as_ref().is_some_and(|(n, _)| n == "text"))
            .or_else(|| call.args.get(index));
        let Some(arg) = arg else {
            return;
        };
        if !matches!(arg.value, Expr::Text { .. }) {
            self.errors.push(
                Error::new(
                    arg.value.pos(),
                    format!(
                        "`{fn_name}` requires a plain SQL string literal, not a dynamic or interpolated string"
                    ),
                )
                .with_fix("bind runtime values with `param(value)` instead of interpolating SQL text"),
            );
        }
    }

    fn expand_where(&mut self, call: &Call) -> Option<Expr> {
        let [q_arg, pred_arg] = call.args.as_slice() else {
            self.errors.push(
                Error::new(
                    call.pos,
                    "`sql.where` takes a query and a predicate lambda `{ u -> ... }`",
                )
                .with_fix("write `|> sql.where { u -> u.field == value }`"),
            );
            return None;
        };
        let Expr::Lambda(lambda) = &pred_arg.value else {
            self.errors.push(
                Error::new(
                    pred_arg.value.pos(),
                    "`sql.where` requires a predicate lambda written inline as `{ u -> ... }`",
                )
                .with_fix("write `|> sql.where { u -> u.field == value }`"),
            );
            return None;
        };
        let [(param, _)] = lambda.params.as_slice() else {
            self.errors.push(
                Error::new(
                    lambda.pos,
                    "`sql.where` predicate lambda must take exactly one row parameter",
                )
                .with_fix("write `{ u -> u.field == value }`"),
            );
            return None;
        };
        let [Stmt::Expr(body)] = lambda.body.as_slice() else {
            self.errors.push(
                Error::new(
                    lambda.pos,
                    "`sql.where` predicate must be a single SQL expression with no local bindings or mutations",
                ),
            );
            return None;
        };
        let lowered = self.lower_predicate(body, param)?;
        let p = self.place(call.pos);
        Some(self.call(
            "__where_ast@std.sql",
            p,
            vec![
                plain(q_arg.value.clone()),
                plain(pred_arg.value.clone()),
                plain(lowered),
            ],
        ))
    }

    fn expand_order_by(&mut self, call: &Call) -> Option<Expr> {
        let [q_arg, dir_arg, key_arg] = call.args.as_slice() else {
            self.errors.push(
                Error::new(
                    call.pos,
                    "`sql.order_by` takes a query, a direction (`.asc` or `.desc`), and a column lambda `{ u -> u.field }`",
                )
                .with_fix("write `|> sql.order_by(.asc) { u -> u.name }`"),
            );
            return None;
        };
        let Expr::Lambda(lambda) = &key_arg.value else {
            self.errors.push(
                Error::new(
                    key_arg.value.pos(),
                    "`sql.order_by` requires a column projection lambda written inline as `{ u -> u.field }`",
                )
                .with_fix("write `|> sql.order_by(.asc) { u -> u.name }`"),
            );
            return None;
        };
        let [(param, _)] = lambda.params.as_slice() else {
            self.errors.push(
                Error::new(
                    lambda.pos,
                    "`sql.order_by` projection lambda must take exactly one row parameter",
                )
                .with_fix("write `{ u -> u.name }`"),
            );
            return None;
        };
        let col_name = match lambda.body.as_slice() {
            [
                Stmt::Expr(Expr::Field {
                    of, name: field, ..
                }),
            ] if matches!(of.as_ref(), Expr::Name { name, .. } if name == param) => field.clone(),
            _ => {
                self.errors.push(
                    Error::new(
                        lambda.pos,
                        "`sql.order_by` requires a single column projection `{ u -> u.field }`",
                    )
                    .with_fix("write `{ u -> u.name }`"),
                );
                return None;
            }
        };
        let p = self.place(call.pos);
        let col_lit = Expr::Text {
            text: col_name.into_bytes(),
            pos: self.place(call.pos),
        };
        Some(self.call(
            "__order_by_ast@std.sql",
            p,
            vec![
                plain(q_arg.value.clone()),
                plain(dir_arg.value.clone()),
                plain(key_arg.value.clone()),
                plain(col_lit),
            ],
        ))
    }

    fn lower_predicate(&mut self, expr: &Expr, param: &str) -> Option<Expr> {
        if let Some((call, op)) = comparison_of(expr) {
            let lhs = self.lower_operand(&call.args[0].value, param)?;
            let rhs = self.lower_operand(&call.args[1].value, param)?;
            let p = self.place(call.pos);
            let op_case = Expr::Case {
                name: op.to_string(),
                pos: self.place(call.name_pos),
                payload: None,
            };
            return Some(self.call(
                "cmp_expr@std.sql",
                p,
                vec![plain(op_case), plain(lhs), plain(rhs)],
            ));
        }
        if let Expr::Match(m) = expr {
            match m.form {
                Form::And => {
                    let left = self.lower_predicate(&m.of, param)?;
                    let right_expr = match m.arms.first().map(|a| a.body.as_slice()) {
                        Some([Stmt::Expr(e)]) => e,
                        _ => {
                            self.errors.push(Error::new(
                                m.pos,
                                "malformed `and` expression inside `sql.where`",
                            ));
                            return None;
                        }
                    };
                    let right = self.lower_predicate(right_expr, param)?;
                    let p = self.place(m.pos);
                    return Some(self.call("and_expr@std.sql", p, vec![plain(left), plain(right)]));
                }
                Form::Or => {
                    let left = self.lower_predicate(&m.of, param)?;
                    let right_expr = match m.arms.get(1).map(|a| a.body.as_slice()) {
                        Some([Stmt::Expr(e)]) => e,
                        _ => {
                            self.errors.push(Error::new(
                                m.pos,
                                "malformed `or` expression inside `sql.where`",
                            ));
                            return None;
                        }
                    };
                    let right = self.lower_predicate(right_expr, param)?;
                    let p = self.place(m.pos);
                    return Some(self.call("or_expr@std.sql", p, vec![plain(left), plain(right)]));
                }
                Form::Not => {
                    let inner = self.lower_predicate(&m.of, param)?;
                    let p = self.place(m.pos);
                    return Some(self.call("not_expr@std.sql", p, vec![plain(inner)]));
                }
                _ => {
                    self.errors.push(Error::new(
                        m.pos,
                        "`if` and `match` expressions cannot be lowered to SQL inside `sql.where`",
                    ));
                    return None;
                }
            }
        }
        self.lower_operand(expr, param)
    }

    fn lower_operand(&mut self, expr: &Expr, param: &str) -> Option<Expr> {
        match expr {
            Expr::Field {
                of,
                name: field,
                pos,
            } => {
                if matches!(of.as_ref(), Expr::Name { name, .. } if name == param) {
                    let p = self.place(*pos);
                    let col = Expr::Text {
                        text: field.as_bytes().to_vec(),
                        pos: self.place(*pos),
                    };
                    Some(self.call("col_expr@std.sql", p, vec![plain(col)]))
                } else if references_param(of, param) {
                    self.errors.push(Error::new(
                        *pos,
                        "nested field access on the row parameter cannot be lowered to SQL inside `sql.where`",
                    ));
                    None
                } else {
                    let p = self.place(*pos);
                    Some(self.call("param_expr@std.sql", p, vec![plain(expr.clone())]))
                }
            }
            Expr::Name { name, pos } => {
                if name == param {
                    self.errors.push(Error::new(
                        *pos,
                        format!(
                            "row parameter `{param}` must access a column, such as `{param}.id`"
                        ),
                    ));
                    None
                } else if name == "true" || name == "false" {
                    let p = self.place(*pos);
                    Some(self.call("lit_bool@std.sql", p, vec![plain(expr.clone())]))
                } else {
                    let p = self.place(*pos);
                    Some(self.call("param_expr@std.sql", p, vec![plain(expr.clone())]))
                }
            }
            Expr::Number {
                magnitude,
                negative,
                pos,
                ..
            } => {
                let p = self.place(*pos);
                let callee = if *negative || *magnitude <= i64::MAX as u128 {
                    "lit_int@std.sql"
                } else {
                    "lit_uint@std.sql"
                };
                Some(self.call(callee, p, vec![plain(expr.clone())]))
            }
            Expr::Text { pos, .. } => {
                let p = self.place(*pos);
                Some(self.call("lit_text@std.sql", p, vec![plain(expr.clone())]))
            }
            Expr::Case { name, payload, pos } => {
                if name == "none" && payload.is_none() {
                    let p = self.place(*pos);
                    Some(self.call("lit_null@std.sql", p, Vec::new()))
                } else if name == "some"
                    && let Some(inner) = payload
                    && !references_param(inner, param)
                {
                    let p = self.place(*pos);
                    Some(self.call("param_expr@std.sql", p, vec![plain(expr.clone())]))
                } else {
                    self.errors.push(Error::new(
                        *pos,
                        "this enum value cannot be lowered to SQL inside `sql.where`",
                    ));
                    None
                }
            }
            Expr::Call(c) => {
                self.errors.push(Error::new(
                    c.pos,
                    format!(
                        "function call `{}` cannot be lowered to SQL inside `sql.where`",
                        c.callee
                    ),
                ));
                None
            }
            Expr::Index { pos, .. } | Expr::Slice { pos, .. } => {
                self.errors.push(Error::new(
                    *pos,
                    "indexing cannot be lowered to SQL inside `sql.where`",
                ));
                None
            }
            Expr::Interp { pos, .. } => {
                self.errors.push(Error::new(
                    *pos,
                    "interpolated strings cannot be lowered to SQL inside `sql.where`; bind values as parameters instead",
                ));
                None
            }
            other => {
                self.errors.push(Error::new(
                    other.pos(),
                    "this expression cannot be lowered to SQL inside `sql.where`",
                ));
                None
            }
        }
    }

    fn call(&mut self, callee: &str, pos: Pos, args: Vec<Arg>) -> Expr {
        Expr::Call(Call {
            through: None,
            qualifier: None,
            type_args: Vec::new(),
            callee: callee.to_string(),
            pos,
            name_pos: pos,
            args,
            end: pos,
        })
    }
}

/// Identifies a comparison operator (`==`, `!=`, `<`, `<=`, `>`, `>=`) in the
/// parsed AST and returns the underlying `Eq.eq` / `Ord.compare` call and the
/// corresponding `CompareOp` variant name.
fn comparison_of(expr: &Expr) -> Option<(&Call, &'static str)> {
    let is = |c: &Call, trait_name: &str, name: &str| {
        c.args.len() == 2
            && c.callee == name
            && c.qualifier.as_ref().is_some_and(|(q, _)| q == trait_name)
    };
    match expr {
        Expr::Call(c) if is(c, "Eq", "eq") => Some((c, "eq")),
        Expr::Match(m) => match (m.form, &m.of) {
            (Form::Not, Expr::Call(c)) if is(c, "Eq", "eq") => Some((c, "ne")),
            (Form::Match, Expr::Call(c)) if is(c, "Ord", "compare") => {
                let holds = |case: &str| {
                    m.arms.iter().any(|a| {
                        matches!(&a.pattern, Pattern::Case { name, .. } if name == case)
                            && matches!(
                                a.body.as_slice(),
                                [Stmt::Expr(Expr::Name { name, .. })] if name == "true"
                            )
                    })
                };
                let op = match (holds("less"), holds("equal"), holds("greater")) {
                    (true, false, false) => "lt",
                    (true, true, false) => "lte",
                    (false, false, true) => "gt",
                    (false, true, true) => "gte",
                    _ => return None,
                };
                Some((c, op))
            }
            _ => None,
        },
        _ => None,
    }
}

fn references_param(expr: &Expr, param: &str) -> bool {
    match expr {
        Expr::Name { name, .. } => name == param,
        Expr::Field { of, .. } => references_param(of, param),
        Expr::Call(c) => {
            c.through
                .as_deref()
                .is_some_and(|e| references_param(e, param))
                || c.args.iter().any(|a| references_param(&a.value, param))
        }
        Expr::Case { payload, .. } => payload
            .as_deref()
            .is_some_and(|e| references_param(e, param)),
        Expr::Arith { left, right, .. } => {
            references_param(left, param) || references_param(right, param)
        }
        Expr::Index { of, index, .. } => {
            references_param(of, param) || references_param(index, param)
        }
        Expr::Slice { of, from, to, .. } => {
            references_param(of, param)
                || from.as_deref().is_some_and(|e| references_param(e, param))
                || to.as_deref().is_some_and(|e| references_param(e, param))
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            items.iter().any(|e| references_param(e, param))
        }
        Expr::Match(m) => {
            references_param(&m.of, param)
                || m.arms.iter().any(|a| {
                    a.body.iter().any(|s| match s {
                        Stmt::Expr(e)
                        | Stmt::Define { value: e, .. }
                        | Stmt::Destructure { value: e, .. } => references_param(e, param),
                        Stmt::Assign { value, .. } => references_param(value, param),
                    })
                })
        }
        _ => false,
    }
}

fn plain(value: Expr) -> Arg {
    Arg {
        name: None,
        value,
        after: false,
        mutable: None,
        given_back: false,
        keeps: false,
        take: None,
        written: false,
        piped: None,
    }
}
