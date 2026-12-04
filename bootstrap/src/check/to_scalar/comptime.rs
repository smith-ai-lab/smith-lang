//! Evaluates compile-time-known `<Alloc>`-only expressions at compile time
//! using the scalar evaluator with a bounded block and memory budget, baking
//! immutable results (`str`, `Slice[T]`, numbers, `bool`, structs/enums/tuples
//! thereof) into static read-only `Program::data`.

use super::*;
use crate::scalar::ComptimeOutcome;

/// Maximum number of basic blocks a single compile-time `<Alloc>` expression
/// may execute before falling back to runtime `<Alloc>` (or reporting an error
/// if the enclosing function does not declare `<Alloc>`).
pub(super) const COMPTIME_BLOCKS: u64 = 100_000;

/// Maximum heap bytes a single compile-time `<Alloc>` expression may allocate.
pub(super) const COMPTIME_MEMORY: usize = 16 * 1024 * 1024;

/// What a compile-time-known immutable local binding holds so it can be
/// materialized inside a compile-time mini-program.
#[derive(Clone)]
pub(super) enum Binding<'a> {
    /// Already evaluated and baked into the outer `Lowering::data`.
    Fixed(top_values::Fixed),
    /// Pure or compile-time-known initializer expression with its type env.
    Expr(&'a Expr, Vec<Ty>),
}

impl<'a> Lowering<'a> {
    /// Evaluates `expr` (which `Checker` verified to be an `<Alloc>`-only
    /// compile-time-known expression with an immutable result type) in a fresh
    /// scalar mini-program with a step and memory budget.
    ///
    /// Returns `Some((ty, fixed))` when evaluation succeeds (or when an error
    /// was reported because the caller lacks `<Alloc>`, returning zero
    /// constants). Returns `None` when the budget was exceeded or evaluation
    /// ended and the caller declares `<Alloc>`, signaling a clean fallback to
    /// runtime lowering.
    pub(super) fn eval_comptime(
        &mut self,
        out: &Out<'a>,
        expr: &'a Expr,
        env: &[Ty],
        site: &ComptimeSite,
    ) -> Option<(Ty, top_values::Fixed)> {
        let mut mini = Lowering::new(self.typed, true);
        mini.bodies.push(Body::ComptimeRoot);

        let mut mini_out = Out::new();
        let mut needed: HashSet<String> = HashSet::new();
        collect_names(self.typed, expr, &mut needed);

        let names = out.names();
        let mut used_indices: Vec<usize> = Vec::new();
        for i in (0..names.len()).rev() {
            if needed.contains(&names[i].name) {
                let Some(binding) = &names[i].comptime else {
                    // Referenced a non-comptime local; fall back cleanly.
                    return self.comptime_fallback(site, expr, env, false);
                };
                used_indices.push(i);
                if let Binding::Expr(b_expr, _) = binding {
                    collect_names(self.typed, b_expr, &mut needed);
                }
            }
        }
        used_indices.reverse();

        let mut homed = HashSet::new();
        indexed_in(expr, &mut homed);
        for &i in &used_indices {
            if let Some(Binding::Expr(b_expr, _)) = &names[i].comptime {
                indexed_in(b_expr, &mut homed);
            }
        }
        if !homed.is_empty() {
            mini_out.homed.insert(0, homed);
        }

        let mut remap: HashMap<usize, usize> = HashMap::new();
        for &i in &used_indices {
            let b = &names[i];
            match b.comptime.as_ref().expect("checked above") {
                Binding::Fixed(fixed) => {
                    let vals =
                        emit_fixed_in_mini(&self.data, &mut mini, &mut mini_out, fixed, &mut remap);
                    mini_out.define(&b.name, b.ty.clone(), vals);
                }
                Binding::Expr(b_expr, b_env) => {
                    let (b_ty, vals) = mini.expr(&mut mini_out, b_expr, b_env);
                    mini_out.define(&b.name, b_ty, vals);
                }
            }
        }

        let (ty, vals) = mini.as_written(&mut mini_out, expr, env);
        let result_types = mini.scalars(&ty);
        mini_out.blocks[mini_out.current].end = form::End::Return(vals);

        let root_fn = form::Function {
            name: "<comptime>".to_string(),
            blocks: mini_out.blocks,
            types: mini_out.types,
            results: result_types,
            cold: false,
        };

        let mut functions = vec![root_fn];
        while functions.len() < mini.bodies.len() {
            let body = mini.bodies[functions.len()].clone();
            functions.push(match body {
                Body::ComptimeRoot => unreachable!("root is at index 0"),
                Body::Copy(instance) => mini.function(&instance),
                Body::Under(instance, ids) => mini.function_under(&instance, &ids),
                Body::Runtime(kind) => runtime::build(kind, &mut |k| mini.place(Body::Runtime(k))),
                Body::Lambda(k) => mini.lambda_function(k),
                Body::Starter(k) => mini.starter_function(k),
                Body::PollAny => frames::poll_any_stub(&[]),
                Body::Detach(ty, asked) => mini.detach_function(&ty, asked),
                Body::DrawnAt(ty) => mini.drawn_at(&ty),
            });
        }
        if let Some(at) = mini.poll_any {
            functions[at] = frames::poll_any_stub(&mini.through.clone().unwrap_or_default());
        }
        if !mini.errors.is_empty() {
            self.errors.extend(mini.errors);
            let zeros = self.zeros_for(&ty);
            return Some((ty, zeros));
        }

        let program = form::Program {
            data: mini.data,
            functions,
            main: 0,
        };
        let frames = form::Frames {
            poll_any: mini.poll_any,
            starters: mini.starters,
            through: mini.through.clone().unwrap_or_default(),
        };
        let floats = (program.functions.iter())
            .any(|f| f.types.iter().any(|t| matches!(t, form::Type::Float(_))));
        let program = form::tail(if floats {
            form::fuse(&program)
        } else {
            program
        });
        let program = match form::suspend_frames(form::recur(program), &frames) {
            Ok(suspended) => suspended.program,
            Err(_) => return self.comptime_fallback(site, expr, env, false),
        };

        match form::work_out_limited(&program, 0, COMPTIME_BLOCKS, COMPTIME_MEMORY) {
            ComptimeOutcome::Ok(worked) => {
                let mut fixed = Vec::new();
                let mut scalars = worked.scalars.iter().copied();
                match self.fixed(&ty, &mut scalars, &worked, &mut fixed) {
                    Ok(()) => Some((ty, fixed)),
                    Err(_) => self.comptime_fallback(site, expr, env, false),
                }
            }
            ComptimeOutcome::BudgetExceeded => self.comptime_fallback(site, expr, env, true),
            ComptimeOutcome::Ended => self.comptime_fallback(site, expr, env, false),
        }
    }

