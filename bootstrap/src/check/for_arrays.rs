//! Checks `for i { e }`, the array whose element at each index is what the
//! block gives, and `for i, j { e }`, the matrix whose element at each pair
//! of indices is: the size of each index, from each array that is a name read
//! at the index alone along an axis and from the type the `for` is written
//! for, which must agree; each index, which is the range below its size, so
//! that `arith` proves a read of an array from its type; and the block, which
//! may need no effect but `alloc`. It checks a read of a matrix, `m[i, j]`,
//! too, with one index for each axis.

use super::*;
use crate::parser::For;

/// Whether `name` is a built-in array reduction (`sum` or `mean`).
pub(crate) fn is_reduction_name(name: &str) -> bool {
    matches!(name, "sum" | "mean")
}

/// Whether no user function, struct, trait function, or value-generic template
/// shadows `name` in scope at `at`.
fn is_unshadowed_builtin(defs: &Defs, at: Pos, name: &str) -> bool {
    defs.function(at, name).is_none()
        && defs.struct_at(at, name).is_none()
        && defs.trait_fns_at(at, name).next().is_none()
        && crate::values::template(name, at).is_none()
}

/// Whether the call is `sum(...)` or `mean(...)` on a view/array, and no user
/// function, struct, trait function, or value-generic template shadows that
/// name in scope.
pub(crate) fn is_reduction_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    is_reduction_name(name)
        && call.qualifier.is_none()
        && call.through.is_none()
        && call.args.len() == 1
        && is_unshadowed_builtin(defs, at, name)
}

/// Whether `call` is `map(f, v)` on an array/matrix, and no user function,
/// struct, trait function, or value-generic template shadows `map` in scope.
pub(crate) fn is_map_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    name == "map"
        && call.qualifier.is_none()
        && call.through.is_none()
        && call.args.len() == 2
        && is_unshadowed_builtin(defs, at, name)
}

/// Whether `name` is a built-in array construction/shape helper (`zeros`, `concat`, `stack`, or `reshape`).
pub(crate) fn is_array_helper_name(name: &str) -> bool {
    matches!(name, "zeros" | "concat" | "stack" | "reshape")
}

/// Whether `call` is `zeros()` and no user function, struct, trait function,
/// or value-generic template shadows `zeros` in scope.
pub(crate) fn is_zeros_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    name == "zeros"
        && call.qualifier.is_none()
        && call.through.is_none()
        && is_unshadowed_builtin(defs, at, name)
}

/// Whether `call` is `concat(a, b)` and no user function, struct, trait
/// function, or value-generic template shadows `concat` in scope.
pub(crate) fn is_concat_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    name == "concat"
        && call.qualifier.is_none()
        && call.through.is_none()
        && is_unshadowed_builtin(defs, at, name)
}

/// Whether `call` is `stack(...)` and no user function, struct, trait
/// function, or value-generic template shadows `stack` in scope.
pub(crate) fn is_stack_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    name == "stack"
        && call.qualifier.is_none()
        && call.through.is_none()
        && is_unshadowed_builtin(defs, at, name)
}

/// Whether `call` is `reshape(...)` or `reshape[d0, d1, ...](...)` and no user
/// function, struct, trait function, or value-generic template shadows `reshape`
/// in scope.
pub(crate) fn is_reshape_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    name == "reshape"
        && call.qualifier.is_none()
        && call.through.is_none()
        && is_unshadowed_builtin(defs, at, name)
}

/// Evaluates a compile-time constant integer expression (literals, immutable
/// constant integer bindings such as `[n: Nat]` parameters, singleton integer
/// range expressions, and `+`, `-`, `*`, `/`, `%` over them).
pub(crate) fn eval_const_nat<F, G>(expr: &Expr, ty_of: &F, const_of: &G) -> Option<i128>
where
    F: Fn(&Expr) -> Option<Ty>,
    G: Fn(&str) -> Option<i128>,
{
    match expr {
        Expr::Number {
            magnitude,
            negative,
            ..
        } => {
            let v = i128::try_from(*magnitude).ok()?;
            if *negative { v.checked_neg() } else { Some(v) }
        }
        Expr::Name { name, .. } => const_of(name).or_else(|| match ty_of(expr) {
            Some(Ty::Int(t)) if t.min() == t.max() => Some(t.min()),
            _ => None,
        }),
        Expr::Arith {
            op, left, right, ..
        } => {
            let l = eval_const_nat(left, ty_of, const_of)?;
            let r = eval_const_nat(right, ty_of, const_of)?;
            match op {
                crate::parser::ArithOp::Add => l.checked_add(r),
                crate::parser::ArithOp::Sub => l.checked_sub(r),
                crate::parser::ArithOp::Mul => l.checked_mul(r),
                crate::parser::ArithOp::Div if r != 0 => l.checked_div(r),
                crate::parser::ArithOp::Rem if r != 0 => l.checked_rem(r),
                _ => None,
            }
        }
        _ => match ty_of(expr) {
            Some(Ty::Int(t)) if t.min() == t.max() => Some(t.min()),
            _ => None,
        },
    }
}

