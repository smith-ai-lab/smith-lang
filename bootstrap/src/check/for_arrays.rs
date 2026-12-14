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

/// Whether the call is `sum(...)` or `mean(...)` on a view/array, and no user
/// function, struct, or trait function shadows that name in scope.
pub(crate) fn is_reduction_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    is_reduction_name(name)
        && call.qualifier.is_none()
        && call.through.is_none()
        && call.args.len() == 1
        && defs.function(at, name).is_none()
        && defs.struct_at(at, name).is_none()
        && defs.trait_fns_at(at, name).next().is_none()
}

/// Whether `call` is `map(f, v)` on an array/matrix, and no user function,
/// struct, or trait function shadows `map` in scope.
pub(crate) fn is_map_call(defs: &Defs, call: &Call) -> bool {
    let (at, name) = (call.name_pos, call.callee.as_str());
    name == "map"
        && call.qualifier.is_none()
        && call.through.is_none()
        && call.args.len() == 2
        && defs.function(at, name).is_none()
        && defs.struct_at(at, name).is_none()
        && defs.trait_fns_at(at, name).next().is_none()
}

/// Element type and shape of a fixed-size array (`[n]T`) or matrix (`[m, n]T`, ...).
pub(super) fn array_shape(ty: &Ty) -> Option<(&Ty, Vec<u64>)> {
    match ty {
        Ty::Array(of, n) => Some((&of[0], vec![*n])),
        Ty::Matrix(of, sizes) => Some((&of[0], sizes.clone())),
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

impl<'a> Checker<'a> {
    pub(super) fn reduction_of(&mut self, body: &mut Body<'a>, call: &Call) -> Ty {
        let arg = &call.args[0].value;
        let ty = self.expr(body, arg, &Want::Any);
        if ty.unknown() {
            return Ty::Unknown;
        }
        let Some((elem, size)) = ty.elements() else {
            let got = self.defs.describe(&ty, body.scope);
            self.errors.push(Error::new(
                arg.pos(),
                format!("`{}` needs an array, and this is {got}", call.callee),
            ));
            return Ty::Unknown;
        };
        if !matches!(elem, Ty::Float(_)) {
            let got = self.defs.describe(elem, body.scope);
            self.errors.push(Error::new(
                arg.pos(),
                format!(
                    "`{}` needs an array of floats, and its elements are {got}",
                    call.callee
                ),
            ));
            return Ty::Unknown;
        }
        if call.callee == "mean" && size == 0 {
            self.errors.push(Error::new(
                arg.pos(),
                "`mean` needs a view of at least 1 element",
            ));
            return Ty::Unknown;
        }
        elem.clone()
    }

    /// Checks `map(f, v)`, which applies `f` to each element of the fixed-size
    /// array or matrix `v` and returns an array or matrix of the same shape.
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
                (Want::Ty(w), _) if let Some((_, sizes)) = array_shape(w) => {
                    Want::Ty(with_array_shape(param_ty, &sizes))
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
        let Some((elem_ty_ref, sizes)) = array_shape(&arr_ty) else {
            let got = defs.describe(&arr_ty, body.scope);
            self.errors.push(Error::new(
                arr_arg.pos(),
                format!("`map` needs an array as its second argument, and this is {got}"),
            ));
            return Ty::Unknown;
        };
        let elem_ty = elem_ty_ref.clone();

        let ret_want = match want {
            Want::Ty(w) => match array_shape(w) {
                Some((we, ws)) if ws == sizes => we.clone(),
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
        with_array_shape(ret_ty, &sizes)
    }

    pub(super) fn for_expr(&mut self, body: &mut Body<'a>, f: &For, want: &Want) -> Ty {
        let indices = &f.indices;
        let (element, stated) = match want {
            Want::Ty(Ty::Array(of, n)) if indices.len() == 1 => (Some(of[0].clone()), vec![*n]),
            Want::Ty(Ty::Matrix(of, sizes)) if sizes.len() == indices.len() => {
                (Some(of[0].clone()), sizes.clone())
            }
            Want::Ty(Ty::Unknown) => (Some(Ty::Unknown), Vec::new()),
            // A type with another number of sizes than the `for` has indices
            // says no size of any.
            Want::Ty(wanted @ (Ty::Array(of, _) | Ty::Matrix(of, _))) => {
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
        let mut sizes = Vec::new();
        for (axis, (name, at)) in indices.iter().enumerate() {
            let mut found = self.read_sizes(body, f, name);
            if let Some(n) = stated.get(axis) {
                found.push((*n, "the type the `for` is written for".to_string()));
            }
            sizes.push(self.index_size(indices, (name, *at), &found, unknown));
        }
        if !self.mutated_vars(body, &[&f.round.body]).is_empty() {
            self.errors.push(Error::unsupported(
                f.pos,
                "a `for` that assigns a `mut` outside it",
            ));
        }
        let outer = body.names.len();
        for (k, ((name, at), size)) in indices.iter().zip(&sizes).enumerate() {
            let twice = indices[..k].iter().any(|(n, _)| n == name);
            if twice || body.names[..outer].iter().any(|(n, _)| n == name) {
                self.errors.push(self.defined_twice(body, name, *at));
            }
            let index = match size.and_then(|n| Int::between(0, n as i128 - 1)) {
                Some(range) => Ty::Int(range),
                None => Ty::Unknown,
            };
            body.names.push((name.to_string(), index));
        }
        self.fors += 1;
        self.for_indices
            .push(indices.iter().map(|(n, _)| n.clone()).collect());
        let wanted = match &element {
            Some(t) => Want::Ty(t.clone()),
            None => Want::Any,
        };
        let given = match self.block(body, &f.round.body, &wanted) {
            End::Value(given, value) => {
                if let Some(needed) = &element {
                    self.expect(body, value, &given, needed);
                }
                given
            }
            End::Empty | End::Binding(_) => Ty::Nothing,
        };
        self.for_indices.pop();
        self.fors -= 1;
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
        match sizes.iter().copied().collect::<Option<Vec<u64>>>() {
            _ if element.unknown() => Ty::Unknown,
            Some(sizes) if sizes.len() == 1 => Ty::Array(vec![element], sizes[0]),
            Some(sizes) => Ty::Matrix(vec![element], sizes),
            None => Ty::Unknown,
        }
    }

    /// The size of the index `name` from the sizes found for it, with what
    /// gives each, which must agree. An index with none is refused, unless a
    /// mistake already reported is why.
    fn index_size(
        &mut self,
        indices: &[(String, Pos)],
        (name, at): (&str, Pos),
        found: &[(u64, String)],
        unknown: bool,
    ) -> Option<u64> {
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
                if let Some((m, other)) = rest.iter().find(|(m, _)| m != n) {
                    self.errors.push(Error::new(
                        at,
                        format!(
                            "the index `{name}` has two sizes: {n} from {first}, and {m} from \
                             {other}"
                        ),
                    ));
                    None
                } else {
                    Some(*n)
                }
            }
        }
    }

    /// The size each array that is a name, and is read at the index `name`
    /// alone along one of its axes, gives the index, with the name that gives
    /// it.
    fn read_sizes(&self, body: &Body<'a>, f: &For, name: &str) -> Vec<(u64, String)> {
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
            let sizes = match ty {
                Ty::Array(_, n) => vec![*n],
                Ty::Matrix(_, sizes) => sizes.clone(),
                _ => continue,
            };
            if sizes.len() != at.len() {
                continue;
            }
            for (n, e) in sizes.iter().zip(at) {
                if matches!(e, Expr::Name { name: i, .. } if i == name) {
                    found.push((*n, format!("`{array}`")));
                }
            }
        }
        found
    }

    /// Checks `of[i, j]`, a read of an element of a matrix, with one index
    /// for each axis, each of which `arith` proves below the size of its axis.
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
        if at.len() != sizes.len() {
            let (written, axes, given) = (written_expr(of), sizes.len(), at.len());
            self.errors.push(Error::new(
                pos,
                format!(
                    "`{written}` is a matrix of {axes} sizes, so it is read with {axes} indices, \
                     and this has {given}"
                ),
            ));
            return Ty::Unknown;
        }
        for (e, n) in at.into_iter().zip(sizes) {
            if !self.index_type(body, e).unknown() {
                self.in_range(body, of, Some(*n), e, pos);
            }
        }
        element.clone()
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