    fn zeros_for(&self, ty: &Ty) -> top_values::Fixed {
        self.scalars(ty)
            .into_iter()
            .map(|t| (top_values::zero(t), t))
            .collect()
    }

    fn comptime_fallback(
        &mut self,
        site: &ComptimeSite,
        expr: &'a Expr,
        env: &[Ty],
        budget_exceeded: bool,
    ) -> Option<(Ty, top_values::Fixed)> {
        if site.caller_has_alloc {
            self.comptime_fell_back.insert(site.owner_pos);
            return None;
        }
        let reason = if budget_exceeded {
            "exceeded the compile-time evaluation limit"
        } else {
            "ended during compile-time evaluation"
        };
        let mut err = Error::new(
            site.pos,
            format!(
                "{} {reason}, so it needs the `Alloc` effect, which `{}` does not declare",
                site.what, site.owner_name
            ),
        );
        if let Some(fix) = &site.fix {
            err = err.with_fix(fix.clone());
        }
        self.errors.push(err);
        let ty = self.typed.type_of(expr, env);
        let zeros = self.zeros_for(&ty);
        Some((ty, zeros))
    }
}

fn copy_datum(
    outer_data: &[form::Datum],
    mini: &mut Lowering<'_>,
    idx: usize,
    remap: &mut HashMap<usize, usize>,
) -> usize {
    if let Some(&mapped) = remap.get(&idx) {
        return mapped;
    }
    let src = &outer_data[idx];
    let mut dst = form::Datum::from(src.bytes.clone());
    for &(offset, target) in &src.addresses {
        let mapped_target = copy_datum(outer_data, mini, target, remap);
        dst.addresses.push((offset, mapped_target));
    }
    let new_idx = mini.datum(dst);
    remap.insert(idx, new_idx);
    new_idx
}

fn emit_fixed_in_mini(
    outer_data: &[form::Datum],
    mini: &mut Lowering<'_>,
    mini_out: &mut Out<'_>,
    fixed: &top_values::Fixed,
    remap: &mut HashMap<usize, usize>,
) -> Vec<form::Value> {
    fixed
        .iter()
        .map(|&(c, t)| {
            let c = match c {
                form::Constant::Data(d) => {
                    form::Constant::Data(copy_datum(outer_data, mini, d, remap))
                }
                other => other,
            };
            mini_out.constant(c, t)
        })
        .collect()
}

fn collect_names(typed: &Typed<'_>, expr: &Expr, into: &mut HashSet<String>) {
    match expr {
        Expr::Name { name, .. } => {
            if !typed.fn_values.contains_key(&addr(expr))
                && !typed.proof_names.contains(&addr(expr))
            {
                into.insert(name.clone());
            }
        }
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    collect_names(typed, e, into);
                }
            }
        }
        Expr::Call(call) => {
            if let Some(through) = call.through.as_deref() {
                collect_names(typed, through, into);
            }
            if let Some((q, _)) = &call.qualifier {
                into.insert(q.clone());
            }
            if typed.named_calls.contains_key(&addr(call)) {
                into.insert(call.callee.clone());
            }
            for arg in &call.args {
                collect_names(typed, &arg.value, into);
            }
        }
        Expr::Field { of, .. } => collect_names(typed, of, into),
        Expr::Case {
            payload: Some(p), ..
        } => collect_names(typed, p, into),
        Expr::Arith { left, right, .. } => {
            collect_names(typed, left, into);
            collect_names(typed, right, into);
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for it in items {
                collect_names(typed, it, into);
            }
        }
        Expr::Index { of, index, .. } => {
            collect_names(typed, of, into);
            collect_names(typed, index, into);
        }
        Expr::Slice { of, from, to, .. } => {
            collect_names(typed, of, into);
            if let Some(f) = from {
                collect_names(typed, f, into);
            }
            if let Some(t) = to {
                collect_names(typed, t, into);
            }
        }
        Expr::Match(m) => {
            collect_names(typed, &m.of, into);
            for arm in &m.arms {
                for stmt in &arm.body {
                    match stmt {
                        Stmt::Define { value, .. }
                        | Stmt::Assign { value, .. }
                        | Stmt::Destructure { value, .. }
                        | Stmt::Expr(value) => collect_names(typed, value, into),
                    }
                }
            }
        }
        Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Case { payload: None, .. }
        | Expr::Lambda(_)
        | Expr::Loop(_)
        | Expr::For(_)
        | Expr::Break { .. }
        | Expr::Return { .. } => {}
    }
}