/// Formats an array shape as `[d0, d1, ...]`.
pub(super) fn format_shape(sizes: &[u64]) -> String {
    let parts: Vec<String> = sizes.iter().map(u64::to_string).collect();
    format!("[{}]", parts.join(", "))
}

/// Element type and shape of a fixed-size array (`[n]T`) or matrix (`[m, n]T`, ...).
pub(super) fn array_shape(ty: &Ty) -> Option<(&Ty, Vec<u64>)> {
    match ty {
        Ty::Array(of, n) => Some((&of[0], vec![*n])),
        Ty::Matrix(of, sizes) => Some((&of[0], sizes.clone())),
        _ => None,
    }
}

/// Element type and shape of any array or matrix (compile-time constant or
/// runtime-dimensioned).
pub(super) fn any_array_shape(ty: &Ty) -> Option<(&Ty, Vec<DynDim>)> {
    match ty {
        Ty::Array(of, n) => Some((&of[0], vec![DynDim::Const(*n)])),
        Ty::Matrix(of, sizes) => Some((&of[0], sizes.iter().copied().map(DynDim::Const).collect())),
        Ty::DynArray(of, dims) => Some((&of[0], dims.clone())),
        _ => None,
    }
}

/// Builds a fixed-size array or matrix type with the given element type and shape.
pub(super) fn with_array_shape(elem: Ty, sizes: &[u64]) -> Ty {
    if sizes.len() == 1 {
        Ty::Array(vec![elem], sizes[0])
    } else {
        Ty::Matrix(vec![elem], sizes.to_vec())
    }
}

/// Builds an array, matrix, or runtime-dimensioned array type with the given
/// element type and dimensions.
pub(super) fn with_any_array_shape(elem: Ty, dims: &[DynDim]) -> Ty {
    if dims.iter().any(|d| matches!(d, DynDim::Var(_))) {
        Ty::DynArray(vec![elem], dims.to_vec())
    } else {
        let consts: Vec<u64> = dims
            .iter()
            .map(|d| match d {
                DynDim::Const(n) => *n,
                DynDim::Var(_) => unreachable!(),
            })
            .collect();
        with_array_shape(elem, &consts)
    }
}

impl<'a> Checker<'a> {
    pub(super) fn reduction_of(&mut self, body: &mut Body<'a>, call: &Call) -> Ty {
        let arg = &call.args[0].value;
        let ty = self.expr(body, arg, &Want::Any);
        if ty.unknown() {
            return Ty::Unknown;
        }
        let Some((elem_ref, dims)) = any_array_shape(&ty) else {
            let got = self.defs.describe(&ty, body.scope);
            self.errors.push(Error::new(
                arg.pos(),
                format!("`{}` needs an array, and this is {got}", call.callee),
            ));
            return Ty::Unknown;
        };
        let elem = elem_ref.clone();
        if !matches!(elem, Ty::Float(_)) {
            let got = self.defs.describe(&elem, body.scope);
            self.errors.push(Error::new(
                arg.pos(),
                format!(
                    "`{}` needs an array of floats, and its elements are {got}",
                    call.callee
                ),
            ));
            return Ty::Unknown;
        }
        if call.callee == "mean" && !dims.iter().all(|d| self.dyn_dim_positive(body, d)) {
            self.errors.push(Error::new(
                arg.pos(),
                "`mean` needs a view of at least 1 element",
            ));
            return Ty::Unknown;
        }
        elem
    }

    /// Checks `map(f, v)`, which applies `f` to each element of the array or
    /// matrix `v` and returns an array or matrix of the same shape.
    pub(super) fn map_of(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let defs = self.defs;
        let fn_arg = &call.args[0].value;
        let arr_arg = &call.args[1].value;

        // If the function is a known non-generic 1-arg function and the array
        // argument is a list literal or `for`, propagate the expected element
        // type and shape so literals like `map(half, [1.0, 2.0, 3.0])` infer.
        let arr_want = if let Expr::Name { name, pos } = fn_arg
            && body.names.iter().rfind(|(n, _)| n == name).is_none()
            && let Some(f_idx) = defs.function(*pos, name)
            && defs.signatures[f_idx].scope.names.is_empty()
            && defs.signatures[f_idx].params.len() == 1
        {
            let param_ty = defs.signatures[f_idx].params[0].1.clone();
            match (want, arr_arg) {
                (Want::Ty(w), _) if let Some((_, sizes)) = any_array_shape(w) => {
                    Want::Ty(with_any_array_shape(param_ty, &sizes))
                }
                (_, Expr::List { items, .. }) => {
                    Want::Ty(Ty::Array(vec![param_ty], items.len() as u64))
                }
                _ => Want::Any,
            }
        } else {
            Want::Any
        };

        let arr_ty = self.expr(body, arr_arg, &arr_want);
        if arr_ty.unknown() {
            return Ty::Unknown;
        }
        let Some((elem_ty_ref, sizes)) = any_array_shape(&arr_ty) else {
            let got = defs.describe(&arr_ty, body.scope);
            self.errors.push(Error::new(
                arr_arg.pos(),
                format!("`map` needs an array as its second argument, and this is {got}"),
            ));
            return Ty::Unknown;
        };
        let elem_ty = elem_ty_ref.clone();

        let ret_want = match want {
            Want::Ty(w) => match any_array_shape(w) {
                Some((we, ws)) if self.dyn_shapes_equal(body, &ws, &sizes) => we.clone(),
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        };

        // Check `f` inside `self.fors += 1` so any effect other than `Alloc` is
        // refused with the same rule as `for`.
        self.fors += 1;
        let ret_ty = if let Expr::Name { name, pos } = fn_arg
            && body.names.iter().rfind(|(n, _)| n == name).is_none()
            && let Some(f_idx) = defs.function(*pos, name)
            && !defs.signatures[f_idx].scope.names.is_empty()
        {
            let sig = &defs.signatures[f_idx];
            if sig.params.len() != 1 {
                self.errors.push(Error::new(
                    *pos,
                    format!(
                        "`map` needs a function of 1 argument, and `{name}` takes {}",
                        sig.params.len()
                    ),
                ));
                Ty::Unknown
            } else if defs.file.functions[f_idx].params[0].mutable
                || defs.file.functions[f_idx].params[0].take
            {
                self.errors.push(Error::new(
                    *pos,
                    format!("`map` cannot use `{name}`, whose parameter is `mut` or `take`"),
                ));
                Ty::Unknown
            } else {
                let mut sol = vec![None; sig.scope.names.len()];
                if !unify(&sig.params[0].1, &elem_ty, &mut sol) {
                    let expected = defs.describe(&sig.params[0].1, &sig.scope);
                    let got = defs.describe(&elem_ty, body.scope);
                    self.errors.push(Error::new(
                        arr_arg.pos(),
                        format!(
                            "`{name}` expects {expected}, and the elements of the array are {got}"
                        ),
                    ));
                    Ty::Unknown
                } else if sol.iter().any(Option::is_none) {
                    self.errors.push(Error::new(
                        *pos,
                        format!("cannot infer type arguments for `{name}` in `map`"),
                    ));
                    Ty::Unknown
                } else {
                    let solved: Vec<Ty> = sol.into_iter().map(Option::unwrap).collect();
                    for effect in &sig.effects {
                        self.needs(body, effect, *pos, &format!("`{name}`"));
                    }
                    let ret = sig.gives.subst(&solved);
                    self.fn_values.insert(addr(fn_arg), f_idx);
                    self.type_args.insert(addr(call), solved);
                    self.types
                        .insert(addr(fn_arg), Ty::func(vec![elem_ty.clone(), ret.clone()]));
                    ret
                }
            }
        } else {
            let fn_want = Want::Ty(Ty::Fn(vec![elem_ty.clone(), ret_want]));
            let fn_ty = self.expr(body, fn_arg, &fn_want);
            if fn_ty.unknown() {
                Ty::Unknown
            } else {
                let items_opt = match &fn_ty {
                    Ty::Fn(items) => Some(items.clone()),
                    Ty::Named(g) => {
                        let sig = &defs.signatures[*g];
                        for effect in &sig.effects {
                            self.needs(
                                body,
                                effect,
                                fn_arg.pos(),
                                &format!("`{}`", written_name(&defs.file.functions[*g].name)),
                            );
                        }
                        let mut items: Vec<Ty> =
                            sig.params.iter().map(|(_, t)| t.clone()).collect();
                        items.push(sig.gives.clone());
                        Some(items)
                    }
                    _ => None,
                };
                match items_opt {
                    Some(items) if items.len() == 2 => {
                        if items[0] != elem_ty && !items[0].unknown() {
                            let expected = defs.describe(&items[0], body.scope);
                            let got = defs.describe(&elem_ty, body.scope);
                            self.errors.push(Error::new(
                                arr_arg.pos(),
                                format!(
                                    "`map` function expects {expected}, and the elements of the \
                                     array are {got}"
                                ),
                            ));
                            Ty::Unknown
                        } else {
                            items[1].clone()
                        }
                    }
                    Some(items) => {
                        self.errors.push(Error::new(
                            fn_arg.pos(),
                            format!(
                                "`map` needs a function of 1 argument, and this takes {}",
                                items.len().saturating_sub(1)
                            ),
                        ));
                        Ty::Unknown
                    }
                    None => {
                        let got = defs.describe(&fn_ty, body.scope);
                        self.errors.push(Error::new(
                            fn_arg.pos(),
                            format!(
                                "`map` needs a function as its first argument, and this is {got}"
                            ),
                        ));
                        Ty::Unknown
                    }
                }
            }
        };
        self.fors -= 1;

        if ret_ty.unknown() {
            return Ty::Unknown;
        }
        if !ownership::copies(defs, body.scope, &ret_ty) {
            self.errors.push(Error::unsupported(
                call.pos,
                "a `map` whose elements have no `Copy`",
            ));
            return Ty::Unknown;
        }
        with_any_array_shape(ret_ty, &sizes)
    }

    pub(super) fn for_expr(&mut self, body: &mut Body<'a>, f: &For, want: &Want) -> Ty {
        let indices = &f.indices;
        let (element, stated): (Option<Ty>, Vec<DynDim>) = match want {
            Want::Ty(Ty::Array(of, n)) if indices.len() == 1 => {
                (Some(of[0].clone()), vec![DynDim::Const(*n)])
            }
            Want::Ty(Ty::Matrix(of, sizes)) if sizes.len() == indices.len() => (
                Some(of[0].clone()),
                sizes.iter().copied().map(DynDim::Const).collect(),
            ),
            Want::Ty(Ty::DynArray(of, dims)) if dims.len() == indices.len() => {
                (Some(of[0].clone()), dims.clone())
            }
            Want::Ty(Ty::Unknown) => (Some(Ty::Unknown), Vec::new()),
            // A type with another number of sizes than the `for` has indices
            // says no size of any.
            Want::Ty(wanted @ (Ty::Array(of, _) | Ty::Matrix(of, _) | Ty::DynArray(of, _))) => {
                let wanted = self.defs.text(wanted, body.scope);
                let gives = match indices.len() {
                    1 => "an array of one size".to_string(),
                    n => format!("a matrix of {n} sizes"),
                };
                self.errors.push(Error::new(
                    f.pos,
                    format!(
                        "a `for` over {} gives {gives}, and a `{wanted}` is needed",
                        match indices.len() {
                            1 => "one index".to_string(),
                            n => format!("{n} indices"),
                        }
                    ),
                ));
                (Some(of[0].clone()), Vec::new())
            }
            _ => (None, Vec::new()),
        };
        let unknown = element.is_some() && stated.is_empty();
        let mut sizes: Vec<Option<DynDim>> = Vec::new();
        for (axis, (name, at)) in indices.iter().enumerate() {
            let mut found = self.read_sizes(body, f, name);
            if let Some(d) = stated.get(axis) {
                found.push((d.clone(), "the type the `for` is written for".to_string()));
            }
            sizes.push(self.index_size(body, indices, (name, *at), &found, unknown));
        }
        if !self.mutated_vars(body, &[&f.round.body]).is_empty() {
            self.errors.push(Error::unsupported(
                f.pos,
                "a `for` that assigns a `mut` outside it",
            ));
        }
        let outer = body.names.len();
        let outer_facts = body.facts.mark();
        for (k, ((name, at), size)) in indices.iter().zip(&sizes).enumerate() {
            let twice = indices[..k].iter().any(|(n, _)| n == name);
            if twice || body.names[..outer].iter().any(|(n, _)| n == name) {
                self.errors.push(self.defined_twice(body, name, *at));
            }
            match size {
                Some(DynDim::Const(n)) => {
                    let index = match Int::between(0, *n as i128 - 1) {
                        Some(range) => Ty::Int(range),
                        None => Ty::Unknown,
                    };
                    body.names.push((name.to_string(), index));
                }
                Some(DynDim::Var(dim_name)) => {
                    let upper = body
                        .names
                        .iter()
                        .rfind(|(n, _)| n == dim_name)
                        .and_then(|(_, t)| match t {
                            Ty::Int(int) => Some(int.max()),
                            _ => None,
                        })
                        .unwrap_or(u64::MAX as i128);
                    let index =
                        Int::between(0, (upper - 1).max(0)).map_or(Ty::Int(Int::U64), Ty::Int);
                    body.names.push((name.to_string(), index));
                    self.assume_for_bound(body, dim_name, *at);
                }
                None => {
                    body.names.push((name.to_string(), Ty::Unknown));
                }
            }
        }
        self.fors += 1;
        self.for_indices
            .push(indices.iter().map(|(n, _)| n.clone()).collect());
        let wanted = match &element {
            Some(t) => Want::Ty(t.clone()),
            None => Want::Any,
        };
        let mut given = match self.block(body, &f.round.body, &wanted) {
            End::Value(given, value) => {
                if let Some(needed) = &element {
                    self.expect(body, value, &given, needed);
                }
                given
            }
            End::Empty | End::Binding(_) => Ty::Nothing,
        };
        if !given.unknown() && self.check_dyn_dims_escape(body, outer, &given, f.pos) {
            given = Ty::Unknown;
        }
        self.for_indices.pop();
        self.fors -= 1;
        body.facts.reset(&outer_facts);
        body.truncate_names(outer);
        let element = match element {
            Some(Ty::Unknown) | None => given,
            Some(needed) => needed,
        };
        if !element.unknown() && !ownership::copies(self.defs, body.scope, &element) {
            self.errors.push(Error::unsupported(
                f.pos,
                "a `for` whose elements have no `Copy`",
            ));
        }
        match sizes.into_iter().collect::<Option<Vec<DynDim>>>() {
            _ if element.unknown() => Ty::Unknown,
            Some(dims) => with_any_array_shape(element, &dims),
            None => Ty::Unknown,
        }
    }

    /// The size of the index `name` from the sizes found for it, with what
    /// gives each, which must agree. An index with none is refused, unless a
    /// mistake already reported is why.
    fn index_size(
        &mut self,
        body: &mut Body<'a>,
        indices: &[(String, Pos)],
        (name, at): (&str, Pos),
        found: &[(DynDim, String)],
        unknown: bool,
    ) -> Option<DynDim> {
        match found {
            [] => {
                if !unknown {
                    let fours = vec!["4"; indices.len()].join(", ");
                    let names: Vec<&str> = indices.iter().map(|(n, _)| n.as_str()).collect();
                    let names = names.join(", ");
                    self.errors.push(
                        Error::new(
                            at,
                            format!(
                                "the index `{name}` has no size, as no array is read at it \
                                 alone and no type is stated for the `for`"
                            ),
                        )
                        .with_fix(format!(
                            "read an array at `{name}` alone, as `a[{name}]`, or state the type \
                             of the `for`, as `x: [{fours}]f32 = for {names} {{ ... }}`"
                        )),
                    );
                }
                None
            }
            [(n, first), rest @ ..] => {
                for (m, other) in rest {
                    if !self.dyn_dims_equal(body, n, m) {
                        self.errors.push(Error::new(
                            at,
                            format!(
                                "the index `{name}` has two sizes: {} from {first}, and {} from \
                                 {other}",
                                n.written(),
                                m.written()
                            ),
                        ));
                        return None;
                    }
                }
                // Prefer a `Var` over a `Const` only if none, or keep the first.
                Some(n.clone())
            }
        }
    }

    /// The size each array that is a name, and is read at the index `name`
    /// alone along one of its axes, gives the index, with the name that gives
    /// it.
    fn read_sizes(&self, body: &Body<'a>, f: &For, name: &str) -> Vec<(DynDim, String)> {
        let mut found = Vec::new();
        for e in exprs(values(&f.round.body)) {
            let Expr::Index { of, index, .. } = e else {
                continue;
            };
            let Expr::Name { name: array, .. } = &**of else {
                continue;
            };
            let Some((_, ty)) = body.names.iter().rev().find(|(n, _)| n == array) else {
                continue;
            };
            let at: Vec<&Expr> = match &**index {
                Expr::Tuple { items, .. } => items.iter().collect(),
                one => vec![one],
            };
            let sizes: Vec<DynDim> = match ty {
                Ty::Array(_, n) => vec![DynDim::Const(*n)],
                Ty::Matrix(_, sizes) => sizes.iter().copied().map(DynDim::Const).collect(),
                Ty::DynArray(_, dims) => dims.clone(),
                _ => continue,
            };
            if at.len() > sizes.len() {
                continue;
            }
            for (n, e) in sizes.iter().zip(at) {
                if matches!(e, Expr::Name { name: i, .. } if i == name) {
                    found.push((n.clone(), format!("`{array}`")));
                }
            }
        }
        found
    }

    /// Checks `of[i, j]` or `of[i]`, reading either one element or a sub-array
    /// along the leading axes of a multi-dimensional array, with each index
    /// proven by `arith` below the size of its axis.
    pub(super) fn matrix_index(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        index: &Expr,
        (element, sizes): (&Ty, &[u64]),
        pos: Pos,
    ) -> Ty {
        let at: Vec<&Expr> = match index {
            Expr::Tuple { items, .. } => items.iter().collect(),
            one => vec![one],
        };
        if at.is_empty() || at.len() > sizes.len() {
            let (written, axes, given) = (written_expr(of), sizes.len(), at.len());
            self.errors.push(Error::new(
                pos,
                format!(
                    "`{written}` is a matrix of {axes} sizes, so it is read with at most {axes} \
                     indices, and this has {given}"
                ),
            ));
            return Ty::Unknown;
        }
        let indexed = at.len();
        for (e, n) in at.into_iter().zip(sizes) {
            if !self.index_type(body, e).unknown() {
                self.in_range(body, of, proof::ArrayBound::Const(*n), e, pos);
            }
        }
        if indexed == sizes.len() {
            element.clone()
        } else {
            with_array_shape(element.clone(), &sizes[indexed..])
        }
    }

    /// Checks `of[i]` or `of[i, j, ...]` on a runtime-dimensioned array or
    /// matrix, proving each index below its axis's constant or runtime binding.
    pub(super) fn dyn_array_index(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        index: &Expr,
        (element, dims): (&Ty, &[DynDim]),
        pos: Pos,
    ) -> Ty {
        let at: Vec<&Expr> = match index {
            Expr::Tuple { items, .. } => items.iter().collect(),
            one => vec![one],
        };
        if at.is_empty() || at.len() > dims.len() {
            let (written, axes, given) = (written_expr(of), dims.len(), at.len());
            self.errors.push(Error::new(
                pos,
                format!(
                    "`{written}` is an array of {axes} sizes, so it is read with at most {axes} \
                     indices, and this has {given}"
                ),
            ));
            return Ty::Unknown;
        }
        let indexed = at.len();
        for (e, d) in at.into_iter().zip(dims) {
            if !self.index_type(body, e).unknown() {
                let bound = match d {
                    DynDim::Const(n) => proof::ArrayBound::Const(*n),
                    DynDim::Var(name) => proof::ArrayBound::Var(name),
                };
                self.in_range(body, of, bound, e, pos);
            }
        }
        if indexed == dims.len() {
            element.clone()
        } else {
            with_any_array_shape(element.clone(), &dims[indexed..])
        }
    }

    /// Checks `zeros()`, producing an all-zero numeric array (compile-time or
    /// runtime-dimensioned) of the expected shape from context.
    pub(super) fn zeros_of(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        if !call.args.is_empty() {
            self.errors.push(
                Error::new(
                    call.pos,
                    "`zeros` takes no arguments; its shape comes from the expected array type",
                )
                .with_fix("write its type, as in `x: [4]f32 = zeros()`"),
            );
            return self.unknown_call(body, call);
        }
        match want {
            Want::Ty(Ty::Unknown) => Ty::Unknown,
            Want::Ty(w) => {
                let Some((elem, _)) = any_array_shape(w) else {
                    let got = self.defs.describe(w, body.scope);
                    self.errors.push(Error::new(
                        call.pos,
                        format!("`zeros` builds a fixed-size array, and {got} is needed here"),
                    ));
                    return Ty::Unknown;
                };
                match elem {
                    Ty::Float(_) => w.clone(),
                    Ty::Int(t) if t.min() <= 0 && t.max() >= 0 => w.clone(),
                    Ty::Int(_) => {
                        let got = self.defs.text(elem, body.scope);
                        self.errors.push(Error::new(
                            call.pos,
                            format!(
                                "`zeros` cannot build `{got}` elements because 0 is out of range"
                            ),
                        ));
                        Ty::Unknown
                    }
                    _ => {
                        let got = self.defs.describe(elem, body.scope);
                        self.errors.push(Error::new(
                            call.pos,
                            format!("`zeros` needs a numeric element type, and this is {got}"),
                        ));
                        Ty::Unknown
                    }
                }
            }
            _ => {
                self.errors.push(
                    Error::new(
                        call.pos,
                        "`zeros` needs a fixed-size array type from its context",
                    )
                    .with_fix("write its type, as in `x: [4]f32 = zeros()`"),
                );
                Ty::Unknown
            }
        }
    }

    /// Checks `concat(a, b)`, combining two fixed-size arrays along axis 0.
    pub(super) fn concat_of(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if call.args.len() != 2 || !plain {
            self.errors.push(Error::new(
                call.pos,
                "`concat` takes two fixed-size arrays to join along axis 0",
            ));
            return self.unknown_call(body, call);
        }
        let a_expr = &call.args[0].value;
        let b_expr = &call.args[1].value;

        let a_want = match (want, a_expr) {
            (Want::Ty(w), Expr::List { items, .. }) => match array_shape(w) {
                Some((we, ws)) if ws.len() == 1 => {
                    Want::Ty(Ty::Array(vec![we.clone()], items.len() as u64))
                }
                _ => Want::Any,
            },
            _ => Want::Any,
        };
        let a_ty = self.expr(body, a_expr, &a_want);
        if a_ty.unknown() {
            self.expr(body, b_expr, &Want::Any);
            return Ty::Unknown;
        }
        let Some((elem_a_ref, shape_a)) = array_shape(&a_ty) else {
            let got = self.defs.describe(&a_ty, body.scope);
            self.errors.push(Error::new(
                a_expr.pos(),
                format!("`concat` needs a fixed-size array, and this is {got}"),
            ));
            self.expr(body, b_expr, &Want::Any);
            return Ty::Unknown;
        };
        let elem_a = elem_a_ref.clone();

        let b_want = match (want, b_expr) {
            (_, Expr::List { items, .. }) if shape_a.len() == 1 => {
                Want::Ty(Ty::Array(vec![elem_a.clone()], items.len() as u64))
            }
            (Want::Ty(w), _) => match array_shape(w) {
                Some((we, ws))
                    if we == &elem_a
                        && ws.len() == shape_a.len()
                        && ws[1..] == shape_a[1..]
                        && ws[0] >= shape_a[0] =>
                {
                    let mut rem = shape_a.clone();
                    rem[0] = ws[0] - shape_a[0];
                    Want::Ty(with_array_shape(elem_a.clone(), &rem))
                }
                _ => Want::Any,
            },
            _ => Want::Any,
        };
        let b_ty = self.expr(body, b_expr, &b_want);
        if b_ty.unknown() {
            return Ty::Unknown;
        }
        let Some((elem_b_ref, shape_b)) = array_shape(&b_ty) else {
            let got = self.defs.describe(&b_ty, body.scope);
            self.errors.push(Error::new(
                b_expr.pos(),
                format!("`concat` needs a fixed-size array, and this is {got}"),
            ));
            return Ty::Unknown;
        };
        if &elem_a != elem_b_ref {
            let ta = self.defs.text(&elem_a, body.scope);
            let tb = self.defs.text(elem_b_ref, body.scope);
            self.errors.push(Error::new(
                b_expr.pos(),
                format!("`concat` needs matching element types, and these are `{ta}` and `{tb}`"),
            ));
            return Ty::Unknown;
        }
        if shape_a.len() != shape_b.len() || shape_a[1..] != shape_b[1..] {
            let ta = self.defs.text(&a_ty, body.scope);
            let tb = self.defs.text(&b_ty, body.scope);
            self.errors.push(Error::new(
                b_expr.pos(),
                format!(
                    "`concat` needs matching trailing dimensions, and these are `{ta}` and `{tb}`"
                ),
            ));
            return Ty::Unknown;
        }
        if !ownership::copies(self.defs, body.scope, &elem_a) {
            self.errors.push(Error::unsupported(
                call.pos,
                "`concat` on elements that have no `Copy`",
            ));
            return Ty::Unknown;
        }
        let mut out_shape = shape_a;
        out_shape[0] = out_shape[0].saturating_add(shape_b[0]);
        with_array_shape(elem_a, &out_shape)
    }

    /// Checks `stack(a, b, ...)` or `stack([a, b, ...])`, stacking fixed-size
    /// arrays of matching shape along a new leading axis.
    pub(super) fn stack_of(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if !plain {
            self.errors.push(Error::new(
                call.pos,
                "`stack` takes fixed-size arrays as positional arguments",
            ));
            return self.unknown_call(body, call);
        }
        let items: Vec<&Expr> = match call.args.as_slice() {
            [only] if let Expr::List { items, .. } = &only.value => items.iter().collect(),
            args => args.iter().map(|a| &a.value).collect(),
        };
        let is_list_arg = call.args.len() == 1 && matches!(call.args[0].value, Expr::List { .. });
        if items.is_empty() || (!is_list_arg && items.len() < 2) {
            self.errors.push(Error::new(
                call.pos,
                "`stack` needs at least two arrays (or a non-empty list of arrays)",
            ));
            return self.unknown_call(body, call);
        }

        let item_want = match want {
            Want::Ty(w) => match array_shape(w) {
                Some((we, ws)) if ws.len() >= 2 => Want::Ty(with_array_shape(we.clone(), &ws[1..])),
                _ => Want::Any,
            },
            _ => Want::Any,
        };
        let first_ty = self.expr(body, items[0], &item_want);
        if first_ty.unknown() {
            for item in &items[1..] {
                self.expr(body, item, &Want::Any);
            }
            return Ty::Unknown;
        }
        let Some((elem_0_ref, shape_0)) = array_shape(&first_ty) else {
            let got = self.defs.describe(&first_ty, body.scope);
            self.errors.push(Error::new(
                items[0].pos(),
                format!("`stack` needs fixed-size arrays, and this is {got}"),
            ));
            for item in &items[1..] {
                self.expr(body, item, &Want::Any);
            }
            return Ty::Unknown;
        };
        let elem_0 = elem_0_ref.clone();
        let mut ok = true;
        for item in &items[1..] {
            let ty_i = self.expr(body, item, &Want::Ty(first_ty.clone()));
            if ty_i.unknown() {
                ok = false;
                continue;
            }
            if ty_i != first_ty {
                let expected = self.defs.text(&first_ty, body.scope);
                let got = self.defs.text(&ty_i, body.scope);
                self.errors.push(Error::new(
                    item.pos(),
                    format!(
                        "`stack` needs arrays of the same shape and element type: expected \
                         `{expected}`, got `{got}`"
                    ),
                ));
                ok = false;
            }
        }
        if !ok {
            return Ty::Unknown;
        }
        if !ownership::copies(self.defs, body.scope, &elem_0) {
            self.errors.push(Error::unsupported(
                call.pos,
                "`stack` on elements that have no `Copy`",
            ));
            return Ty::Unknown;
        }
        let mut out_shape = Vec::with_capacity(1 + shape_0.len());
        out_shape.push(items.len() as u64);
        out_shape.extend(shape_0);
        with_array_shape(elem_0, &out_shape)
    }

    /// Checks `reshape[d0, d1, ...](x)` or `reshape(x)` (with target shape
    /// inferred from the expected array type), verifying at compile time that
    /// source and destination shapes have the exact same total element count.
    pub(super) fn reshape_of(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if call.args.len() != 1 || !plain {
            self.errors.push(Error::new(
                call.pos,
                "`reshape` takes one fixed-size array argument",
            ));
            return self.unknown_call(body, call);
        }
        let arg = &call.args[0].value;

        let (dst_dims, want_elem): (Vec<u64>, Option<Ty>) = if !call.type_args.is_empty() {
            let mut dims = Vec::with_capacity(call.type_args.len());
            let mut ok = true;
            for dim_expr in &call.type_args {
                let val = eval_const_nat(
                    dim_expr,
                    &|e| match e {
                        Expr::Name { name, .. } => body
                            .names
                            .iter()
                            .rev()
                            .find(|(n, _)| n == name)
                            .map(|(_, t)| t.clone()),
                        _ => None,
                    },
                    &|name| body.lookup_const_int(name),
                );
                match val {
                    Some(v) if v >= 0 && u64::try_from(v).is_ok() => dims.push(v as u64),
                    Some(v) => {
                        self.errors.push(Error::new(
                            dim_expr.pos(),
                            format!("`reshape` dimension ({v}) must be a non-negative integer"),
                        ));
                        ok = false;
                    }
                    None => {
                        self.errors.push(Error::new(
                            dim_expr.pos(),
                            "`reshape` dimension must be a compile-time constant integer",
                        ));
                        ok = false;
                    }
                }
            }
            if !ok {
                self.expr(body, arg, &Want::Any);
                return Ty::Unknown;
            }
            let we = match want {
                Want::Ty(w) => array_shape(w).map(|(e, _)| e.clone()),
                _ => None,
            };
            (dims, we)
        } else {
            match want {
                Want::Ty(Ty::Unknown) => {
                    self.expr(body, arg, &Want::Any);
                    return Ty::Unknown;
                }
                Want::Ty(w) => match array_shape(w) {
                    Some((we, ws)) => (ws, Some(we.clone())),
                    None => {
                        let got = self.defs.describe(w, body.scope);
                        self.errors.push(Error::new(
                            call.pos,
                            format!(
                                "`reshape` produces a fixed-size array, and {got} is needed here"
                            ),
                        ));
                        self.expr(body, arg, &Want::Any);
                        return Ty::Unknown;
                    }
                },
                _ => {
                    self.errors.push(
                        Error::new(
                            call.pos,
                            "`reshape` needs a target shape, either in brackets as \
                             `reshape[2, 3](x)` or from the expected array type",
                        )
                        .with_fix("write `reshape[2, 3](x)` or annotate the binding type"),
                    );
                    self.expr(body, arg, &Want::Any);
                    return Ty::Unknown;
                }
            }
        };

        let arg_want = match (&want_elem, arg) {
            (Some(we), Expr::List { items, .. }) => {
                Want::Ty(Ty::Array(vec![we.clone()], items.len() as u64))
            }
            _ => Want::Any,
        };
        let src_ty = self.expr(body, arg, &arg_want);
        if src_ty.unknown() {
            return Ty::Unknown;
        }
        let Some((src_elem_ref, src_shape)) = array_shape(&src_ty) else {
            let got = self.defs.describe(&src_ty, body.scope);
            self.errors.push(Error::new(
                arg.pos(),
                format!("`reshape` needs a fixed-size array, and this is {got}"),
            ));
            return Ty::Unknown;
        };
        let src_elem = src_elem_ref.clone();

        if call.type_args.is_empty()
            && let Some(we) = &want_elem
            && we != &src_elem
        {
            let expected = self.defs.text(we, body.scope);
            let got = self.defs.text(&src_elem, body.scope);
            self.errors.push(Error::new(
                arg.pos(),
                format!("`reshape` cannot change element type from `{got}` to `{expected}`"),
            ));
            return Ty::Unknown;
        }

        let src_total = src_shape
            .iter()
            .try_fold(1u128, |acc, &d| acc.checked_mul(d as u128));
        let dst_total = dst_dims
            .iter()
            .try_fold(1u128, |acc, &d| acc.checked_mul(d as u128));
        match (src_total, dst_total) {
            (Some(st), Some(dt)) if st == dt => {}
            (Some(st), Some(dt)) => {
                self.errors.push(Error::new(
                    call.pos,
                    format!(
                        "cannot reshape `{}` ({st} elements) to `{}` ({dt} elements)",
                        format_shape(&src_shape),
                        format_shape(&dst_dims),
                    ),
                ));
                return Ty::Unknown;
            }
            _ => {
                self.errors.push(Error::new(
                    call.pos,
                    format!(
                        "cannot reshape `{}` to `{}`: element count overflows",
                        format_shape(&src_shape),
                        format_shape(&dst_dims),
                    ),
                ));
                return Ty::Unknown;
            }
        }
        with_array_shape(src_elem, &dst_dims)
    }

    /// Checks `keys[i]` (or `keys[i, j]`) where `keys` is a `SplitKeys` from
    /// `split_n`: allowed only inside a `for` loop, indexed by the innermost
    /// `for` loop's own distinct indices, giving a `Key`.
    pub(super) fn split_keys_index(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        index: &Expr,
        pos: Pos,
    ) -> Ty {
        let at: Vec<&Expr> = match index {
            Expr::Tuple { items, .. } => items.iter().collect(),
            one => vec![one],
        };
        for e in &at {
            self.expr(body, e, &Want::Any);
        }
        let Some(loop_indices) = self.for_indices.last() else {
            self.errors.push(Error::new(
                pos,
                format!(
                    "`{}` can only be read inside a `for` at the loop's own index",
                    written_expr(of)
                ),
            ));
            return Ty::Unknown;
        };
        let mut seen: Vec<&str> = Vec::with_capacity(at.len());
        let valid = at.len() == loop_indices.len()
            && at.iter().all(|e| {
                if let Expr::Name { name, .. } = e
                    && loop_indices.iter().any(|li| li == name)
                    && !seen.contains(&name.as_str())
                {
                    seen.push(name.as_str());
                    true
                } else {
                    false
                }
            });
        if !valid {
            let expected = format!("`{}[{}]`", written_expr(of), loop_indices.join(", "));
            self.errors.push(
                Error::new(
                    pos,
                    format!(
                        "`{}` must be read at the `for` loop's own index, not `{}`",
                        written_expr(of),
                        written_expr(index)
                    ),
                )
                .with_fix(format!("write {expected}")),
            );
            return Ty::Unknown;
        }
        self.defs
            .key
            .map(|k| Ty::Struct(k, Vec::new()))
            .unwrap_or(Ty::Unknown)
    }
}
