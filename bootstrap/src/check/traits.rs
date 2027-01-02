//! Traits: what a trait declares, what implements it, the bounds and
//! `requires` lines that ask for an implementation, the traits a type is
//! given, and the traits the prelude defines.

use super::*;
use crate::parser::{gives_back, own_result};

/// The traits the language and its prelude define, which the compiler
/// does not build yet.
pub(super) const TRAITS_NOT_BUILT: &[&str] = &[
    "Copy",
    "Discard",
    "Pow",
    "MatMul",
    "FromInt",
    "FromFloat",
    "FromString",
    "FromArray",
];

/// The names of the traits `PRELUDE` defines.
pub(super) const PRELUDE_TRAITS: &[&str] = &[
    "Fmt", "Repr", "Exit", "Try", "Iterate", "Eq", "Ord", "Bounded", "Add", "Sub", "Mul", "Div",
    "Rem", "Index", "Call", "Hash", "Wrapping", "Bits", "Float", "Convert", "Function",
];

/// Moves the `requires` lines that name a trait from the contracts of each
/// function to what it needs. Parsing does not know what a name refers to,
/// so a line that is `Name[...]` is one that names a trait here. A function
/// that the file shares with another, as the prelude's, was split where it
/// was read, and is left as it is.
pub(super) fn split_needs(mut file: File) -> File {
    let traits: Vec<String> = file.traits.iter().map(|t| t.name.clone()).collect();
    split_functions_needs(&mut file.functions, &traits);
    file
}

/// `split_needs` for functions that are read after the file is, given the
/// names of the file's traits.
pub(super) fn split_functions_needs(functions: &mut [std::sync::Arc<Function>], traits: &[String]) {
    let names_trait = |e: &Expr| {
        matches!(e, Expr::Index { of, .. }
            if matches!(&**of, Expr::Name { name, .. }
                if traits.contains(name) || TRAITS_NOT_BUILT.contains(&name.as_str())))
    };
    for f in functions {
        let Some(f) = std::sync::Arc::get_mut(f) else {
            continue;
        };
        let (needs, requires) = std::mem::take(&mut f.requires)
            .into_iter()
            .partition(|e| names_trait(e));
        f.needs = needs;
        f.requires = requires;
    }
}

/// The range bound an expression stands for in a type argument, such as `0`,
/// `-5`, `n`, or `xs.size`.
fn expr_bound(e: &Expr) -> Option<crate::parser::Bound> {
    match e {
        Expr::Number {
            magnitude,
            negative,
            ..
        } => {
            let n = i128::try_from(*magnitude).ok()?;
            Some(crate::parser::Bound::Number(if *negative { -n } else { n }))
        }
        Expr::Arith {
            op: ArithOp::Sub,
            left,
            right,
            ..
        } if matches!(
            &**left,
            Expr::Number {
                magnitude: 0,
                negative: false,
                ..
            }
        ) =>
        {
            let Expr::Number {
                magnitude,
                negative: false,
                ..
            } = &**right
            else {
                return None;
            };
            let n = i128::try_from(*magnitude).ok()?;
            Some(crate::parser::Bound::Number(-n))
        }
        Expr::Name { name, .. } => Some(crate::parser::Bound::Name(name.clone())),
        Expr::Field { of, name, .. } if name == "size" => match &**of {
            Expr::Name { name: base, .. } => Some(crate::parser::Bound::Size(base.clone())),
            _ => None,
        },
        _ => None,
    }
}

fn expr_range_type(from: &Expr, to: &Expr, pos: Pos) -> Option<Type> {
    let first = expr_bound(from)?;
    let end = expr_bound(to)?;
    if let (crate::parser::Bound::Number(min), crate::parser::Bound::Number(max)) = (&first, &end)
        && max < min
    {
        return None;
    }
    Some(Type {
        name: crate::parser::RANGE.to_string(),
        pos,
        args: Vec::new(),
        function: false,
        range: Some((first, end)),
        statement: None,
        sizes: Vec::new(),
        param_names: Vec::new(),
        unit: None,
    })
}

/// The type a type written as an expression is, where `Name[Name, ...]` is
/// the one form of `f[n](x)` that a `requires` takes for a type.
pub(super) fn expr_type(e: &Expr) -> Option<Type> {
    match e {
        Expr::Name { name, pos } => Some(Type {
            name: name.clone(),
            pos: *pos,
            args: Vec::new(),
            function: false,
            range: None,
            statement: None,
            sizes: Vec::new(),
            param_names: Vec::new(),
            unit: None,
        }),
        Expr::Call(c)
            if c.qualifier.is_none()
                && c.type_args.is_empty()
                && c.callee == "Range"
                && c.args.len() == 2 =>
        {
            expr_range_type(&c.args[0].value, &c.args[1].value, c.pos)
        }
        Expr::Slice {
            of,
            from: Some(from),
            to: Some(to),
            ..
        } => {
            let Expr::Name { name, pos } = &**of else {
                return None;
            };
            let range = expr_range_type(from, to, from.pos())?;
            Some(Type {
                name: name.clone(),
                pos: *pos,
                args: vec![range],
                function: false,
                range: None,
                statement: None,
                sizes: Vec::new(),
                param_names: Vec::new(),
                unit: None,
            })
        }
        Expr::Index {
            of,
            index,
            pos: bracket,
        } => {
            let Expr::Name { name, pos } = &**of else {
                return None;
            };
            // Types separated by commas are a tuple that starts at the
            // bracket, and one in parentheses is one type.
            let given: Vec<&Expr> = match &**index {
                Expr::Tuple { items, pos } if pos == bracket => items.iter().collect(),
                one => vec![one],
            };
            Some(Type {
                name: name.clone(),
                pos: *pos,
                args: given.into_iter().map(expr_type).collect::<Option<_>>()?,
                function: false,
                range: None,
                statement: None,
                sizes: Vec::new(),
                param_names: Vec::new(),
                unit: None,
            })
        }
        Expr::Tuple { pos, items } => Some(Type {
            name: String::new(),
            pos: *pos,
            args: items.iter().map(expr_type).collect::<Option<_>>()?,
            function: false,
            range: None,
            statement: None,
            sizes: Vec::new(),
            param_names: Vec::new(),
            unit: None,
        }),
        _ => None,
    }
}

/// Whether some choice of the type parameters in both makes the two types
/// the same. Each side's parameters are in `sol`, those of `b` after those
/// of `a`.
fn overlap(a: &Ty, b: &Ty, sol: &mut Vec<Option<Ty>>) -> bool {
    fn walk(t: &Ty, sol: &[Option<Ty>]) -> Ty {
        let mut t = t.clone();
        while let Ty::Param(i) = t {
            match &sol[i] {
                Some(u) => t = u.clone(),
                None => break,
            }
        }
        t
    }
    fn occurs(p: usize, t: &Ty, sol: &[Option<Ty>]) -> bool {
        match t {
            Ty::Param(i) => *i == p || sol[*i].as_ref().is_some_and(|u| occurs(p, u, sol)),
            t => t.args().iter().any(|t| occurs(p, t, sol)),
        }
    }
    match (walk(a, sol), walk(b, sol)) {
        (Ty::Param(i), Ty::Param(j)) if i == j => true,
        (Ty::Param(i), t) | (t, Ty::Param(i)) => {
            if occurs(i, &t, sol) {
                false
            } else {
                sol[i] = Some(t);
                true
            }
        }
        (Ty::Struct(s, x), Ty::Struct(t, y)) | (Ty::Enum(s, x), Ty::Enum(t, y)) => {
            s == t && x.iter().zip(&y).all(|(a, b)| overlap(a, b, sol))
        }
        (Ty::Tuple(x), Ty::Tuple(y)) | (Ty::Fn(x), Ty::Fn(y)) => {
            x.len() == y.len() && x.iter().zip(&y).all(|(a, b)| overlap(a, b, sol))
        }
        (Ty::Unknown, _) | (_, Ty::Unknown) => true,
        (a, b) => a == b,
    }
}

/// What a type parameter must implement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Bound {
    None,
    /// A trait requirement, parameterized or plain.
    Trait(Requirement),
    /// `Copy`, which every value of the given type parameter may be given.
    Copy(usize),
    /// `Discard`, in the same way.
    Discard(usize),
    /// A bound already reported as a mistake.
    Invalid,
}

/// An implementation a definition requires: a trait and its types, among
/// the type parameters of the definition, `out` ones included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Requirement {
    pub(super) of: usize,
    pub(super) types: Vec<Ty>,
    /// Whether `out` positions in `types` were written (or filled by trait
    /// defaults) rather than duplicated from a one-type shorthand such as
    /// `F: Function` or `requires Function[F]`.
    pub(super) check_outs: bool,
}

/// An implementation that can be used: its trait, its type parameters,
/// its types, and which of its functions is each of the trait's.
pub(super) struct ImplInfo {
    pub(super) of: usize,
    pub(super) scope: Scope,
    pub(super) args: Vec<Ty>,
    /// For each function of the trait, the place of the function that
    /// implements it among the implementation's, if one does.
    pub(super) fns: Vec<Option<usize>>,
    /// For each function of the trait, the type parameters its function is
    /// written among: the implementation's, then the function's own.
    pub(super) fn_scopes: Vec<Scope>,
    /// Whether it is chosen by calls, which an implementation for types an
    /// earlier one already covers is not.
    pub(super) chosen: bool,
    /// The earlier implementation that covers this one, when `chosen` is false
    /// for that reason.
    pub(super) covered_by: Option<usize>,
}

/// What implements a trait for some types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum By {
    /// A requirement of the definition promises an implementation.
    Bound,
    /// An implementation written in the source, with a type for each of
    /// its type parameters.
    Impl(usize, Vec<Ty>),
    /// The implementation a type is given automatically.
    Given,
}

/// What looking for an implementation found.
#[derive(Clone)]
pub(super) enum Found {
    /// The types of the trait, `out` ones included, and what implements
    /// it.
    Yes(Vec<Ty>, By),
    No,
    /// Two implementations, by their places in the file's, both fit.
    Two(usize, usize),
    /// A mistake already reported stands in the way.
    Unknown,
}

/// The result of choosing a concrete trait implementation: either the chosen
/// instance and resolved trait types (or `None` when unknown), or `Err((a, b))`
/// when two implementations both fit.
pub(super) type ChosenResult = Result<Option<(Instance, Vec<Ty>)>, (usize, usize)>;

/// The traits each `without` of the file takes away, each with the struct
/// or the enum it takes it from. Mistakes go in `errors`.
pub(super) fn withouts(defs: &Defs, errors: &mut Vec<Error>) -> Vec<(usize, Def)> {
    let mut out = Vec::new();
    for w in &defs.file.withouts {
        let name = w.name.as_str();
        let k = match defs.trait_at(w.name_pos, name) {
            Some(k)
                if [
                    defs.fmt,
                    defs.repr,
                    defs.eq,
                    defs.ord(),
                    defs.hash(),
                    defs.convert(),
                ]
                .contains(&k)
                    || defs.serialize == Some(k)
                    || defs.deserialize == Some(k)
                    || defs.describe == Some(k)
                    || defs.random == Some(k) =>
            {
                k
            }
            Some(_) => {
                errors.push(Error::new(
                    w.name_pos,
                    format!(
                        "`{name}` is not given automatically, so `without` cannot take it away"
                    ),
                ));
                continue;
            }
            None if name == "Copy" => ownership::COPY,
            None if name == "Discard" => ownership::DISCARD,
            None if TRAITS_NOT_BUILT.contains(&name) => {
                errors.push(Error::unsupported(w.pos, &format!("`without {name}`")));
                continue;
            }
            None => {
                let message = if defs.is_type(w.name_pos, name) {
                    format!("`{name}` is not a trait")
                } else {
                    format!("there is no trait named `{name}`")
                };
                errors.push(Error::new(w.name_pos, message));
                continue;
            }
        };
        let ty = w.ty.as_str();
        let d = if let Some(Item::Struct(s)) = defs.type_at(w.ty_pos, ty) {
            if let Some(named) = &defs.file.structs[s].alias {
                errors.push(
                    Error::new(
                        w.ty_pos,
                        format!(
                            "`{ty}` is another name for `{}`, and `without` is written for a \
                             struct or an enum",
                            super::written_type(named)
                        ),
                    )
                    .with_fix("write a `struct` to make a type of its own"),
                );
                continue;
            }
            Def::Struct(s)
        } else if let Some(e) = defs.enum_at(w.ty_pos, ty) {
            Def::Enum(e)
        } else if of_std(w.pos) && !defs.whole {
            // A module of the library is read for what a program reaches, so
            // the type may be one that it does not reach. A check of the
            // library reads each module whole.
            continue;
        } else {
            errors.push(if TYPES_NOT_BUILT.contains(&ty) {
                Error::unsupported(w.ty_pos, &format!("the type `{ty}`"))
            } else if ty == TEXT {
                Error::new(
                    w.ty_pos,
                    format!(
                        "`without` takes a trait from a struct or an enum, and `{ty}` is neither"
                    ),
                )
            } else if defs.trait_at(w.ty_pos, ty).is_some() {
                Error::new(w.ty_pos, format!("`{ty}` is a trait, which is not a type"))
            } else {
                Error::new(w.ty_pos, format!("there is no type named `{ty}`"))
            });
            continue;
        };
        // A conversion is given to the enum it goes to.
        let at = usize::from(k == defs.convert());
        if at == 1 && !matches!(d, Def::Enum(_)) {
            errors.push(Error::new(
                w.ty_pos,
                format!("`Convert` is given to an enum, and `{ty}` is not one"),
            ));
            continue;
        }
        let written = (defs.impls_of.get(k).into_iter().flatten())
            .filter_map(|&i| defs.impls[i].as_ref())
            .any(|info| head(&info.args[at]) == Some(d));
        if out.contains(&(k, d)) {
            errors.push(Error::new(
                w.pos,
                format!("`{name}` is already taken away from `{ty}`"),
            ));
        } else if written {
            errors.push(Error::new(
                w.pos,
                format!("`{ty}` implements `{name}` itself, so nothing is given to take away"),
            ));
        } else {
            out.push((k, d));
        }
    }
    out
}

#[derive(Clone, Copy)]
enum VectorDeriveState {
    Visiting,
    Ok(Float),
    Err,
}

const VECTOR_CONFLICT_TRAITS: &[&str] = &["Add", "Sub", "Mul", "Div", "Neg"];

fn user_struct_name(raw: &str) -> &str {
    let base = written_name(raw);
    crate::values::copy_of(base).map_or(base, |(tpl, _)| written_name(tpl))
}

fn manual_vector_op_impl<'a>(defs: &'a Defs, s: usize) -> Option<&'a str> {
    for (k, tr) in defs.file.traits.iter().enumerate() {
        if !of_prelude(tr.pos) {
            continue;
        }
        let tname = written_name(&tr.name);
        if !VECTOR_CONFLICT_TRAITS.contains(&tname) {
            continue;
        }
        for &i in &defs.impls_of[k] {
            let Some(info) = &defs.impls[i] else {
                continue;
            };
            if info
                .args
                .iter()
                .any(|t| matches!(t, Ty::Struct(s2, _) if *s2 == s))
            {
                return Some(tname);
            }
        }
    }
    None
}

/// Validates each `derive Vector for T` in the file and returns the scalar
/// float width (`f32` or `f64`) of each valid derived struct.
pub(super) fn derives(defs: &Defs, errors: &mut Vec<Error>) -> HashMap<usize, Float> {
    let mut requested: HashMap<usize, (Pos, String)> = HashMap::new();
    let mut order: Vec<usize> = Vec::new();
    for d in &defs.file.derives {
        let name = d.name.as_str();
        if name != "Vector" {
            let message = if defs.trait_at(d.name_pos, name).is_some() {
                format!("`{name}` cannot be derived; `derive` is only for `Vector`")
            } else if defs.is_type(d.name_pos, name) {
                format!("`{name}` is not a trait")
            } else {
                format!("there is no derivable trait named `{name}`")
            };
            errors.push(Error::new(d.pos, message));
            continue;
        }
        let ty = d.ty.as_str();
        let ty_display = user_struct_name(ty);
        let s = if let Some(Item::Struct(s)) = defs.type_at(d.ty_pos, ty) {
            if let Some(named) = &defs.file.structs[s].alias {
                errors.push(
                    Error::new(
                        d.ty_pos,
                        format!(
                            "`{ty_display}` is another name for `{}`, and `derive` is written for a struct",
                            super::written_type(named)
                        ),
                    )
                    .with_fix("write a `struct` to make a type of its own"),
                );
                continue;
            }
            if module_of(defs.file.structs[s].pos) != module_of(d.pos) {
                errors.push(Error::new(
                    d.pos,
                    format!(
                        "`derive Vector for {ty_display}` must be written in the module that defines `{ty_display}`"
                    ),
                ));
                continue;
            }
            s
        } else if defs.enum_at(d.ty_pos, ty).is_some() {
            errors.push(Error::new(
                d.ty_pos,
                format!("`derive Vector` is only for structs, and `{ty_display}` is an enum"),
            ));
            continue;
        } else if of_std(d.pos) && !defs.whole {
            // A module of the library is read for what a program reaches, so
            // the type may be one that it does not reach.
            continue;
        } else {
            errors.push(if TYPES_NOT_BUILT.contains(&ty) {
                Error::unsupported(d.ty_pos, &format!("the type `{ty_display}`"))
            } else if ty == TEXT {
                Error::new(
                    d.ty_pos,
                    format!("`derive Vector` is only for structs, and `{ty_display}` is not one"),
                )
            } else if defs.trait_at(d.ty_pos, ty).is_some() {
                Error::new(
                    d.ty_pos,
                    format!("`{ty_display}` is a trait, which is not a type"),
                )
            } else {
                Error::new(d.ty_pos, format!("there is no type named `{ty_display}`"))
            });
            continue;
        };
        if let std::collections::hash_map::Entry::Vacant(e) = requested.entry(s) {
            e.insert((d.pos, ty_display.to_string()));
            order.push(s);
        } else {
            errors.push(Error::new(
                d.pos,
                format!("`derive Vector for {ty_display}` is already written for `{ty_display}`"),
            ));
        }
    }

    let mut state: HashMap<usize, VectorDeriveState> = HashMap::new();
    let mut out = HashMap::new();
    for s in order {
        if let Ok(f) = validate_vector_struct(defs, s, &requested, &mut state, errors) {
            out.insert(s, f);
        }
    }
    out
}

fn validate_vector_struct(
    defs: &Defs,
    s: usize,
    requested: &HashMap<usize, (Pos, String)>,
    state: &mut HashMap<usize, VectorDeriveState>,
    errors: &mut Vec<Error>,
) -> Result<Float, ()> {
    let (pos, ref ty_name) = requested[&s];
    if let Some(st) = state.get(&s) {
        return match *st {
            VectorDeriveState::Ok(f) => Ok(f),
            VectorDeriveState::Err => Err(()),
            VectorDeriveState::Visiting => {
                errors.push(Error::new(
                    pos,
                    format!("cannot derive `Vector` for `{ty_name}`: it is recursive"),
                ));
                Err(())
            }
        };
    }
    state.insert(s, VectorDeriveState::Visiting);

    if let Some(trait_name) = manual_vector_op_impl(defs, s) {
        errors.push(Error::new(
            pos,
            format!(
                "cannot derive `Vector` for `{ty_name}`: `{ty_name}` already has a manual `impl {trait_name}`"
            ),
        ));
        state.insert(s, VectorDeriveState::Err);
        return Err(());
    }

    let scope = &defs.struct_scopes[s];
    let mut found_float: Option<Float> = None;
    let mut mixed_reported = false;
    let mut ok = true;

    for (fi, field_ty) in defs.fields[s].iter().enumerate() {
        let fname = &defs.file.structs[s].fields[fi].name;
        let field_float = match field_ty {
            Ty::Float(f) => Some(*f),
            Ty::Array(of, _) | Ty::Matrix(of, _) | Ty::DynArray(of, _) => match of.first() {
                Some(Ty::Float(f)) => Some(*f),
                _ => {
                    let ft = defs.text(field_ty, scope);
                    errors.push(Error::new(
                        pos,
                        format!(
                            "cannot derive `Vector` for `{ty_name}`: field `{fname}` has type \
                             `{ft}`, which is not a float, float array, or `Vector` struct"
                        ),
                    ));
                    ok = false;
                    None
                }
            },
            Ty::Struct(inner, _) => {
                if requested.contains_key(inner) {
                    match validate_vector_struct(defs, *inner, requested, state, errors) {
                        Ok(f) => Some(f),
                        Err(()) => {
                            ok = false;
                            None
                        }
                    }
                } else {
                    let ft = defs.text(field_ty, scope);
                    let inner_name = user_struct_name(&defs.file.structs[*inner].name);
                    errors.push(
                        Error::new(
                            pos,
                            format!(
                                "cannot derive `Vector` for `{ty_name}`: field `{fname}` has type \
                                 `{ft}`, which does not derive `Vector`"
                            ),
                        )
                        .with_fix(format!("add `derive Vector for {inner_name}`")),
                    );
                    ok = false;
                    None
                }
            }
            Ty::Unknown => {
                ok = false;
                None
            }
            _ => {
                let ft = defs.text(field_ty, scope);
                errors.push(Error::new(
                    pos,
                    format!(
                        "cannot derive `Vector` for `{ty_name}`: field `{fname}` has type `{ft}`, \
                         which is not a float, float array, or `Vector` struct"
                    ),
                ));
                ok = false;
                None
            }
        };
        if let Some(f) = field_float {
            if let Some(prev) = found_float {
                if prev != f {
                    if !mixed_reported {
                        errors.push(Error::new(
                            pos,
                            format!(
                                "cannot derive `Vector` for `{ty_name}`: fields mix `f32` and `f64`"
                            ),
                        ));
                        mixed_reported = true;
                    }
                    ok = false;
                }
            } else {
                found_float = Some(f);
            }
        }
    }

    if ok {
        if let Some(f) = found_float {
            state.insert(s, VectorDeriveState::Ok(f));
            Ok(f)
        } else {
            errors.push(Error::new(
                pos,
                format!(
                    "cannot derive `Vector` for `{ty_name}`: it has no float or float-array fields"
                ),
            ));
            state.insert(s, VectorDeriveState::Err);
            Err(())
        }
    } else {
        state.insert(s, VectorDeriveState::Err);
        Err(())
    }
}

/// When a trait `t` has `requires Function[F, Args, R]` (naming `out`
/// parameters of `t` after the function parameter `F`), and an `impl` writes
/// only the non-`out` type argument `[f]` (where `f` is a function name),
/// resolves `Function` for `f` and fills in the `out` parameters plus scope
/// aliases `(param_name, concrete_ty)`.
pub(super) fn infer_function_outs(
    defs: &Defs,
    t: &crate::parser::Trait,
    args: &mut Vec<Ty>,
) -> Option<Vec<(String, Ty)>> {
    let non_out = t
        .generics
        .iter()
        .filter(|g| g.out.is_none() && g.default.is_none())
        .count();
    if args.len() != non_out || t.requires.is_empty() {
        return None;
    }
    if t.generics.len() != 3
        || t.generics[0].out.is_some()
        || t.generics[1].out.is_none()
        || t.generics[2].out.is_none()
    {
        return None;
    }
    let fn_ty = args.first()?;
    let Found::Yes(fn_types, _) = defs.function_given(std::slice::from_ref(fn_ty)) else {
        return None;
    };
    // Check that the trait requires `Function[F, Args, R]` matching `t`'s type params.
    let has_fn_req = t.requires.iter().any(|req| {
        let Expr::Index { of, index, .. } = req else {
            return false;
        };
        let Expr::Name { name, .. } = &**of else {
            return false;
        };
        if written_name(name) != "Function" {
            return false;
        }
        let Expr::Tuple { items, .. } = &**index else {
            return false;
        };
        items.len() == 3
            && items
                .iter()
                .zip(&t.generics)
                .all(|(item, g)| matches!(item, Expr::Name { name: n, .. } if n == &g.name))
    });
    if !has_fn_req || fn_types.len() != 3 {
        return None;
    }
    let args_ty = fn_types[1].clone();
    let ret_ty = fn_types[2].clone();
    args.push(args_ty.clone());
    args.push(ret_ty.clone());
    Some(vec![
        (t.generics[1].name.clone(), args_ty),
        (t.generics[2].name.clone(), ret_ty),
    ])
}

/// What is known of an implementation before it is checked, if its trait
/// and its types are known.
pub(super) fn impl_info(defs: &Defs, im: &crate::parser::Impl) -> Option<ImplInfo> {
    let of = defs.trait_at(im.pos, im.name.as_str())?;
    let t = &defs.file.traits[of];
    let needed = t.generics.iter().filter(|g| g.default.is_none()).count();
    let non_out_needed = t
        .generics
        .iter()
        .filter(|g| g.out.is_none() && g.default.is_none())
        .count();
    let may_infer_outs = !t.requires.is_empty() && im.args.len() == non_out_needed;
    if (!may_infer_outs && im.args.len() < needed) || im.args.len() > t.generics.len() {
        return None;
    }
    let mut scope = defs.scope(&im.generics, &im.requires);
    defs.add_implicit(
        &mut scope,
        im.args
            .iter()
            .zip(&t.generics)
            .filter(|(_, tg)| tg.out.is_none())
            .map(|(a, _)| a),
        None,
    );
    let mut args: Vec<Ty> = im.args.iter().map(|a| defs.quietly(a, &scope)).collect();
    let aliases = if args.len() < needed {
        infer_function_outs(defs, t, &mut args)?
    } else {
        Vec::new()
    };
    scope.aliases.extend(aliases.iter().cloned());
    defs.fill_defaults(&t.generics, &mut args);
    if args.contains(&Ty::Unknown) {
        return None;
    }
    // Each type parameter must be chosen by the types that are not `out`, or
    // determined through an `out` position of a bound or `requires` line.
    let mut known: Vec<bool> = (0..scope.names.len())
        .map(|p| (args.iter().zip(&defs.outs[of])).any(|(a, out)| !out && a.mentions(p)))
        .collect();
    defs.determine_by_outs(&scope.requires, &mut known);
    let chosen = known.iter().all(|&k| k);
    let fns = (t.functions.iter())
        .map(|f| {
            im.functions
                .iter()
                .position(|g| written_name(&g.name) == written_name(&f.name))
        })
        .collect::<Vec<Option<usize>>>();
    // A function has the impl's type parameters (including any implicit
    // function-field parameters) followed by the trait function's own, as
    // `implemented` checks.
    let fn_scopes = (t.functions.iter().enumerate())
        .map(|(fi, f)| {
            let mut fscope = scope.clone();
            let base = fscope.names.len();
            for g in &f.generics {
                fscope.names.push(g.name.clone());
                fscope.invalid.push(false);
                fscope.copy.push(false);
                fscope.discard.push(false);
            }
            for (m, g) in f.generics.iter().enumerate() {
                match defs.bound(base + m, &g.bound, &fscope, &mut Vec::new()) {
                    Bound::None => {}
                    Bound::Copy(q) => fscope.copy[q] = true,
                    Bound::Discard(q) => fscope.discard[q] = true,
                    Bound::Trait(req) => fscope.requires.push(req),
                    Bound::Invalid => fscope.invalid[base + m] = true,
                }
            }
            if let Some(impl_fn_idx) = fns[fi] {
                let impl_fn = &im.functions[impl_fn_idx];
                let sig = &defs.trait_sigs[of][fi];
                let mut env = args.clone();
                env.extend((0..f.generics.len()).map(|m| Ty::Param(base + m)));
                for (p, (_, trait_ty)) in impl_fn.params.iter().zip(&sig.params) {
                    let wanted = trait_ty.subst(&env);
                    defs.bind_implicit(&p.ty, &wanted, &mut fscope);
                }
                if let Some(res) = &impl_fn.result {
                    let wanted = sig.gives.subst(&env);
                    defs.bind_implicit(res, &wanted, &mut fscope);
                }
            }
            fscope
        })
        .collect();
    Some(ImplInfo {
        of,
        scope,
        args,
        fns,
        fn_scopes,
        chosen,
        covered_by: None,
    })
}

/// Whether two implementations of a trait are for some of the same types.
/// Two implementations for different named sizes (such as `u8` and `u16`) may
/// coexist; any other two ranges that share a whole number overlap.
pub(super) fn overlaps(outs: &[bool], a: &ImplInfo, b: &ImplInfo) -> bool {
    let by = a.scope.names.len();
    let mut sol = vec![None; by + b.scope.names.len()];
    (a.args.iter().zip(&b.args).zip(outs))
        .filter(|(_, out)| !**out)
        .all(|((x, y), _)| match (x, y) {
            (Ty::Int(rx), Ty::Int(ry)) => {
                *rx == *ry || (!(rx.is_size() && ry.is_size()) && rx.overlaps(*ry))
            }
            _ => overlap(x, &shifted(y, by), &mut sol),
        })
}

/// Matches a trait implementation's parameter type `pattern` against `given`.
/// When `allow_hold` is true, a range `pattern` matches any range it holds.
fn fit_impl_arg(pattern: &Ty, given: &Ty, sol: &mut [Option<Ty>], allow_hold: bool) -> bool {
    match (pattern, given) {
        (Ty::Int(p), Ty::Int(g)) if allow_hold => *p == *g || p.holds(*g),
        _ => unify(pattern, given, sol),
    }
}

/// Whether `wide` is `narrow` or holds it at every range position when
/// `allow_hold` is true.
fn type_holds(wide: &Ty, narrow: &Ty, allow_hold: bool) -> bool {
    match (wide, narrow) {
        (Ty::Int(w), Ty::Int(n)) if allow_hold => *w == *n || w.holds(*n),
        (Ty::Struct(s, a), Ty::Struct(t, b)) | (Ty::Enum(s, a), Ty::Enum(t, b)) => {
            s == t && a.iter().zip(b).all(|(x, y)| type_holds(x, y, allow_hold))
        }
        (Ty::Tuple(a), Ty::Tuple(b))
        | (Ty::Fn(a), Ty::Fn(b))
        | (Ty::List(a), Ty::List(b))
        | (Ty::Slice(a), Ty::Slice(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| type_holds(x, y, allow_hold))
        }
        (a, b) => a == b,
    }
}

/// Collects every type parameter index occurring anywhere inside `ty`.
fn collect_params(ty: &Ty, out: &mut [bool]) {
    match ty {
        Ty::Param(p) if *p < out.len() => out[*p] = true,
        Ty::Struct(_, args)
        | Ty::Enum(_, args)
        | Ty::Tuple(args)
        | Ty::List(args)
        | Ty::Slice(args)
        | Ty::Array(args, _)
        | Ty::Matrix(args, _)
        | Ty::DynArray(args, _)
        | Ty::Fn(args) => {
            for a in args {
                collect_params(a, out);
            }
        }
        _ => {}
    }
}

/// Whether every type parameter occurring inside `ty` is already marked in `known`.
fn all_params_known(ty: &Ty, known: &[bool]) -> bool {
    match ty {
        Ty::Param(p) => *p >= known.len() || known[*p],
        Ty::Struct(_, args)
        | Ty::Enum(_, args)
        | Ty::Tuple(args)
        | Ty::List(args)
        | Ty::Slice(args)
        | Ty::Array(args, _)
        | Ty::Matrix(args, _)
        | Ty::DynArray(args, _)
        | Ty::Fn(args) => args.iter().all(|a| all_params_known(a, known)),
        _ => true,
    }
}

/// Which type parameters of `sig` appear in a `mut` parameter of `func`.
pub(super) fn mut_type_params(func: &crate::parser::Function, sig: &Signature) -> Vec<bool> {
    let mut in_mut = vec![false; sig.scope.names.len()];
    for (p, (_, ty)) in func.params.iter().zip(&sig.params) {
        if p.mutable {
            collect_params(ty, &mut in_mut);
        }
    }
    in_mut
}

/// Whether `ty` mentions `Ty::Param(param)` in a positive (output/covariant)
/// position when `positive` is true, or negative (input/contravariant) when
/// false.
fn mentions_positive(ty: &Ty, param: usize, positive: bool) -> bool {
    match ty {
        Ty::Param(p) => positive && *p == param,
        Ty::Fn(items) => match items.split_last() {
            Some((ret, args)) => {
                mentions_positive(ret, param, positive)
                    || args.iter().any(|a| mentions_positive(a, param, !positive))
            }
            None => false,
        },
        Ty::Struct(_, args)
        | Ty::Enum(_, args)
        | Ty::Tuple(args)
        | Ty::List(args)
        | Ty::Slice(args)
        | Ty::Array(args, _)
        | Ty::Matrix(args, _)
        | Ty::DynArray(args, _) => args.iter().any(|a| mentions_positive(a, param, positive)),
        _ => false,
    }
}

/// Widens any type parameter in `sol` where `pattern` names that parameter and
/// `found` has a wider range holding the parameter's current range, unless the
/// parameter is in `preserve` and `found` has the same bit width and signedness.
fn widen_pattern(pattern: &Ty, found: &Ty, sol: &mut [Option<Ty>], preserve: &[bool]) -> bool {
    match (pattern, found) {
        (Ty::Param(p), Ty::Int(to)) if *p < sol.len() => {
            if let Some(Ty::Int(from)) = sol[*p]
                && from != *to
                && to.holds(from)
                && !(preserve.get(*p).copied().unwrap_or(false)
                    && from.bits() == to.bits()
                    && from.signed() == to.signed())
            {
                sol[*p] = Some(Ty::Int(*to));
                return true;
            }
            false
        }
        (Ty::Struct(s, a), Ty::Struct(t, b)) | (Ty::Enum(s, a), Ty::Enum(t, b)) if s == t => {
            let mut changed = false;
            for (x, y) in a.iter().zip(b) {
                if widen_pattern(x, y, sol, preserve) {
                    changed = true;
                }
            }
            changed
        }
        (Ty::Tuple(a), Ty::Tuple(b))
        | (Ty::List(a), Ty::List(b))
        | (Ty::Slice(a), Ty::Slice(b))
            if a.len() == b.len() =>
        {
            let mut changed = false;
            for (x, y) in a.iter().zip(b) {
                if widen_pattern(x, y, sol, preserve) {
                    changed = true;
                }
            }
            changed
        }
        _ => false,
    }
}

/// Gives `out` the names the `requires` lines that name a trait use, with
/// where each is: the trait, and the types it is given.
pub(super) fn needs_named(needs: &[Expr], out: &mut impl FnMut(&str, Pos)) {
    fn walk(e: &Expr, out: &mut impl FnMut(&str, Pos)) {
        match e {
            Expr::Name { name, pos } => out(name, *pos),
            Expr::Index { of, index, .. } => {
                walk(of, out);
                walk(index, out);
            }
            Expr::Tuple { items, .. } => items.iter().for_each(|i| walk(i, out)),
            _ => {}
        }
    }
    needs.iter().for_each(|e| walk(e, out));
}

/// Gives `out` the names the bounds of type parameters use, with where each is.
pub(super) fn bounds_named(generics: &[Generic], out: &mut impl FnMut(&str, Pos)) {
    for bound in generics.iter().filter_map(|g| g.bound.as_ref()) {
        type_names_in(bound, out);
    }
}

/// The type with each of its type parameters moved by `by` places.
pub(super) fn shifted(t: &Ty, by: usize) -> Ty {
    match t {
        Ty::Param(i) => Ty::Param(i + by),
        t => t.with_args(t.args().iter().map(|t| shifted(t, by)).collect()),
    }
}

/// How type parameters are written, as in `[W: Sink, X]`, or nothing for none.
fn generics_written(generics: &[Generic]) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let each: Vec<String> = (generics.iter())
        .map(|g| match &g.bound {
            Some(b) => format!("{}: {}", g.name, b.written()),
            None => g.name.clone(),
        })
        .collect();
    format!("[{}]", each.join(", "))
}

/// The type parameters, as an error says what a function has.
fn generics_text(generics: &[Generic], first: bool) -> String {
    match (generics.is_empty(), first) {
        (true, true) => "no type parameters".to_string(),
        (true, false) => "none".to_string(),
        (false, true) => format!("the type parameters `{}`", generics_written(generics)),
        (false, false) => format!("`{}`", generics_written(generics)),
    }
}

/// The place among a trait's functions of the one a call names with the
/// trait. A function of a trait a module defines is written with its module
/// after it, unless the file that is built lists it, and a call names it as
/// the module wrote it.
pub(super) fn trait_function(t: &Trait, name: &str) -> Option<usize> {
    t.functions
        .iter()
        .position(|f| written_name(&f.name) == name)
}

/// Merges two sorted slices of impl indices in ascending source order without
/// allocating.
struct MergeIndices<'a> {
    a: &'a [usize],
    b: &'a [usize],
}

impl Iterator for MergeIndices<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match (self.a.first(), self.b.first()) {
            (Some(&x), Some(&y)) if x <= y => {
                self.a = &self.a[1..];
                Some(x)
            }
            (Some(_), Some(&y)) => {
                self.b = &self.b[1..];
                Some(y)
            }
            (Some(&x), None) => {
                self.a = &self.a[1..];
                Some(x)
            }
            (None, Some(&y)) => {
                self.b = &self.b[1..];
                Some(y)
            }
            (None, None) => None,
        }
    }
}

impl<'a> Defs<'a> {
    /// The other traits the file in which a call is written can name that
    /// have a function the call could mean as well, each with the place of
    /// that function. A call of a function of one trait is not told from
    /// another's when the file lists the trait and not the function, so the
    /// call is written with the trait.
    pub(super) fn rivals(&self, k: usize, name: &str, at: Pos) -> Vec<(usize, usize)> {
        let here = module_of(at);
        let written = written_name(name);
        let in_scope = |t: &Trait| {
            if of_prelude(t.pos) {
                return false;
            }
            let home = module_of(t.pos);
            if home == here {
                return true;
            }
            if here == 0 {
                return self.resolution.modules.get(&home).is_some_and(|m| {
                    m.entry_imported.iter().any(|n| n == &t.name)
                        || m.aliased.iter().any(|(from, _)| from == &t.name)
                });
            }
            self.resolution.modules.get(&here).is_some_and(|m| {
                m.imports
                    .iter()
                    .any(|(_, orig, h)| *h == home && orig == &t.name)
            })
        };
        (0..self.file.traits.len())
            .filter(|&j| j != k && in_scope(&self.file.traits[j]))
            .filter_map(|j| Some((j, trait_function(&self.file.traits[j], written)?)))
            .collect()
    }

    /// What a bound on type parameter `param` requires, among the type
    /// parameters of `scope`. Mistakes go in `errors`.
    pub(super) fn bound(
        &self,
        param: usize,
        bound: &Option<Type>,
        scope: &Scope,
        errors: &mut Vec<Error>,
    ) -> Bound {
        let Some(t) = bound else {
            return Bound::None;
        };
        let name = t.name.as_str();
        if name.is_empty() {
            errors.push(Error::new(t.pos, "this is not a trait"));
            return Bound::Invalid;
        }
        if name == "Copy" || name == "Discard" {
            let target = if t.args.is_empty() {
                param
            } else if t.args.len() != 1 {
                errors.push(Error::new(
                    t.pos,
                    format!("`{name}` takes 1 type, and this gives {}", t.args.len()),
                ));
                return Bound::Invalid;
            } else {
                let arg = &t.args[0];
                if !arg.name.is_empty() && arg.args.is_empty() && arg.written() == arg.name {
                    match scope.names.iter().position(|n| n == &arg.name) {
                        Some(p) => p,
                        None => {
                            errors.push(Error::new(
                                arg.pos,
                                format!(
                                    "`{name}` is asked of a type parameter, and `{}` is not one",
                                    arg.name
                                ),
                            ));
                            return Bound::Invalid;
                        }
                    }
                } else {
                    errors.push(Error::unsupported(
                        arg.pos,
                        &format!("`{name}` asked of anything but a type parameter"),
                    ));
                    return Bound::Invalid;
                }
            };
            return if name == "Copy" {
                Bound::Copy(target)
            } else {
                Bound::Discard(target)
            };
        }
        if let Some(of) = self.trait_at(t.pos, name) {
            let tr = &self.file.traits[of];
            let arity = self.outs[of].len();
            let needed = tr.generics.iter().filter(|g| g.default.is_none()).count();
            if t.args.is_empty() {
                if needed == 1 {
                    let mut types = vec![Ty::Param(param)];
                    if arity > 1 {
                        self.fill_defaults(&tr.generics, &mut types);
                    }
                    return Bound::Trait(Requirement {
                        of,
                        types,
                        check_outs: true,
                    });
                }
                let required_inputs = tr
                    .generics
                    .iter()
                    .zip(&self.outs[of])
                    .filter(|(g, out)| !**out && g.default.is_none())
                    .count();
                if required_inputs == 1 {
                    let mut types = vec![Ty::Param(param)];
                    for (g, out) in tr.generics.iter().zip(&self.outs[of]).skip(1) {
                        if *out {
                            types.push(Ty::Unknown);
                        } else if let Some(d) = &g.default {
                            let resolved = self.resolve(
                                d,
                                &Scope {
                                    names: tr.generics.iter().map(|g| g.name.clone()).collect(),
                                    ..Scope::default()
                                },
                                &mut Vec::new(),
                            );
                            let filled = resolved.subst(&types);
                            types.push(filled);
                        } else {
                            types.push(Ty::Unknown);
                        }
                    }
                    return Bound::Trait(Requirement {
                        of,
                        types,
                        check_outs: false,
                    });
                }
                let takes = if needed == arity {
                    count(arity, "type")
                } else {
                    format!("{needed} to {}", count(arity, "type"))
                };
                errors.push(Error::new(
                    t.pos,
                    format!("`{name}` takes {takes}, and this gives 1"),
                ));
                return Bound::Invalid;
            }
            let valid_arity = t.args.len() >= needed && t.args.len() <= arity;
            if !valid_arity {
                let takes = if needed == arity {
                    count(arity, "type")
                } else {
                    format!("{needed} to {}", count(arity, "type"))
                };
                errors.push(Error::new(
                    t.pos,
                    format!("`{name}` takes {takes}, and this gives {}", t.args.len()),
                ));
                return Bound::Invalid;
            }
            let before = errors.len();
            let mut types: Vec<Ty> = t
                .args
                .iter()
                .map(|a| self.resolve(a, scope, errors))
                .collect();
            if errors.len() > before {
                return Bound::Invalid;
            }
            if types.len() < arity {
                self.fill_defaults(&tr.generics, &mut types);
            }
            return Bound::Trait(Requirement {
                of,
                types,
                check_outs: true,
            });
        }
        let error = if name == "Nat" || name == "Pos" {
            Error::unsupported(t.pos, "a size parameter")
        } else if TRAITS_NOT_BUILT.contains(&name) {
            Error::unsupported(t.pos, &format!("the trait `{name}`"))
        } else if self.is_type(t.pos, name) {
            Error::new(t.pos, format!("`{name}` is not a trait"))
        } else {
            Error::new(t.pos, format!("there is no trait named `{name}`"))
        };
        errors.push(error);
        Bound::Invalid
    }

    /// How many functions the struct `s` holds that its type does not write:
    /// each field of a function type holds one, and each field that holds a
    /// struct that holds functions holds those. `visiting` is the structs being
    /// counted, so that a struct that holds itself counts none for it.
    pub(super) fn implicit_arity(&self, s: usize, visiting: &mut Vec<usize>) -> usize {
        let def = &self.file.structs[s];
        if def.alias.is_some() || visiting.contains(&s) {
            return 0;
        }
        visiting.push(s);
        let own = def.generics.iter().filter(|g| g.name.contains('@')).count();
        let names: Vec<&str> = def.generics.iter().map(|g| g.name.as_str()).collect();
        let held: usize = def
            .fields
            .iter()
            .map(|f| self.implicit_held(&f.ty, &names, visiting))
            .sum();
        visiting.pop();
        own + held
    }

    /// How many functions the structs named in `t` hold, whose type
    /// parameters are `names`.
    fn implicit_held(&self, t: &Type, names: &[&str], visiting: &mut Vec<usize>) -> usize {
        let here = match self.type_at(t.pos, &t.name) {
            Some(Item::Struct(u)) if !names.contains(&t.name.as_str()) && !t.name.is_empty() => {
                self.implicit_arity(u, visiting)
            }
            _ => 0,
        };
        here + t
            .args
            .iter()
            .map(|a| self.implicit_held(a, names, visiting))
            .sum::<usize>()
    }

    /// Adds to `scope` the type parameters that stand for the functions held by
    /// the structs the `types` name, which are not written, and remembers where
    /// each struct is written. A closure may hold owned non-`Copy` values, so
    /// the implicit parameter requires `Copy` only when `copy_struct` names a
    /// non-generic struct that is returned without `take`.
    pub(super) fn add_implicit<'t>(
        &self,
        scope: &mut Scope,
        types: impl Iterator<Item = &'t Type>,
        copy_struct: Option<usize>,
    ) {
        fn visit(defs: &Defs, t: &Type, scope: &mut Scope, copy_struct: Option<usize>) {
            if let Some(Item::Struct(u)) = defs.type_at(t.pos, &t.name)
                && !t.name.is_empty()
                && !scope.names.contains(&t.name)
                && defs.implicit[u] > 0
            {
                let needs_copy = copy_struct == Some(u)
                    && defs.file.structs[u]
                        .generics
                        .iter()
                        .all(|g| g.name.contains('@'));
                scope.implicit_at.insert(t.pos, scope.names.len());
                for k in 0..defs.implicit[u] {
                    scope
                        .names
                        .push(format!("{}@{}", t.name, scope.names.len() + k));
                    scope.invalid.push(false);
                    scope.copy.push(needs_copy);
                    scope.discard.push(true);
                }
            }
            for a in &t.args {
                visit(defs, a, scope, copy_struct);
            }
        }
        for t in types {
            visit(self, t, scope, copy_struct);
        }
    }

    /// Maps each struct holding a function written in `written` to the implicit
    /// type parameters it occupies in `expected`, so an `impl` method signature
    /// resolves to the same type parameters as the `impl` header.
    pub(super) fn bind_implicit(&self, written: &Type, expected: &Ty, scope: &mut Scope) {
        match expected {
            Ty::Struct(u, args) => {
                if let Some(Item::Struct(w)) = self.type_at(written.pos, &written.name)
                    && !written.name.is_empty()
                    && !scope.names.contains(&written.name)
                    && w == *u
                {
                    let held = self.implicit[*u];
                    if held > 0 && args.len() >= held {
                        let tail = &args[args.len() - held..];
                        if let Some(Ty::Param(first)) = tail.first()
                            && tail
                                .iter()
                                .enumerate()
                                .all(|(k, t)| *t == Ty::Param(first + k))
                        {
                            scope.implicit_at.insert(written.pos, *first);
                        }
                    }
                    let explicit = args.len().saturating_sub(held);
                    for (wa, ea) in written.args.iter().zip(&args[..explicit]) {
                        self.bind_implicit(wa, ea, scope);
                    }
                }
            }
            Ty::Enum(_, args)
            | Ty::Tuple(args)
            | Ty::List(args)
            | Ty::Slice(args)
            | Ty::Array(args, _)
            | Ty::Matrix(args, _)
            | Ty::DynArray(args, _)
            | Ty::Fn(args) => {
                for (wa, ea) in written.args.iter().zip(args) {
                    self.bind_implicit(wa, ea, scope);
                }
            }
            _ => {}
        }
    }

    /// The type parameters of a definition, with the bounds and the
    /// `requires` lines that name a trait, with nothing reported.
    pub(super) fn scope(&self, generics: &[Generic], needs: &[Expr]) -> Scope {
        let mut scope = Scope {
            names: generics.iter().map(|g| g.name.clone()).collect(),
            requires: Vec::new(),
            invalid: vec![false; generics.len()],
            copy: vec![false; generics.len()],
            discard: vec![false; generics.len()],
            implicit_at: Map::default(),
            aliases: Vec::new(),
        };
        for (p, g) in generics.iter().enumerate() {
            match self.bound(p, &g.bound, &scope, &mut Vec::new()) {
                Bound::None => {}
                Bound::Copy(q) => scope.copy[q] = true,
                Bound::Discard(q) => scope.discard[q] = true,
                Bound::Trait(req) => scope.requires.push(req),
                Bound::Invalid => scope.invalid[p] = true,
            }
        }
        for (is_copy, p) in self.ownership_needs(needs, &scope, &mut Vec::new()) {
            if is_copy {
                scope.copy[p] = true;
            } else {
                scope.discard[p] = true;
            }
        }
        let mut found = Vec::new();
        for r in self.requirements(needs, &scope, &mut Vec::new()) {
            match r {
                Some(r) => found.push(r),
                None => scope.invalid.iter_mut().for_each(|i| *i = true),
            }
        }
        scope.requires.extend(found);
        scope
    }

    /// The `requires` lines that ask `Copy` or `Discard` of a type parameter
    /// of `scope`: whether each is `Copy`, and the parameter's place. A line
    /// that is not of this form is reported by `requirements`.
    pub(super) fn ownership_needs(
        &self,
        needs: &[Expr],
        scope: &Scope,
        errors: &mut Vec<Error>,
    ) -> Vec<(bool, usize)> {
        let mut found = Vec::new();
        for e in needs {
            let Expr::Index { of, index, .. } = e else {
                continue;
            };
            let Expr::Name { name, .. } = &**of else {
                continue;
            };
            if name != "Copy" && name != "Discard" {
                continue;
            }
            match &**index {
                Expr::Name { name: t, pos } => match scope.names.iter().position(|n| n == t) {
                    Some(p) => found.push((name == "Copy", p)),
                    None => errors.push(Error::new(
                        *pos,
                        format!("`{name}` is asked of a type parameter, and `{t}` is not one"),
                    )),
                },
                other => errors.push(Error::unsupported(
                    other.pos(),
                    &format!("`{name}` asked of anything but a type parameter"),
                )),
            }
        }
        found
    }

    /// What each `requires` line that names a trait requires, among the
    /// type parameters of `scope`. A line that is a mistake gives `None`,
    /// and goes in `errors`.
    pub(super) fn requirements(
        &self,
        needs: &[Expr],
        scope: &Scope,
        errors: &mut Vec<Error>,
    ) -> Vec<Option<Requirement>> {
        self.ownership_needs(needs, scope, errors);
        needs
            .iter()
            .filter(|e| {
                !matches!(e, Expr::Index { of, .. }
                    if matches!(&**of, Expr::Name { name, .. } if name == "Copy" || name == "Discard"))
            })
            .map(|e| {
                let Expr::Index { of, index, .. } = e else {
                    errors.push(Error::unsupported(e.pos(), "a `requires` of this form"));
                    return None;
                };
                let Expr::Name { name, pos } = &**of else {
                    errors.push(Error::unsupported(e.pos(), "a `requires` of this form"));
                    return None;
                };
                let Some(of) = self.trait_at(*pos, name) else {
                    errors.push(if TRAITS_NOT_BUILT.contains(&name.as_str()) {
                        Error::unsupported(*pos, &format!("the trait `{name}`"))
                    } else if self.is_type(*pos, name) {
                        Error::new(*pos, format!("`{name}` is not a trait"))
                    } else {
                        Error::new(*pos, format!("there is no trait named `{name}`"))
                    });
                    return None;
                };
                let given: Vec<&Expr> = match &**index {
                    Expr::Tuple { items, .. } => items.iter().collect(),
                    one => vec![one],
                };
                let tr = &self.file.traits[of];
                let arity = self.outs[of].len();
                let needed = tr.generics.iter().filter(|g| g.default.is_none()).count();
                let valid_arity = given.len() >= needed && given.len() <= arity;
                if !valid_arity {
                    let takes = if needed == arity {
                        count(arity, "type")
                    } else {
                        format!("{needed} to {}", count(arity, "type"))
                    };
                    errors.push(Error::new(
                        *pos,
                        format!("`{name}` takes {takes}, and this gives {}", given.len()),
                    ));
                    return None;
                }
                let before = errors.len();
                let mut types = Vec::new();
                for g in given {
                    let Some(t) = expr_type(g) else {
                        errors.push(Error::new(g.pos(), "this is not a type"));
                        return None;
                    };
                    types.push(self.resolve(&t, scope, errors));
                }
                if errors.len() > before {
                    return None;
                }
                if types.len() < arity {
                    self.fill_defaults(&tr.generics, &mut types);
                }
                Some(Requirement {
                    of,
                    types,
                    check_outs: true,
                })
            })
            .collect()
    }

    /// The types of trait `k` as they are written: one that is what its
    /// default makes it, as the second of `Eq[Tree, Tree]`, is left out.
    pub(super) fn written(&self, k: usize, types: &[Ty]) -> Vec<Ty> {
        let mut written = types.to_vec();
        for (i, j) in self.defaulted(k) {
            if types.get(i) == types.get(j) {
                written[i] = Ty::Unknown;
            }
        }
        written
    }

    /// What an error says of the part of the type that has no implementation,
    /// when the trait is for one type, as `Eq` is for two that are the same.
    pub(super) fn blame(&self, k: usize, types: &[Ty], scope: &Scope) -> String {
        let written = self.written(k, types);
        let alone: Vec<&Ty> = (types.iter().zip(&written))
            .filter(|(_, w)| **w != Ty::Unknown)
            .map(|(t, _)| t)
            .collect();
        match alone.as_slice() {
            [t] => self.because(k, t, scope),
            _ => String::new(),
        }
    }

    /// The end of an error when `find` gave `Found::No`, naming the first
    /// `requires` bound that kept a matching `impl` from being chosen.
    pub(super) fn unmet_impl_bound(&self, k: usize, types: &[Ty], scope: &Scope) -> String {
        let allow_hold = k != self.wrapping && k != self.bounded;
        for &i in &self.impls_of[k] {
            let Some(info) = &self.impls[i] else {
                continue;
            };
            if !info.chosen || info.scope.invalid.contains(&true) {
                continue;
            }
            let mut sol = vec![None; info.scope.names.len()];
            let fits = (info.args.iter().zip(types).zip(&self.outs[k]))
                .filter(|(_, out)| !**out)
                .all(|((pattern, given), _)| fit_impl_arg(pattern, given, &mut sol, allow_hold));
            if !fits {
                continue;
            }
            if !info.scope.requires.is_empty() {
                self.complete_outs_with(
                    &info.scope.requires,
                    &mut sol,
                    scope,
                    &mut Vec::new(),
                    false,
                );
            }
            for r in &info.scope.requires {
                let needed: Vec<Ty> = r.types.iter().map(|t| t.partial(&sol)).collect();
                if needed
                    .iter()
                    .zip(&self.outs[r.of])
                    .any(|(t, out)| !out && t.unknown())
                {
                    continue;
                }
                if matches!(
                    self.meets_requirement(r, &needed, scope, &mut Vec::new()),
                    Found::No
                ) {
                    if r.check_outs
                        && let Found::Yes(all, _) = self.find(r.of, &needed, scope, &mut Vec::new())
                        && let Some(((found, expected), _)) = all
                            .iter()
                            .zip(&needed)
                            .zip(&self.outs[r.of])
                            .enumerate()
                            .find(|(idx, ((a, b), out))| {
                                **out && !self.out_matches(r.of, *idx, a, b)
                            })
                            .map(|(_, item)| item)
                    {
                        return format!(
                            ", as `{}` for {} has `{}`, where `{}` needs `{}`",
                            self.file.traits[r.of].name,
                            self.types_of(r.of, &needed, scope),
                            self.text(found, scope),
                            self.file.traits[k].name,
                            self.text(expected, scope),
                        );
                    }
                    let because = self.blame(r.of, &needed, scope);
                    return format!(
                        ", as {} has no implementation of `{}`{because}",
                        self.types_of(r.of, &needed, scope),
                        self.file.traits[r.of].name
                    );
                }
            }
        }
        self.unmet_ownership_bound(k, types, scope)
    }

    /// The `Copy` or `Discard` bound that kept a matching `impl` from being
    /// chosen, if any.
    pub(super) fn unmet_ownership_bound(&self, k: usize, types: &[Ty], scope: &Scope) -> String {
        let allow_hold = k != self.wrapping && k != self.bounded;
        for &i in &self.impls_of[k] {
            let Some(info) = &self.impls[i] else {
                continue;
            };
            if !info.chosen || info.scope.invalid.contains(&true) {
                continue;
            }
            let mut sol = vec![None; info.scope.names.len()];
            let fits = (info.args.iter().zip(types).zip(&self.outs[k]))
                .filter(|(_, out)| !**out)
                .all(|((pattern, given), _)| fit_impl_arg(pattern, given, &mut sol, allow_hold));
            if !fits {
                continue;
            }
            if !info.scope.requires.is_empty() {
                self.complete_outs_with(
                    &info.scope.requires,
                    &mut sol,
                    scope,
                    &mut Vec::new(),
                    false,
                );
            }
            for (p, &need_copy) in info.scope.copy.iter().enumerate() {
                if need_copy
                    && let Some(ty) = &sol[p]
                    && !ty.unknown()
                    && !super::ownership::has_copy(self, scope, ty)
                {
                    return format!(
                        ", as `{}` has no implementation of `Copy`",
                        self.text(ty, scope)
                    );
                }
            }
            for (p, &need_discard) in info.scope.discard.iter().enumerate() {
                if need_discard
                    && let Some(ty) = &sol[p]
                    && !ty.unknown()
                    && !super::ownership::has_discard(self, scope, ty)
                {
                    return format!(
                        ", as `{}` has no implementation of `Discard`",
                        self.text(ty, scope)
                    );
                }
            }
        }
        String::new()
    }

    /// The trait's types other than its `out` ones, as an error names them.
    pub(super) fn types_of(&self, k: usize, types: &[Ty], scope: &Scope) -> String {
        let shown: Vec<String> = (self.written(k, types).iter().zip(&self.outs[k]))
            .filter(|(t, out)| !**out && **t != Ty::Unknown)
            .map(|(t, _)| self.text(t, scope))
            .collect();
        let shown: Vec<&str> = shown.iter().map(String::as_str).collect();
        names(&shown)
    }

    /// The implementation of trait `k` for `types`, among the type
    /// parameters of `scope`. Only the types that are not `out` are read.
    pub(super) fn find(
        &self,
        k: usize,
        types: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
    ) -> Found {
        let mut local = Map::default();
        let mut hit_cycle = false;
        self.find_in(k, types, scope, stack, &mut local, &mut hit_cycle)
    }

    fn scope_has_ground_req(&self, scope: &Scope) -> bool {
        scope.requires.iter().any(|r| {
            r.types
                .iter()
                .zip(&self.outs[r.of])
                .filter(|(_, out)| !**out)
                .all(|(t, _)| t.is_ground())
        })
    }

    fn candidate_impls(&self, k: usize, types: &[Ty]) -> MergeIndices<'_> {
        if !self.cache_ready {
            return MergeIndices {
                a: &self.impls_of[k],
                b: &[],
            };
        }
        let idx = &self.impl_index[k];
        match idx.first_in.and_then(|pos| types.get(pos)) {
            Some(t) => match impl_head(t) {
                Some(head) => MergeIndices {
                    a: idx.by_head.get(&head).map(Vec::as_slice).unwrap_or(&[]),
                    b: &idx.wildcard,
                },
                None if matches!(t, Ty::Flex(_)) => MergeIndices {
                    a: idx
                        .by_head
                        .get(&ImplHead::Int)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                    b: &idx.wildcard,
                },
                None if matches!(t, Ty::Param(_)) => MergeIndices {
                    a: &idx.wildcard,
                    b: &[],
                },
                None => MergeIndices {
                    a: &self.impls_of[k],
                    b: &[],
                },
            },
            None => MergeIndices {
                a: &self.impls_of[k],
                b: &[],
            },
        }
    }

    fn find_in(
        &self,
        k: usize,
        types: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
        local: &mut Map<(usize, Vec<Ty>), Found>,
        hit_cycle: &mut bool,
    ) -> Found {
        let outs = &self.outs[k];
        let given: Vec<Ty> = (types.iter().zip(outs))
            .filter(|(_, out)| !**out)
            .map(|(t, _)| t.clone())
            .collect();
        let explained = |t: &Ty| {
            *t == Ty::Unknown || (0..scope.names.len()).any(|p| scope.invalid[p] && t.mentions(p))
        };
        if given.iter().any(explained) {
            return Found::Unknown;
        }
        let allow_hold = k != self.wrapping && k != self.bounded;
        for r in scope.requires.iter().filter(|r| r.of == k) {
            let same = (r.types.iter().zip(types).zip(outs))
                .filter(|(_, out)| !**out)
                .all(|((a, b), _)| type_holds(a, b, allow_hold));
            if same {
                return Found::Yes(r.types.clone(), By::Bound);
            }
        }
        let key = (k, given);
        let ground = key.1.iter().all(Ty::is_ground);
        let use_global = self.cache_ready
            && ground
            && (scope.requires.is_empty() || !self.scope_has_ground_req(scope));
        let use_local = !use_global && !key.1.iter().any(Ty::has_flex_or_unknown);
        if use_global {
            if let Some(cached) = self.find_cache.borrow().get(&key) {
                return cached.clone();
            }
        } else if use_local && let Some(cached) = local.get(&key) {
            return cached.clone();
        }
        if stack.contains(&key) {
            *hit_cycle = true;
            // A type that holds itself through a `List` is given a trait when
            // its parts are, itself among them, as the trait is a function
            // that calls itself.
            return match self.given_parts(k, &key.1) {
                Some(_) => Found::Yes(types.to_vec(), By::Given),
                None => Found::No,
            };
        }
        if stack.len() >= 256 {
            *hit_cycle = true;
            return Found::No;
        }
        stack.push(key);
        let mut child_cycle = false;
        let found = self.find_impl_in(k, types, scope, stack, local, &mut child_cycle);
        let key = stack.pop().expect("pushed");
        if child_cycle && !stack.is_empty() {
            *hit_cycle = true;
        } else {
            let out_independent =
                !self.outs[k].contains(&true) || !matches!(found, Found::Yes(_, By::Given));
            if out_independent {
                if use_global {
                    self.find_cache.borrow_mut().insert(key, found.clone());
                } else if use_local {
                    local.insert(key, found.clone());
                }
            }
        }
        found
    }

    fn find_impl_in(
        &self,
        k: usize,
        types: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
        local: &mut Map<(usize, Vec<Ty>), Found>,
        hit_cycle: &mut bool,
    ) -> Found {
        crate::work::trait_search();
        let allow_hold = k != self.wrapping && k != self.bounded;
        let mut found: Vec<(usize, Vec<Ty>, Vec<Ty>)> = Vec::new();
        'impls: for i in self.candidate_impls(k, types) {
            let Some(info) = &self.impls[i] else {
                continue;
            };
            if !info.chosen {
                continue;
            }
            let mut sol = vec![None; info.scope.names.len()];
            let fits = (info.args.iter().zip(types).zip(&self.outs[k]))
                .filter(|(_, out)| !**out)
                .all(|((pattern, given), _)| fit_impl_arg(pattern, given, &mut sol, allow_hold));
            if !fits {
                continue;
            }
            if info.scope.invalid.contains(&true) {
                return Found::Unknown;
            }
            if !info.scope.requires.is_empty() {
                for _ in 0..=sol.len() * 4 {
                    let mut changed = false;
                    let mut failed: Option<Found> = None;
                    for r in &info.scope.requires {
                        let outs = &self.outs[r.of];
                        let req_types: Vec<Ty> = (r.types.iter().zip(outs))
                            .map(|(t, out)| if *out { Ty::Unknown } else { t.solved(&sol) })
                            .collect();
                        if (req_types.iter().zip(outs)).any(|(t, out)| !out && t.unknown()) {
                            continue;
                        }
                        match self.find_in(r.of, &req_types, scope, stack, local, hit_cycle) {
                            Found::Yes(all, _) => {
                                for (pattern, found_ty) in r.types.iter().zip(&all) {
                                    if widen_pattern(pattern, found_ty, &mut sol, &[]) {
                                        changed = true;
                                    }
                                }
                                for ((pattern, found_ty), out) in r.types.iter().zip(&all).zip(outs)
                                {
                                    if *out {
                                        let before = sol.clone();
                                        unify(pattern, found_ty, &mut sol);
                                        if sol != before {
                                            changed = true;
                                        }
                                    }
                                }
                            }
                            other => {
                                if failed.is_none() {
                                    failed = Some(other);
                                }
                            }
                        }
                    }
                    if !changed {
                        if let Some(early) = failed {
                            match early {
                                Found::No => continue 'impls,
                                other => return other,
                            }
                        }
                        break;
                    }
                }
            }
            if sol.iter().any(Option::is_none) {
                continue 'impls;
            }
            let sol: Vec<Ty> = sol.into_iter().map(|t| t.expect("solved")).collect();
            for r in &info.scope.requires {
                let needed: Vec<Ty> = r.types.iter().map(|t| t.subst(&sol)).collect();
                match self.meets_requirement_in(r, &needed, scope, stack, local, hit_cycle) {
                    Found::Yes(..) => {}
                    Found::No => continue 'impls,
                    other => return other,
                }
            }
            for (p, &need_copy) in info.scope.copy.iter().enumerate() {
                if need_copy && !super::ownership::has_copy(self, scope, &sol[p]) {
                    continue 'impls;
                }
            }
            for (p, &need_discard) in info.scope.discard.iter().enumerate() {
                if need_discard && !super::ownership::has_discard(self, scope, &sol[p]) {
                    continue 'impls;
                }
            }
            let all = info.args.iter().map(|t| t.subst(&sol)).collect();
            found.push((i, all, sol));
        }
        if found.len() > 1 {
            // Among implementations for different sizes that all hold a range,
            // the one for the size the range is kept at is used.
            let is_range_holder = |i: usize| {
                let info = self.impls[i].as_ref().expect("known");
                let mut any_int = false;
                let all_holder = (info.args.iter().zip(types).zip(&self.outs[k]))
                    .filter(|(_, out)| !**out)
                    .all(|((pattern, given), _)| match (pattern, given) {
                        (Ty::Int(p), Ty::Int(g)) => {
                            any_int = true;
                            *p == *g || *p == g.holder()
                        }
                        _ => true,
                    });
                any_int && all_holder
            };
            let is_wider_range = |i: usize| {
                let info = self.impls[i].as_ref().expect("known");
                (info.args.iter().zip(types).zip(&self.outs[k]))
                    .filter(|(_, out)| !**out)
                    .any(|((pattern, given), _)| match (pattern, given) {
                        (Ty::Int(p), Ty::Int(g)) => *p != *g && *p != g.holder(),
                        _ => false,
                    })
            };
            if found.iter().any(|(i, ..)| is_range_holder(*i)) {
                found.retain(|(i, ..)| !is_wider_range(*i));
            }
        }
        if found.len() > 1 {
            // Of impls that all fit, the one that is for fewer types than
            // each of the others, and is written in the module of its trait
            // or of one of its types, is the one that is used.
            let mut most = None;
            for a in 0..found.len() {
                let mut beats_all = true;
                for b in 0..found.len() {
                    if a != b && !self.more_specific(found[a].0, found[b].0, stack) {
                        beats_all = false;
                        break;
                    }
                }
                if beats_all {
                    most = Some(a);
                    break;
                }
            }
            match most {
                Some(a) if self.written_with(found[a].0, k) => {
                    let (i, all, sol) = found.swap_remove(a);
                    return Found::Yes(all, By::Impl(i, sol));
                }
                _ => return Found::Two(found[0].0, found[1].0),
            }
        }
        if let Some((i, all, sol)) = found.pop() {
            // The parameters of a function are read from a request only when
            // each is read from a text, or is the one read from the body.
            if self.from_request == Some(k) && self.request_fault(&types[0]).is_some() {
                return Found::No;
            }
            return Found::Yes(all, By::Impl(i, sol));
        }
        if k == self.function {
            return self.function_given(types);
        }
        // `Eq`, `Ord`, and `Fmt` of a range of more than 64 bits are lowered
        // where they are written, as no 128-bit size is written in the prelude.
        if (k == self.eq || k == self.ord() || k == self.fmt)
            && (types.iter().zip(&self.outs[k]))
                .filter(|(_, out)| !**out)
                .all(|(t, _)| matches!(t, Ty::Int(r) if r.wide()))
        {
            let sized: Vec<Ty> = types
                .iter()
                .map(|t| match t {
                    Ty::Int(r) if r.wide() => Ty::Int(if r.signed() { Int::I64 } else { Int::U64 }),
                    other => other.clone(),
                })
                .collect();
            if let Found::Yes(_, by) = self.find_impl_in(k, &sized, scope, stack, local, hit_cycle)
            {
                return Found::Yes(types.to_vec(), by);
            }
        }
        match self.given_parts(k, types) {
            Some(parts) => self.given_in(k, types, &parts, scope, stack, local, hit_cycle),
            None => Found::No,
        }
    }

    /// Whether impl `of_idx` stands for every concrete type that fits impl
    /// `for_idx`: its non-`out` type pattern unifies with `for_idx`'s, and
    /// every trait bound, `requires` clause, `Copy`, and `Discard` constraint
    /// of `of_idx` is satisfied under `for_idx`'s scope.
    pub(super) fn impl_stands_for(
        &self,
        of_idx: usize,
        for_idx: usize,
        stack: &mut Vec<(usize, Vec<Ty>)>,
    ) -> bool {
        let (Some(of), Some(for_)) = (&self.impls[of_idx], &self.impls[for_idx]) else {
            return false;
        };
        let mut sol = vec![None; of.scope.names.len()];
        let fits = (of.args.iter().zip(&for_.args))
            .zip(&self.outs[of.of])
            .filter(|(_, out)| !**out)
            .all(|((pattern, given), _)| unify(pattern, given, &mut sol));
        if !fits {
            return false;
        }
        if !of.scope.requires.is_empty() {
            for _ in 0..=sol.len() * 4 {
                let mut changed = false;
                let mut failed = false;
                for r in &of.scope.requires {
                    let outs = &self.outs[r.of];
                    let req_types: Vec<Ty> = (r.types.iter().zip(outs))
                        .map(|(t, out)| if *out { Ty::Unknown } else { t.solved(&sol) })
                        .collect();
                    if (req_types.iter().zip(outs)).any(|(t, out)| !out && t.unknown()) {
                        continue;
                    }
                    match self.find(r.of, &req_types, &for_.scope, stack) {
                        Found::Yes(all, _) => {
                            for ((pattern, found_ty), out) in r.types.iter().zip(&all).zip(outs) {
                                if *out {
                                    let before = sol.clone();
                                    unify(pattern, found_ty, &mut sol);
                                    if sol != before {
                                        changed = true;
                                    }
                                }
                            }
                        }
                        _ => {
                            failed = true;
                        }
                    }
                }
                if !changed {
                    if failed {
                        return false;
                    }
                    break;
                }
            }
        }
        if sol.iter().any(Option::is_none) {
            return false;
        }
        let sol: Vec<Ty> = sol.into_iter().map(|t| t.expect("solved")).collect();
        for r in &of.scope.requires {
            let needed: Vec<Ty> = r.types.iter().map(|t| t.subst(&sol)).collect();
            match self.meets_requirement(r, &needed, &for_.scope, stack) {
                Found::Yes(..) => {}
                _ => return false,
            }
        }
        for (p, &need_copy) in of.scope.copy.iter().enumerate() {
            if need_copy && !super::ownership::has_copy(self, &for_.scope, &sol[p]) {
                return false;
            }
        }
        for (p, &need_discard) in of.scope.discard.iter().enumerate() {
            if need_discard && !super::ownership::has_discard(self, &for_.scope, &sol[p]) {
                return false;
            }
        }
        true
    }

    /// Whether impl `of_idx`'s non-`out` type pattern unifies with `for_idx`'s.
    fn type_stands(&self, of_idx: usize, for_idx: usize) -> bool {
        let (Some(of), Some(for_)) = (&self.impls[of_idx], &self.impls[for_idx]) else {
            return false;
        };
        let mut sol = vec![None; of.scope.names.len()];
        (of.args.iter().zip(&for_.args))
            .zip(&self.outs[of.of])
            .filter(|(_, out)| !**out)
            .all(|((pattern, given), _)| unify(pattern, given, &mut sol))
    }

    /// Whether impl `a` is for fewer types than impl `b`: either `b`'s type
    /// pattern strictly stands for `a`'s, or both have equally general type
    /// patterns and `b`'s bounds are strictly implied by `a`'s.
    pub(super) fn more_specific(
        &self,
        a: usize,
        b: usize,
        stack: &mut Vec<(usize, Vec<Ty>)>,
    ) -> bool {
        let b_covers_a = self.type_stands(b, a);
        let a_covers_b = self.type_stands(a, b);
        if b_covers_a && !a_covers_b {
            return true;
        }
        if !b_covers_a || !a_covers_b {
            return false;
        }
        self.impl_stands_for(b, a, stack) && !self.impl_stands_for(a, b, stack)
    }

    /// Whether impl `i` of trait `k` is written in the module of the trait,
    /// or of one of the structs or enums it is for, as an import never changes
    /// which impl a call uses.
    fn written_with(&self, i: usize, k: usize) -> bool {
        let here = module_of(self.file.impls[i].pos);
        if here == module_of(self.file.traits[k].pos) {
            return true;
        }
        let Some(info) = &self.impls[i] else {
            return false;
        };
        let defined_here = |t: &Ty| match t {
            Ty::Struct(s, _) => module_of(self.file.structs[*s].pos) == here,
            Ty::Enum(e, _) => module_of(self.file.enums[*e].pos) == here,
            Ty::Named(f) => module_of(self.file.functions[*f].pos) == here,
            _ => false,
        };
        fn any_part(t: &Ty, f: &dyn Fn(&Ty) -> bool) -> bool {
            f(t) || t.args().iter().any(|a| any_part(a, f))
        }
        info.args.iter().any(|t| any_part(t, &defined_here))
    }

    /// The implementation of `Function` given to `types`, whose first is the
    /// type of a function's name: it is given when the function has a struct
    /// of its arguments, which is the second type, and the third is what the
    /// function gives.
    fn function_given(&self, types: &[Ty]) -> Found {
        let Ty::Named(f) = &types[0] else {
            return Found::No;
        };
        match self.args_of(*f) {
            Some(s) => Found::Yes(
                vec![
                    types[0].clone(),
                    Ty::Struct(s, Vec::new()),
                    self.signatures[*f].gives.clone(),
                ],
                By::Given,
            ),
            None => Found::No,
        }
    }

    /// The struct that holds the arguments of function `f`, if one was made
    /// for it.
    pub(super) fn args_of(&self, f: usize) -> Option<usize> {
        let pos = self.file.functions[f].pos;
        let (_, made, _) = self.file.args.iter().find(|(at, ..)| *at == pos)?;
        self.file
            .structs
            .iter()
            .position(|s| s.name == *made && module_of(s.pos) == module_of(pos))
    }

    /// The comment noted for the item called `key`, which is the empty text
    /// when it has none.
    pub(super) fn note_of(&self, key: &str) -> &str {
        (self.file.abouts.iter())
            .find(|(name, _)| name == key)
            .map_or("", |(_, about)| about.as_str())
    }

    /// The comment on function `f`, if it was noted.
    pub(super) fn about_of(&self, f: usize) -> &str {
        let pos = self.file.functions[f].pos;
        (self.file.args.iter())
            .find(|(at, ..)| *at == pos)
            .map_or("", |(.., about)| about.as_str())
    }

    /// The parts of the type of trait `k` whose implementations a given one
    /// writes it with, if the trait is one a type is given automatically
    /// and the type is one it is given to, and nothing takes it away: the
    /// fields of a struct, what the cases of an enum hold, and the elements
    /// of a tuple. A `str` is given `Repr`, `Eq`, `Ord`, and `Hash`, and `()` each of
    /// the four, which have no parts, and a whole number and a list `Hash`.
    fn given_parts(&self, k: usize, types: &[Ty]) -> Option<Vec<Ty>> {
        if k == self.bounded {
            return match types[0].strip_unit() {
                Ty::Int(t) if !t.is_empty() => Some(Vec::new()),
                Ty::Float(_) => Some(Vec::new()),
                _ => None,
            };
        }
        if k == self.convert() {
            if let [Ty::Unit(from_inner, from_dim), Ty::Unit(to_inner, to_dim)] = types
                && from_dim != to_dim
                && let Some((num, den)) = scale_ratio(from_dim, to_dim, &self.resolved_units)
            {
                match (from_inner.as_ref(), to_inner.as_ref()) {
                    (Ty::Float(a), Ty::Float(b)) if a == b => return Some(Vec::new()),
                    (Ty::Int(a), Ty::Int(b)) if den == 1 => {
                        if let Some(scaled) = a.scale_exact(num)
                            && b.holds(scaled)
                        {
                            return Some(Vec::new());
                        }
                    }
                    _ => {}
                }
            }
            let Ty::Enum(e, args) = &types[1] else {
                return None;
            };
            return (!self.withouts.contains(&(k, Def::Enum(*e)))
                && self.holding(*e, args, &types[0]).len() == 1)
                .then(Vec::new);
        }
        if self.from_text == Some(k) {
            return match &types[0] {
                Ty::Text | Ty::Int(_) => Some(Vec::new()),
                Ty::Enum(e, _) if *e == self.boolean => Some(Vec::new()),
                _ => None,
            };
        }
        if self.random == Some(k) {
            let taken = |d: Def| self.withouts.contains(&(k, d));
            return match &types[0] {
                Ty::Int(t) if !t.wide() => Some(Vec::new()),
                Ty::Float(_) | Ty::Nothing => Some(Vec::new()),
                // A proof field holds of the values a struct is built with,
                // which values drawn one by one need not be.
                Ty::Struct(s, args)
                    if !taken(Def::Struct(*s))
                        && self.data_fields(*s).len() == self.file.structs[*s].fields.len() =>
                {
                    Some(self.data_types(*s, args))
                }
                Ty::Enum(e, args) if !taken(Def::Enum(*e)) => (self.cases[*e].iter().flatten())
                    .map(|t| Some(t.subst(args)))
                    .collect(),
                Ty::Tuple(items) => Some(items.clone()),
                _ => None,
            };
        }
        if self.serialize == Some(k) {
            let taken = |d: Def| self.withouts.contains(&(k, d));
            return match &types[0] {
                Ty::Text | Ty::Nothing | Ty::Int(_) | Ty::Float(_) => Some(Vec::new()),
                Ty::List(of) => Some(vec![of[0].clone()]),
                Ty::Struct(s, args) if !taken(Def::Struct(*s)) => Some(self.data_types(*s, args)),
                Ty::Enum(e, args) if !taken(Def::Enum(*e)) => (self.cases[*e].iter().flatten())
                    .map(|t| Some(t.subst(args)))
                    .collect(),
                Ty::Tuple(items) => Some(items.clone()),
                _ => None,
            };
        }
        if self.deserialize == Some(k) || self.describe == Some(k) {
            let taken = |d: Def| self.withouts.contains(&(k, d));
            return match &types[0] {
                Ty::Text | Ty::Nothing | Ty::Int(_) | Ty::Float(_) => Some(Vec::new()),
                Ty::List(of) => Some(vec![of[0].clone()]),
                Ty::Struct(s, args) if !taken(Def::Struct(*s)) => Some(self.data_types(*s, args)),
                Ty::Enum(e, args) if !taken(Def::Enum(*e)) => (self.cases[*e].iter().flatten())
                    .map(|t| Some(t.subst(args)))
                    .collect(),
                Ty::Tuple(items) => Some(items.clone()),
                _ => None,
            };
        }
        if k != self.fmt && k != self.repr && k != self.eq && k != self.ord() && k != self.hash() {
            return None;
        }
        let taken = |d: Def| self.withouts.contains(&(k, d));
        match &types[0] {
            Ty::Text if k != self.fmt => Some(Vec::new()),
            Ty::Nothing => Some(Vec::new()),
            Ty::Int(_) if k == self.hash() => Some(Vec::new()),
            Ty::Unit(inner, _) if k != self.hash() || matches!(inner.as_ref(), Ty::Int(_)) => {
                Some(Vec::new())
            }
            Ty::List(of) if k == self.hash() => Some(vec![of[0].clone()]),
            Ty::List(of) | Ty::Slice(of)
                if k == self.fmt || k == self.repr || k == self.eq || k == self.ord() =>
            {
                Some(vec![of[0].clone()])
            }
            Ty::Struct(s, args) if !taken(Def::Struct(*s)) => Some(self.data_types(*s, args)),
            Ty::Enum(e, args) if !taken(Def::Enum(*e)) => (self.cases[*e].iter().flatten())
                .map(|t| Some(t.subst(args)))
                .collect(),
            Ty::Tuple(items) => Some(items.clone()),
            Ty::Array(of, _) if k == self.fmt || k == self.repr || k == self.eq => {
                Some(vec![of[0].clone()])
            }
            _ => None,
        }
    }

    /// The trait `Ord`, which the prelude defines.
    pub(super) fn ord(&self) -> usize {
        self.ord
    }

    /// The trait `Hash`, which the prelude defines.
    pub(super) fn hash(&self) -> usize {
        self.hash
    }

    /// The trait `Convert`, which the prelude defines.
    pub(super) fn convert(&self) -> usize {
        self.convert
    }

    /// The names of the cases of enum `e`, with the types `args`, that hold a `t`.
    pub(super) fn holding(&self, e: usize, args: &[Ty], t: &Ty) -> Vec<&str> {
        (self.file.enums[e].cases.iter().zip(&self.cases[e]))
            .filter(|(_, held)| held.as_ref().is_some_and(|h| h.subst(args) == *t))
            .map(|(case, _)| case.name.as_str())
            .collect()
    }

    /// The implementation of trait `k` given to `types`, whose parts are
    /// `parts`: it is given when each part has it, and, for `Fmt`, which
    /// writes what `Repr` writes, when the type has `Repr`.
    #[allow(clippy::too_many_arguments)]
    fn given_in(
        &self,
        k: usize,
        types: &[Ty],
        parts: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
        local: &mut Map<(usize, Vec<Ty>), Found>,
        hit_cycle: &mut bool,
    ) -> Found {
        for part in parts {
            match self.meets_in(k, part, scope, stack, local, hit_cycle) {
                Found::Yes(..) => {}
                other => return other,
            }
        }
        if k == self.fmt && !matches!(types[0], Ty::Unit(..)) {
            match self.meets_in(self.repr, &types[0], scope, stack, local, hit_cycle) {
                Found::Yes(..) => {}
                other => return other,
            }
        }
        Found::Yes(types.to_vec(), By::Given)
    }

    /// The copy that runs function `fi` of trait `k` for `types`, which hold
    /// no type parameter, and the trait's types, `out` ones included, or none
    /// when a type is still unknown (as from a `hole(name)`), or `Err((a, b))`
    /// when two implementations both fit at concrete instantiation.
    pub(super) fn try_chosen_checked(
        &self,
        k: usize,
        fi: usize,
        types: Vec<Ty>,
        own: Vec<Ty>,
    ) -> ChosenResult {
        if k != self.convert() && types.len() == 1 && matches!(types[0], Ty::Unit(..)) {
            let stripped = vec![types[0].strip_unit().clone()];
            return self.try_chosen_checked(k, fi, stripped, own);
        }
        let (all, by) = match self.find(k, &types, &Scope::default(), &mut Vec::new()) {
            Found::Yes(all, by) => (all, by),
            Found::Unknown => return Ok(None),
            Found::Two(a, b) => return Err((a, b)),
            Found::No => unreachable!("checked"),
        };
        let instance = match by {
            By::Impl(i, mut args) => {
                args.extend(own);
                Instance {
                    template: Template::Impl(i, fi),
                    args,
                }
            }
            By::Given => Instance {
                template: Template::Given(k, fi),
                args: types.into_iter().chain(own).collect(),
            },
            By::Bound => unreachable!("a copy has no type parameter"),
        };
        Ok(Some((instance, all)))
    }

    /// The copy that runs function `fi` of trait `k` for `types`, which hold
    /// no type parameter, and the trait's types, `out` ones included, or none
    /// when a type is still unknown (as from a `hole(name)`).
    pub(super) fn try_chosen(
        &self,
        k: usize,
        fi: usize,
        types: Vec<Ty>,
        own: Vec<Ty>,
    ) -> Option<(Instance, Vec<Ty>)> {
        self.try_chosen_checked(k, fi, types, own).expect("checked")
    }

    /// The copy that runs function `fi` of trait `k` for `types`, which hold
    /// no type parameter, and the trait's types, `out` ones included.
    pub(super) fn chosen(
        &self,
        k: usize,
        fi: usize,
        types: Vec<Ty>,
        own: Vec<Ty>,
    ) -> (Instance, Vec<Ty>) {
        self.try_chosen(k, fi, types, own).expect("checked")
    }

    /// The copies a copy of a given implementation runs: for `Fmt`, the
    /// `Repr` of its type, and for `Repr`, `Eq`, and `Ord`, that of each part.
    pub(super) fn given_calls(&self, k: usize, fi: usize, types: &[Ty]) -> Vec<Instance> {
        if k == self.function {
            // `call` runs the function it is given.
            return match (&types[0], fi) {
                (Ty::Named(f), 2) => vec![Instance {
                    template: Template::Free(*f),
                    args: Vec::new(),
                }],
                _ => Vec::new(),
            };
        }
        if self.serialize == Some(k) {
            return self.serialize_calls(&types[0], &types[1]);
        }
        if self.deserialize == Some(k) {
            return self.deserialize_calls(&types[0], &types[1]);
        }
        if self.describe == Some(k) {
            return self.describe_calls(&types[0], &types[1]);
        }
        if self.random == Some(k) {
            return self.random_calls(&types[0]);
        }
        let run = |k: usize, t: &Ty| self.chosen(k, 0, vec![t.clone()], Vec::new()).0;
        if k == self.fmt {
            vec![run(self.repr, &types[0])]
        } else {
            let parts = self.given_parts(k, types).expect("given");
            parts.iter().map(|p| run(k, p)).collect()
        }
    }

    /// The copies a copy of the `Serialize` given to `t` runs for a writer of
    /// type `w`: the `Serialize` of each part, and the functions of the
    /// writer's `Writer` that the shape of `t` is written with.
    fn serialize_calls(&self, t: &Ty, w: &Ty) -> Vec<Instance> {
        let serialize = self
            .serialize
            .expect("a program that writes has the module");
        let writer = self.writer.expect("a program that writes has the module");
        let names: &[&str] = match t {
            Ty::Int(i) if i.signed() => &["signed"],
            Ty::Int(_) => &["unsigned"],
            Ty::Float(_) => &["floating"],
            Ty::Text => &["text"],
            Ty::Nothing => &["nothing"],
            Ty::Tuple(_) => &["tuple", "end_tuple"],
            Ty::Struct(..) => &["structure", "field", "end_structure"],
            Ty::List(_) => &["sequence", "end_sequence"],
            Ty::Enum(e, _) if *e == self.boolean => &["boolean"],
            Ty::Enum(e, _) if *e == self.option => &["present", "absent"],
            _ => &["case"],
        };
        let mut out: Vec<Instance> = names
            .iter()
            .filter_map(|name| trait_function(&self.file.traits[writer], name))
            .map(|at| self.chosen(writer, at, vec![w.clone()], Vec::new()).0)
            .collect();
        let parts = self
            .given_parts(serialize, std::slice::from_ref(t))
            .expect("given");
        out.extend(parts.iter().map(|p| {
            self.chosen(serialize, 0, vec![p.clone()], vec![w.clone()])
                .0
        }));
        out
    }

    /// The copies a copy of the `Describe` given to `t` runs for a describer
    /// of type `d`: the `Describe` of each part, and the functions of the
    /// describer's `Describer` that the shape of `t` is described with.
    fn describe_calls(&self, t: &Ty, d: &Ty) -> Vec<Instance> {
        let describe = self
            .describe
            .expect("a program that describes has the module");
        let describer = self
            .describer
            .expect("a program that describes has the module");
        let names: &[&str] = match t {
            Ty::Int(i) if i.signed() => &["signed"],
            Ty::Int(_) => &["unsigned"],
            Ty::Float(_) => &["floating"],
            Ty::Text => &["text"],
            Ty::Nothing => &["nothing"],
            Ty::Tuple(_) => &["tuple", "end_tuple"],
            Ty::Struct(..) => &["structure", "field", "end_structure"],
            Ty::List(_) => &["sequence", "end_sequence"],
            Ty::Enum(e, _) if *e == self.boolean => &["boolean"],
            Ty::Enum(e, _) if *e == self.option => &["optional", "end_optional"],
            _ => &["enumeration", "case", "end_case", "end_enumeration"],
        };
        let mut out: Vec<Instance> = names
            .iter()
            .filter_map(|name| trait_function(&self.file.traits[describer], name))
            .map(|at| self.chosen(describer, at, vec![d.clone()], Vec::new()).0)
            .collect();
        let parts = self
            .given_parts(describe, std::slice::from_ref(t))
            .expect("given");
        out.extend(
            parts
                .iter()
                .map(|p| self.chosen(describe, 0, vec![p.clone()], vec![d.clone()]).0),
        );
        out
    }

    /// The copies a copy of the `Random` given to `t` runs: the functions of
    /// `std.random` it draws with, and the `Random` of each part.
    fn random_calls(&self, t: &Ty) -> Vec<Instance> {
        let random = self.random.expect("a program that draws has the module");
        let names: &[&str] = match t {
            Ty::Int(_) => &["random_offset"],
            Ty::Float(_) => &["random_float_bits"],
            Ty::Nothing => &[],
            Ty::Enum(..) => &["split", "bits"],
            _ => &["split"],
        };
        let mut out: Vec<Instance> = (names.iter())
            .map(|name| Instance {
                template: Template::Free(self.random_function(name)),
                args: Vec::new(),
            })
            .collect();
        let parts = self
            .given_parts(random, std::slice::from_ref(t))
            .expect("given");
        out.extend(
            parts
                .iter()
                .map(|p| self.chosen(random, 0, vec![p.clone()], Vec::new()).0),
        );
        out
    }

    /// The function of `std.random` with the name, which the `Random` a type
    /// is given draws with or random array fills / `split_n` lower to.
    pub(super) fn random_function(&self, name: &str) -> usize {
        let home = if let Some(random) = self.random {
            module_of(self.file.traits[random].pos)
        } else if let Some(key) = self.key {
            module_of(self.file.structs[key].pos)
        } else {
            panic!("a program that draws has the module");
        };
        (self.file.functions.iter())
            .position(|f| f.name == name && module_of(f.pos) == home)
            .unwrap_or_else(|| panic!("`{name}` of std.random"))
    }

    /// Whether `ty` is `std.random.SplitKeys`, produced by `split_n`.
    pub(super) fn is_split_keys(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Struct(s, _) if Some(*s) == self.split_keys)
    }

    /// If `f` is `uniform`, `normal`, or `standard_normal` of `std.random`,
    /// returns which distribution it draws from for array fills.
    pub(super) fn random_fill_kind(&self, f: usize) -> Option<RandomFillKind> {
        let key = self.key?;
        let home = module_of(self.file.structs[key].pos);
        let func = &self.file.functions[f];
        if module_of(func.pos) != home {
            return None;
        }
        match written_name(&func.name) {
            "uniform" => Some(RandomFillKind::Uniform),
            "normal" | "standard_normal" => Some(RandomFillKind::Normal),
            _ => None,
        }
    }

    /// Whether drawing a value of `t` reaches an enum that holds itself, whose
    /// draw is bounded by how deep it is, so that a draw of `t` is told it.
    pub(super) fn draws_deeper(&self, t: &Ty, seen: &mut Vec<Ty>) -> bool {
        if seen.contains(t) {
            return false;
        }
        seen.push(t.clone());
        match t {
            Ty::Enum(e, args) => (self.cases[*e].iter().flatten()).any(|held| {
                let held = held.subst(args);
                self.holds_enum(&held, *e, &mut Vec::new()) || self.draws_deeper(&held, seen)
            }),
            Ty::Struct(s, args) => {
                (self.data_types(*s, args).iter()).any(|field| self.draws_deeper(field, seen))
            }
            Ty::Tuple(items) => items.iter().any(|i| self.draws_deeper(i, seen)),
            _ => false,
        }
    }

    /// Whether a value of `t`, with the types `args`, can hold a value of the
    /// enum `e`, which a case of `e` that holds one does: through a field of
    /// a struct, an element of a tuple, or what a case of an enum holds.
    pub(super) fn holds_enum(&self, t: &Ty, e: usize, seen: &mut Vec<Ty>) -> bool {
        if seen.contains(t) {
            return false;
        }
        seen.push(t.clone());
        match t {
            Ty::Enum(f, args) => {
                *f == e
                    || (self.cases[*f].iter().flatten())
                        .any(|held| self.holds_enum(&held.subst(args), e, seen))
            }
            Ty::Struct(s, args) => {
                (self.data_types(*s, args).iter()).any(|field| self.holds_enum(field, e, seen))
            }
            Ty::Tuple(items) => items.iter().any(|i| self.holds_enum(i, e, seen)),
            _ => false,
        }
    }

    /// The copies a copy of the `Deserialize` given to `t` runs for a reader
    /// of type `r`: the `Deserialize` of each part, and the functions of the
    /// reader's `Reader` that the shape of `t` is read with.
    fn deserialize_calls(&self, t: &Ty, r: &Ty) -> Vec<Instance> {
        let deserialize = self
            .deserialize
            .expect("a program that reads has the module");
        let reader = self.reader.expect("a program that reads has the module");
        let names: &[&str] = match t {
            Ty::Int(i) if i.signed() => &["signed", "fail"],
            Ty::Int(_) => &["unsigned", "fail"],
            Ty::Float(Float::F32) => &["floating", "fail"],
            Ty::Float(Float::F64) => &["floating"],
            Ty::Text => &["text"],
            Ty::Nothing => &["nothing"],
            Ty::Tuple(_) => &["tuple", "end_tuple"],
            Ty::Struct(..) => &["structure", "field", "unknown", "fail"],
            Ty::List(_) => &["sequence", "more"],
            Ty::Enum(e, _) if *e == self.boolean => &["boolean"],
            Ty::Enum(e, _) if *e == self.option => &["present"],
            _ => &["case", "end_case", "fail"],
        };
        let mut out: Vec<Instance> = names
            .iter()
            .filter_map(|name| trait_function(&self.file.traits[reader], name))
            .map(|at| self.chosen(reader, at, vec![r.clone()], Vec::new()).0)
            .collect();
        let parts = self
            .given_parts(deserialize, std::slice::from_ref(t))
            .expect("given");
        out.extend(parts.iter().map(|p| {
            self.chosen(deserialize, 0, vec![p.clone()], vec![r.clone()])
                .0
        }));
        out
    }

    /// The trait and the part of `t` that lacks it, for a type `t` that
    /// lacks trait `k` only because one of its parts lacks a trait. The part
    /// is the innermost one, which lacks the trait on its own.
    fn lacking(&self, k: usize, t: &Ty, scope: &Scope) -> Option<(usize, Ty)> {
        fn walk(defs: &Defs, k: usize, t: &Ty, scope: &Scope) -> (usize, Ty) {
            let types = [t.clone()];
            let allow_hold = k != defs.wrapping && k != defs.bounded;
            let written = (defs.impls_of[k].iter())
                .filter_map(|&i| defs.impls[i].as_ref())
                .any(|info| {
                    info.chosen
                        && fit_impl_arg(
                            &info.args[0],
                            t,
                            &mut vec![None; info.scope.names.len()],
                            allow_hold,
                        )
                });
            let parts = if written {
                None
            } else {
                defs.given_parts(k, &types)
            };
            let Some(parts) = parts else {
                return (k, t.clone());
            };
            let lacks =
                |k: usize, t: &Ty| matches!(defs.meets(k, t, scope, &mut Vec::new()), Found::No);
            if let Some(part) = parts.iter().find(|p| lacks(k, p)) {
                return walk(defs, k, part, scope);
            }
            if k == defs.fmt && lacks(defs.repr, t) {
                return walk(defs, defs.repr, t, scope);
            }
            (k, t.clone())
        }
        let (lacks, part) = walk(self, k, t, scope);
        (lacks != k || part != *t).then_some((lacks, part))
    }

    /// The end of the error that says `t` has no implementation of trait
    /// `k`, which names the part of `t` that lacks a trait, if that is why.
    pub(super) fn because(&self, k: usize, t: &Ty, scope: &Scope) -> String {
        if self.from_request == Some(k)
            && let Some(fault) = self.request_fault(t)
        {
            return format!(", as {fault}");
        }
        if k == self.function
            && let Ty::Named(f) = t
        {
            let def = &self.file.functions[*f];
            let name = written_name(&def.name);
            return if !def.generics.is_empty() {
                format!(", as `{name}` has type parameters of its own")
            } else if def.params.iter().any(|p| p.ty.function) {
                format!(
                    ", as `{name}` takes a function, which the struct of its arguments cannot hold yet"
                )
            } else {
                format!(
                    ", as `{name}` is not written in the file that is built, where `Function` is made"
                )
            };
        }
        if self.deserialize == Some(k)
            && let Ty::Struct(s, _) = t
            && let Some(at) =
                (self.file.structs[*s].fields.iter()).position(|f| f.ty.statement.is_some())
        {
            return format!(
                ", as `{}` is a proof, which nothing that is read holds",
                self.file.structs[*s].fields[at].name
            );
        }
        match self.lacking(k, t, scope) {
            Some((lacks, part)) => format!(
                ", as `{}` has no `{}`",
                self.text(&part, scope),
                self.file.traits[lacks].name
            ),
            None => String::new(),
        }
    }

    /// Why the parameters of a function, the fields of the struct `t`, cannot
    /// be read from a request, if they cannot: each is read from a text when
    /// its type, or what an `Option` holds, has `FromText`, and one that is not
    /// is read from the body as JSON when it has `Deserialize`, of which a
    /// function has at most one.
    fn request_fault(&self, t: &Ty) -> Option<String> {
        let (Ty::Struct(s, args), Some(from_text), Some(deserialize)) =
            (t, self.from_text, self.deserialize)
        else {
            return None;
        };
        let scope = Scope::default();
        let has =
            |k: usize, t: &Ty| matches!(self.meets(k, t, &scope, &mut Vec::new()), Found::Yes(..));
        let mut body: Vec<&str> = Vec::new();
        for (field, ty) in self.file.structs[*s].fields.iter().zip(&self.fields[*s]) {
            let ty = ty.subst(args);
            let name = field.name.as_str();
            let inner = match &ty {
                Ty::Enum(e, items) if *e == self.option => items[0].clone(),
                other => other.clone(),
            };
            if has(from_text, &inner) {
                if !matches!(inner, Ty::Text | Ty::Int(_)) && inner != self.bool_ty() {
                    return Some(format!(
                        "`{name}` is read from a text by its own `FromText`, which a route does not use yet"
                    ));
                }
            } else if has(deserialize, &ty) {
                body.push(name);
            } else {
                return Some(format!(
                    "`{name}` has no `FromText` for the path or the query, and no `Deserialize` for the body"
                ));
            }
        }
        match body.as_slice() {
            [] | [_] => None,
            [a, b] => Some(format!(
                "`{a}` and `{b}` are both read from the body, and a function has one parameter for it at most"
            )),
            [rest @ .., last] => Some(format!(
                "`{}`, and `{last}` are all read from the body, and a function has one parameter for it at most",
                rest.join("`, `")
            )),
        }
    }

    /// The types of trait `k` that an implementation for the types that are
    /// not `out` gives, where those may be partly known. The types an
    /// implementation does not fix are unknown. Gives `None` when no
    /// implementation fits.
    pub(super) fn fitting(&self, k: usize, types: &[Ty]) -> Option<Vec<Ty>> {
        let allow_hold = k != self.wrapping && k != self.bounded;
        for &i in &self.impls_of[k] {
            let Some(info) = &self.impls[i] else {
                continue;
            };
            if !info.chosen {
                continue;
            }
            let mut sol = vec![None; info.scope.names.len()];
            let fits = (info.args.iter().zip(types).zip(&self.outs[k]))
                .filter(|(_, out)| !**out)
                .all(|((pattern, given), _)| fit_impl_arg(pattern, given, &mut sol, allow_hold));
            if fits {
                return Some(info.args.iter().map(|t| t.solved(&sol)).collect());
            }
        }
        None
    }

    /// Whether `t` meets the bound `T: Trait`, which asks for an
    /// implementation whose every type is `t`.
    pub(super) fn meets(
        &self,
        k: usize,
        t: &Ty,
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
    ) -> Found {
        self.meets_types(k, &vec![t.clone(); self.outs[k].len()], scope, stack)
    }

    fn meets_in(
        &self,
        k: usize,
        t: &Ty,
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
        local: &mut Map<(usize, Vec<Ty>), Found>,
        hit_cycle: &mut bool,
    ) -> Found {
        self.meets_types_in(
            k,
            &vec![t.clone(); self.outs[k].len()],
            scope,
            stack,
            local,
            hit_cycle,
        )
    }

    /// Whether `types` meet the requirement `requires Trait[types]`, checking
    /// only non-`out` positions.
    pub(super) fn meets_types(
        &self,
        k: usize,
        types: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
    ) -> Found {
        let mut local = Map::default();
        let mut hit_cycle = false;
        self.meets_types_in(k, types, scope, stack, &mut local, &mut hit_cycle)
    }

    fn meets_types_in(
        &self,
        k: usize,
        types: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
        local: &mut Map<(usize, Vec<Ty>), Found>,
        hit_cycle: &mut bool,
    ) -> Found {
        let allow_hold = k != self.wrapping && k != self.bounded;
        match self.find_in(k, types, scope, stack, local, hit_cycle) {
            // The types that are `out` follow from the others, so they are not
            // compared: a bound that names one type leaves them as that type.
            Found::Yes(all, by) => {
                let same = (all.iter().zip(types).zip(&self.outs[k]))
                    .filter(|(_, out)| !**out)
                    .all(|((a, b), _)| type_holds(a, b, allow_hold));
                if same { Found::Yes(all, by) } else { Found::No }
            }
            other => other,
        }
    }

    /// Whether `found` in `out` position `idx` of trait `k` matches `expected`.
    /// For `Function[F, out Args, out R]`, position 1 (`Args`) also allows a
    /// user struct with the same field names and types as `F`'s generated `Args`.
    fn out_matches(&self, k: usize, idx: usize, found: &Ty, expected: &Ty) -> bool {
        if found.unknown() {
            return false;
        }
        if agrees(found, expected) {
            return true;
        }
        if k == self.function
            && idx == 1
            && let (Ty::Struct(sa, args_a), Ty::Struct(sb, args_b)) = (found, expected)
            && args_a.is_empty()
            && args_b.is_empty()
        {
            let da = &self.file.structs[*sa].fields;
            let db = &self.file.structs[*sb].fields;
            let fa = &self.fields[*sa];
            let fb = &self.fields[*sb];
            return da.len() == db.len()
                && (da.iter().zip(fa)).zip(db.iter().zip(fb)).all(
                    |((a_def, a_ty), (b_def, b_ty))| a_def.name == b_def.name && agrees(a_ty, b_ty),
                );
        }
        false
    }

    /// Whether `types` meet requirement `r`, checking `out` positions as well
    /// when `r.check_outs` is set.
    pub(super) fn meets_requirement(
        &self,
        r: &Requirement,
        types: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
    ) -> Found {
        let mut local = Map::default();
        let mut hit_cycle = false;
        self.meets_requirement_in(r, types, scope, stack, &mut local, &mut hit_cycle)
    }

    fn meets_requirement_in(
        &self,
        r: &Requirement,
        types: &[Ty],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
        local: &mut Map<(usize, Vec<Ty>), Found>,
        hit_cycle: &mut bool,
    ) -> Found {
        let allow_hold = r.of != self.wrapping && r.of != self.bounded;
        match self.find_in(r.of, types, scope, stack, local, hit_cycle) {
            Found::Yes(all, by) => {
                let same = (all.iter().zip(types).zip(&self.outs[r.of]))
                    .enumerate()
                    .all(|(idx, ((a, b), out))| {
                        if *out {
                            !r.check_outs || self.out_matches(r.of, idx, a, b)
                        } else {
                            type_holds(a, b, allow_hold)
                        }
                    });
                if same { Found::Yes(all, by) } else { Found::No }
            }
            other => other,
        }
    }

    /// The error when `types` fail to meet requirement `r` for `who`.
    pub(super) fn requirement_error(
        &self,
        pos: Pos,
        r: &Requirement,
        types: &[Ty],
        scope: &Scope,
        who: &str,
    ) -> Error {
        if r.check_outs
            && let Found::Yes(all, _) = self.find(r.of, types, scope, &mut Vec::new())
            && let Some(((found, expected), _)) = all
                .iter()
                .zip(types)
                .zip(&self.outs[r.of])
                .enumerate()
                .find(|(idx, ((a, b), out))| **out && !self.out_matches(r.of, *idx, a, b))
                .map(|(_, item)| item)
        {
            return Error::new(
                pos,
                format!(
                    "`{}` for {} has `{}`, where `{who}` needs `{}`",
                    self.file.traits[r.of].name,
                    self.types_of(r.of, types, scope),
                    self.text(found, scope),
                    self.text(expected, scope),
                ),
            );
        }
        let because = self.blame(r.of, types, scope);
        let unmet = if because.is_empty() {
            self.unmet_impl_bound(r.of, types, scope)
        } else {
            String::new()
        };
        Error::new(
            pos,
            format!(
                "there is no implementation of `{}` for {}, which `{who}` needs{because}{unmet}",
                self.file.traits[r.of].name,
                self.types_of(r.of, types, scope)
            ),
        )
    }

    /// Whether any function of trait `k` can produce a value involving trait
    /// parameter `param` (in its return type, including lowered `mut`
    /// parameters, or in a callback argument's parameter position).
    fn trait_produces_param(&self, k: usize, param: usize) -> bool {
        self.trait_sigs[k].iter().any(|sig| {
            mentions_positive(&sig.gives, param, true)
                || sig
                    .params
                    .iter()
                    .any(|(_, p)| mentions_positive(p, param, false))
        })
    }

    /// Widens any type parameter in `sol` whose range meets a `requires` bound
    /// only through an implementation for a wider range, so that a type
    /// parameter is never solved to a range that has no implementation of its
    /// own for the bound. A type parameter marked in `preserve` keeps its
    /// narrow range when the trait does not produce it and the implementation's
    /// range has the same bit width and signedness.
    pub(super) fn widen_bounds(
        &self,
        requires: &[Requirement],
        sol: &mut [Option<Ty>],
        scope: &Scope,
        preserve: &[bool],
    ) {
        self.widen_bounds_with(requires, sol, scope, preserve, &mut Vec::new());
    }

    fn widen_bounds_with(
        &self,
        requires: &[Requirement],
        sol: &mut [Option<Ty>],
        scope: &Scope,
        preserve: &[bool],
        stack: &mut Vec<(usize, Vec<Ty>)>,
    ) {
        let mut kept = preserve.to_vec();
        if kept.iter().any(|&p| p) {
            let mut produced = vec![false; kept.len()];
            for r in requires {
                for (j, (pattern, out)) in r.types.iter().zip(&self.outs[r.of]).enumerate() {
                    if *out || self.trait_produces_param(r.of, j) {
                        collect_params(pattern, &mut produced);
                    }
                }
            }
            for (k, p) in kept.iter_mut().zip(&produced) {
                if *p {
                    *k = false;
                }
            }
        }
        for _ in 0..=sol.len() * 4 {
            let mut changed = false;
            for r in requires {
                let outs = &self.outs[r.of];
                let types: Vec<Ty> = (r.types.iter().zip(outs))
                    .map(|(t, out)| if *out { Ty::Unknown } else { t.solved(sol) })
                    .collect();
                if (types.iter().zip(outs)).any(|(t, out)| !out && t.unknown()) {
                    continue;
                }
                let Found::Yes(all, _) = self.find(r.of, &types, scope, stack) else {
                    continue;
                };
                for (pattern, found) in r.types.iter().zip(&all) {
                    if widen_pattern(pattern, found, sol, &kept) {
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Fills in `sol`, for each requirement whose types that are not `out` are
    /// known, the `out` types the implementation it finds has, so that a type
    /// parameter that only a requirement names, as `A` and `R` of
    /// `Function[F, A, R]` or `T` of `Iterate[I, T]`, is the type the
    /// implementation says. A type that is settled already is left as it is.
    pub(super) fn complete_outs(
        &self,
        requires: &[Requirement],
        sol: &mut [Option<Ty>],
        scope: &Scope,
    ) {
        self.complete_outs_with(requires, sol, scope, &mut Vec::new(), false);
    }

    fn complete_outs_with(
        &self,
        requires: &[Requirement],
        sol: &mut [Option<Ty>],
        scope: &Scope,
        stack: &mut Vec<(usize, Vec<Ty>)>,
        stop_on_fail: bool,
    ) -> Option<Found> {
        for _ in 0..=sol.len() {
            let mut changed = false;
            for r in requires {
                let outs = &self.outs[r.of];
                if !outs.contains(&true) {
                    continue;
                }
                let types: Vec<Ty> = (r.types.iter().zip(outs))
                    .map(|(t, out)| if *out { Ty::Unknown } else { t.solved(sol) })
                    .collect();
                if (types.iter().zip(outs)).any(|(t, out)| !out && t.unknown()) {
                    continue;
                }
                match self.find(r.of, &types, scope, stack) {
                    Found::Yes(all, _) => {
                        for ((pattern, found), out) in r.types.iter().zip(&all).zip(outs) {
                            if *out {
                                let before = sol.to_vec();
                                unify(pattern, found, sol);
                                if *sol != before {
                                    changed = true;
                                }
                            }
                        }
                    }
                    other if stop_on_fail => return Some(other),
                    _ => {}
                }
            }
            if !changed {
                break;
            }
        }
        None
    }

    /// Marks every type parameter in `known` that is determined by `out`
    /// positions of `requires` whose non-`out` positions are all already known.
    pub(super) fn determine_by_outs(&self, requires: &[Requirement], known: &mut [bool]) {
        loop {
            let mut changed = false;
            for r in requires {
                let outs = &self.outs[r.of];
                let non_out_known = (r.types.iter().zip(outs))
                    .filter(|(_, out)| !**out)
                    .all(|(ty, _)| all_params_known(ty, known));
                if !non_out_known {
                    continue;
                }
                for (ty, out) in r.types.iter().zip(outs) {
                    if *out {
                        let before = known.to_vec();
                        collect_params(ty, known);
                        if *known != before {
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// The error for a use at `pos` that implementations `a` and `b` both
    /// fit.
    pub(super) fn ambiguous(&self, pos: Pos, a: usize, b: usize) -> Error {
        let describe = |i: usize| {
            let info = self.impls[i].as_ref().expect("known");
            let types: Vec<String> = (info.args.iter())
                .map(|t| self.text(t, &info.scope))
                .collect();
            format!(
                "`impl {}[{}]` at line {}",
                self.file.traits[info.of].name,
                types.join(", "),
                self.file.impls[i].pos.line
            )
        };
        Error::new(
            pos,
            format!("{} and {} both fit this use", describe(a), describe(b)),
        )
    }
}

impl<'a> Checker<'a> {
    /// Checks a trait: its types, and the signature of each of its
    /// functions, whose parameters and result must name each type that is not `out`.
    pub(super) fn declared_trait(&mut self, k: usize) {
        let defs = self.defs;
        let t = &defs.file.traits[k];
        self.generics(&t.generics, &format!("`{}`", t.name), Owner::Trait);
        if !t.requires.is_empty() {
            let tscope = defs.scope(&t.generics, &[]);
            defs.requirements(&t.requires, &tscope, &mut self.errors);
        }
        for (i, f) in t.functions.iter().enumerate() {
            if t.functions[..i].iter().any(|g| g.name == f.name) {
                self.errors.push(Error::new(
                    f.pos,
                    format!("`{}` is already a function of `{}`", f.name, t.name),
                ));
                continue;
            }
            self.generics_in(
                &f.generics,
                &t.generics,
                &format!("`{}`", f.name),
                Owner::Function,
            );
            let mut known: Vec<bool> = vec![true; t.generics.len()];
            known.extend(f.generics.iter().map(|g| {
                f.params
                    .iter()
                    .any(|p| type_names(&p.ty).iter().any(|(n, _)| *n == g.name))
            }));
            defs.determine_by_outs(&defs.trait_sigs[k][i].scope.requires, &mut known);
            for (g, &named) in f.generics.iter().zip(&known[t.generics.len()..]) {
                if t.generics.iter().any(|h| h.name == g.name) {
                    self.errors.push(Error::new(
                        g.pos,
                        format!("`{}` is already a type parameter of `{}`", g.name, t.name),
                    ));
                }
                if g.default.is_some() {
                    self.errors.push(Error::unsupported(
                        g.pos,
                        "a default for a type parameter of a trait's function",
                    ));
                }
                if !named {
                    self.errors.push(Error::unsupported(
                        g.pos,
                        "a type parameter that no parameter's type names",
                    ));
                }
            }
            self.params(f, &defs.trait_sigs[k][i].scope);
            self.defaults(f, &defs.trait_sigs[k][i]);
            self.effects(&f.effects);
            for requirement in &f.requires {
                self.trait_requirement(k, f, requirement);
            }
        }
    }

    /// Checks one `requires` of a trait's function: a call of a function of the
    /// trait that gives a `bool`, on the parameters of the function.
    fn trait_requirement(&mut self, k: usize, f: &Function, requirement: &Expr) {
        let defs = self.defs;
        let t = &defs.file.traits[k];
        let sibling = match requirement {
            Expr::Call(c) if c.qualifier.as_ref().is_none_or(|(q, _)| *q == t.name) => {
                traits::trait_function(t, &c.callee).map(|fi| (c, &t.functions[fi]))
            }
            _ => None,
        };
        let Some((call, callee)) = sibling else {
            self.errors.push(Error::new(
                requirement.pos(),
                format!(
                    "a `requires` of a function of `{}` is a call of a function of the trait",
                    t.name
                ),
            ));
            return;
        };
        let bool_named = callee.result.as_ref().is_some_and(|r| r.name == "bool");
        let on_parameters = call.args.iter().all(
            |a| matches!(&a.value, Expr::Name { name, .. } if f.params.iter().any(|p| p.name == *name)),
        );
        if !bool_named || !on_parameters || call.args.len() != callee.params.len() {
            self.errors.push(Error::new(
                requirement.pos(),
                format!(
                    "a `requires` of `{}` is a call of a function of `{}` that gives a `bool`, \
                     with the parameters of `{}` as its arguments",
                    f.name, t.name, f.name
                ),
            ));
        }
    }

    /// Checks an implementation: its trait, its types, that it is for types
    /// no earlier one is for, and that it has each of the trait's functions
    /// once, with the trait's signature, and no other function.
    pub(super) fn implementation(&mut self, i: usize) {
        let defs = self.defs;
        let im = &defs.file.impls[i];
        let name = im.name.as_str();
        let Some(k) = defs.trait_at(im.pos, name) else {
            self.errors.push(if TRAITS_NOT_BUILT.contains(&name) {
                Error::unsupported(im.pos, &format!("implementing `{name}`"))
            } else if defs.is_type(im.pos, name) {
                Error::new(im.pos, format!("`{name}` is not a trait"))
            } else {
                Error::new(im.pos, format!("there is no trait named `{name}`"))
            });
            return;
        };
        if k == defs.eq && !of_prelude(im.pos) {
            self.errors.push(Error::new(
                im.pos,
                "`==` means that two values are the same value, so `Eq` is given to a type \
                 and is not written; a looser comparison is a function with its own name"
                    .to_string(),
            ));
            return;
        }
        let t = &defs.file.traits[k];
        self.generics(&im.generics, "this implementation", Owner::Impl);
        let mut scope = defs.scope(&im.generics, &im.requires);
        defs.add_implicit(
            &mut scope,
            im.args
                .iter()
                .zip(&t.generics)
                .filter(|(_, tg)| tg.out.is_none())
                .map(|(a, _)| a),
            None,
        );
        for a in &im.args {
            self.ty(a, &scope);
        }
        defs.requirements(&im.requires, &scope, &mut self.errors);
        let needed = t.generics.iter().filter(|g| g.default.is_none()).count();
        let inferred_outs = !t.requires.is_empty() && defs.impls[i].is_some();
        if (!inferred_outs && im.args.len() < needed) || im.args.len() > t.generics.len() {
            let takes = if needed == t.generics.len() {
                count(t.generics.len(), "type")
            } else {
                format!("{needed} to {}", count(t.generics.len(), "type"))
            };
            self.errors.push(Error::new(
                im.pos,
                format!("`{name}` takes {takes}, and this gives {}", im.args.len()),
            ));
            return;
        }
        let Some(info) = &defs.impls[i] else {
            return;
        };
        if !t.requires.is_empty() {
            let tscope = defs.scope(&t.generics, &[]);
            let reqs = defs.requirements(&t.requires, &tscope, &mut Vec::new());
            for req in reqs.into_iter().flatten() {
                let concrete: Vec<Ty> = req.types.iter().map(|ty| ty.subst(&info.args)).collect();
                let mut stack = Vec::new();
                match defs.find(req.of, &concrete, &info.scope, &mut stack) {
                    Found::Yes(found_types, _) => {
                        for ((c, f), is_out) in
                            concrete.iter().zip(&found_types).zip(&defs.outs[req.of])
                        {
                            if *is_out && *c != Ty::Unknown && c != f {
                                let req_name = written_name(&defs.file.traits[req.of].name);
                                self.errors.push(Error::new(
                                    im.pos,
                                    format!(
                                        "`{req_name}` for {} has `{}` where this implementation writes `{}`",
                                        defs.types_of(req.of, &concrete, &info.scope),
                                        defs.text(f, &info.scope),
                                        defs.text(c, &info.scope),
                                    ),
                                ));
                            }
                        }
                    }
                    Found::No => {
                        let req_name = written_name(&defs.file.traits[req.of].name);
                        self.errors.push(Error::new(
                            im.pos,
                            format!(
                                "`{name}` requires `{req_name}`, and {} does not implement `{req_name}`",
                                defs.types_of(req.of, &concrete, &info.scope),
                            ),
                        ));
                    }
                    Found::Two(a, b) => {
                        self.errors.push(defs.ambiguous(im.pos, a, b));
                    }
                    Found::Unknown => {}
                }
            }
        }
        let mut known: Vec<bool> = im
            .generics
            .iter()
            .map(|g| {
                (im.args.iter().zip(&t.generics))
                    .filter(|(_, tg)| tg.out.is_none())
                    .any(|(a, _)| type_names(a).iter().any(|(n, _)| *n == g.name))
            })
            .collect();
        defs.determine_by_outs(&scope.requires, &mut known);
        let mut chosen = true;
        for (g, &named) in im.generics.iter().zip(&known) {
            if !named {
                chosen = false;
                self.errors.push(Error::unsupported(
                    g.pos,
                    "a type parameter of an implementation that its types other than `out` ones \
                     do not name",
                ));
            }
        }
        if chosen && !info.chosen {
            let this = defs.types_of(k, &info.args, &info.scope);
            let message = if let Some(earlier) = info.covered_by
                && let Some(other) = &defs.impls[earlier]
                && (other.args.iter().zip(&info.args).zip(&defs.outs[k]))
                    .filter(|(_, out)| !**out)
                    .any(|((a, b), _)| matches!((a, b), (Ty::Int(ra), Ty::Int(rb)) if ra != rb))
            {
                let inside = (other.args.iter().zip(&info.args).zip(&defs.outs[k]))
                    .filter(|(_, out)| !**out)
                    .all(|((a, b), _)| match (a, b) {
                        (Ty::Int(ra), Ty::Int(rb)) => ra.holds(*rb),
                        _ => true,
                    });
                let relation = if inside { "is inside" } else { "overlaps" };
                format!(
                    "`{name}` is already implemented for {}, which {this} {relation}",
                    defs.types_of(k, &other.args, &other.scope)
                )
            } else {
                format!("`{name}` is already implemented for {this}")
            };
            self.errors.push(Error::new(im.pos, message));
        }
        for (j, f) in im.functions.iter().enumerate() {
            if im.functions[..j].iter().any(|g| g.name == f.name) {
                self.errors.push(Error::new(
                    f.pos,
                    format!(
                        "`{}` is already in this implementation",
                        written_name(&f.name)
                    ),
                ));
                continue;
            }
            match t
                .functions
                .iter()
                .position(|g| written_name(&g.name) == written_name(&f.name))
            {
                Some(fi) => self.implemented(i, fi, f),
                None => self.errors.push(Error::new(
                    f.pos,
                    format!("`{}` is not a function of `{name}`", written_name(&f.name)),
                )),
            }
        }
        let lacking: Vec<&str> = (t.functions.iter().zip(&info.fns))
            .filter(|(_, at)| at.is_none())
            .map(|(f, _)| written_name(&f.name))
            .collect();
        if !lacking.is_empty() {
            self.errors.push(Error::new(
                im.pos,
                format!("this implementation of `{name}` lacks {}", names(&lacking)),
            ));
        }
    }

    /// Checks that function `f` of implementation `i` has the signature of
    /// the trait's function `fi`, for the implementation's types.
    pub(super) fn implemented(&mut self, i: usize, fi: usize, f: &Function) {
        let defs = self.defs;
        let info = defs.impls[i].as_ref().expect("known");
        let trait_fn = &defs.file.traits[info.of].functions[fi];
        let sig = &defs.trait_sigs[info.of][fi];
        let trait_name = &defs.file.traits[info.of].name;
        for p in &f.params {
            if let Some(value) = &p.default {
                self.errors.push(
                    Error::new(
                        value.pos(),
                        format!(
                            "the defaults of `{}` are stated in `{trait_name}`, and an \
                             implementation does not repeat them",
                            f.name
                        ),
                    )
                    .with_fix(format!("remove the default of `{}`", p.name)),
                );
            }
        }
        let scope = &info.fn_scopes[fi];
        // The function has the type parameters of the trait's, under the same
        // names and with the same bounds.
        let same_generics = f.generics.len() == trait_fn.generics.len()
            && (f.generics.iter().zip(&trait_fn.generics)).all(|(a, b)| {
                a.name == b.name
                    && a.default.is_none()
                    && a.bound.as_ref().map(Type::written) == b.bound.as_ref().map(Type::written)
            });
        if !same_generics {
            self.errors.push(
                Error::new(
                    f.generics.first().map_or(f.pos, |g| g.pos),
                    format!(
                        "`{}` has {} here, and {} in `{trait_name}`",
                        f.name,
                        generics_text(&f.generics, true),
                        generics_text(&trait_fn.generics, false)
                    ),
                )
                .with_fix(format!(
                    "write `fn {}{}`",
                    f.name,
                    generics_written(&trait_fn.generics)
                )),
            );
            return;
        }
        let before = self.errors.len();
        self.params(f, scope);
        self.effects(&f.effects);
        if self.errors.len() > before {
            return;
        }
        // The implementation changes the parameters the trait's function
        // changes, and no others.
        for (p, t) in f.params.iter().zip(&trait_fn.params) {
            if p.mutable == t.mutable {
                continue;
            }
            let error = if t.mutable {
                Error::new(
                    p.pos,
                    format!(
                        "`{}` changes `{}` for its caller in `{trait_name}`, so an implementation marks it `mut`",
                        f.name, t.name
                    ),
                )
                .with_fix(format!("write `{}: mut {}`", p.name, written_type(&p.ty)))
            } else {
                Error::new(
                    p.pos,
                    format!(
                        "`{}` is marked `mut`, where `{}` does not change it in `{trait_name}`",
                        p.name, f.name
                    ),
                )
                .with_fix("take away `mut`")
            };
            self.errors.push(error);
            return;
        }
        // The trait's types are the implementation's, and the function's own
        // type parameters stand for themselves.
        let n = info.scope.names.len();
        let mut env = info.args.clone();
        env.extend((0..f.generics.len()).map(|m| Ty::Param(n + m)));
        let wanted: Vec<(String, Ty)> = (sig.params.iter())
            .map(|(n, t)| (n.clone(), t.subst(&env)))
            .collect();
        let gives = sig.gives.subst(&env);
        let written: Vec<(String, Ty)> = (f.params.iter())
            .map(|p| (p.name.clone(), defs.quietly(&p.ty, scope)))
            .collect();
        let written_gives = match &f.result {
            Some(t) => defs.quietly(t, scope),
            None => Ty::Nothing,
        };
        let set = |effects: &[(String, Pos)]| -> Vec<Effect> {
            let mut set = defs.resolve_effects(effects);
            set.sort();
            set.dedup();
            set
        };
        let written_from = (f.params.iter())
            .position(|p| p.by_name)
            .unwrap_or(f.params.len());
        let same = written == wanted
            && sig.named_from == Some(written_from)
            && written_gives == gives
            && set(&f.effects) == set(&trait_fn.effects);
        if same {
            return;
        }
        // A parameter the trait's function changes is written `mut`, and what
        // it gives back is not written as its result.
        let params: Vec<String> = (wanted.iter().zip(&trait_fn.params))
            .map(|((n, t), p)| {
                let marked = if p.mutable { "mut " } else { "" };
                format!("{n}: {marked}{}", defs.text(t, scope))
            })
            .collect();
        let gives = match (&gives, gives_back(trait_fn), own_result(trait_fn)) {
            (_, false, _) => gives,
            (Ty::Tuple(items), true, Some(_)) => items.last().cloned().unwrap_or(Ty::Nothing),
            _ => Ty::Nothing,
        };
        let split = sig.named_from.unwrap_or(params.len()).min(params.len());
        let (before, after) = params.split_at(split);
        let params = if after.is_empty() {
            before.join(", ")
        } else {
            format!("{}; {}", before.join(", "), after.join(", "))
        };
        let mut text = format!("fn {}{}({params})", f.name, generics_written(&f.generics));
        if gives != Ty::Nothing {
            text.push_str(&format!(" -> {}", defs.text(&gives, scope)));
        }
        let effects: Vec<String> = set(&trait_fn.effects)
            .iter()
            .map(|e| defs.effect_written_in(f.pos, e))
            .collect();
        if !effects.is_empty() {
            text.push_str(&format!(" <{}>", effects.join(", ")));
        }
        self.errors.push(
            Error::new(
                f.pos,
                format!("`{}` differs from its signature in `{trait_name}`", f.name),
            )
            .with_fix(format!("write `{text}`")),
        );
    }

    /// Checks a call of function `fi` of trait `k`, which runs the
    /// implementation its types choose.
    pub(super) fn trait_call(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        k: usize,
        fi: usize,
        want: &Want,
    ) -> Ty {
        let defs = self.defs;
        let sig = &defs.trait_sigs[k][fi];
        if self.passed_mut_to_trait(body, call, k, fi) || self.effect_in_default(body, call, sig) {
            return self.unknown_call(body, call);
        }
        if k == defs.bits
            && let Some(op) =
                numbers_and_operators::BitFn::named(&defs.file.traits[k].functions[fi].name)
        {
            let errors_before = self.errors.len();
            if let Some(ty) = self.bits_exact(body, call, (op, k, fi)) {
                self.mark_pure_call_comptime(body, call, &ty, errors_before);
                return ty;
            }
        }
        let in_fallback_split = std::mem::replace(&mut self.in_fallback_split, false);
        let outer = std::mem::replace(&mut self.no_impl, false);
        let refused = self.refusals;
        let mistakes = self.errors.len();
        // A call that changes a value with `mut` gives back what it is
        // passed, which its arguments settle, and what its function gives,
        // which its place settles too.
        let gives_back = call.args.iter().any(|a| a.given_back);
        let mut sol = self.arguments_defer_alloc(body, call, sig, false, Some((k, want)), None);
        let reported = std::mem::replace(&mut self.no_impl, outer);
        if gives_back && self.errors.len() > mistakes {
            self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
            return Ty::Unknown;
        }
        if gives_back
            && self.kept_mistake(
                body,
                call,
                &defs.file.traits[k].functions[fi],
                &sig.gives.solved(&sol),
            )
        {
            self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
            return Ty::Unknown;
        }
        self.call_type_args(body, call, k, &mut sol);
        // A type of the trait that nothing names is the one its default says.
        for (i, j) in defs.defaulted(k) {
            if sol[i].is_none() {
                sol[i] = sol[j].clone();
            }
        }
        if reported || self.refusals != refused || self.function_for_parameter(&sol, call.pos) {
            self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
            return Ty::Unknown;
        }
        // A type that only the result names is the one that is expected.
        let outs = &defs.outs[k];
        if let Want::Ty(
            needed @ (Ty::Int(_)
            | Ty::Float(_)
            | Ty::Unit(..)
            | Ty::Text
            | Ty::Nothing
            | Ty::Enum(..)
            | Ty::Struct(..)
            | Ty::Tuple(_)
            | Ty::Param(_)),
        ) = want
        {
            let mut wanted = vec![None; sol.len()];
            unify(&sig.gives, needed, &mut wanted);
            for ((t, w), out) in sol.iter_mut().zip(wanted).zip(outs) {
                if t.is_none() && !out {
                    *t = w;
                }
            }
        }
        // For `a ?? b`, `Try.split(a)` discards the `.stop` value, so `R` is
        // not constrained by the enclosing function's return type. Pick `R = C`
        // when `Try[C, C, _]` exists (covering `Option`, `Result`, `Flow`, and
        // same-type custom `Try` impls), or any `R` from an in-scope bound or
        // matching `Try` impl.
        if in_fallback_split
            && sol.len() >= 2
            && sol[1].is_none()
            && let Some(c_ty) = sol[0].clone()
        {
            let c_conc = c_ty.concrete();
            if matches!(
                defs.find(
                    k,
                    &[c_conc.clone(), c_conc.clone(), Ty::Unknown],
                    body.scope,
                    &mut Vec::new()
                ),
                Found::Yes(..)
            ) {
                sol[1] = Some(c_ty);
            } else if let Some(req) = body
                .scope
                .requires
                .iter()
                .find(|r| r.of == k && r.types.len() >= 2 && agrees(&r.types[0], &c_conc))
            {
                sol[1] = Some(req.types[1].clone());
            } else if let Some(fitted) =
                defs.fitting(k, &[c_conc.clone(), Ty::Unknown, Ty::Unknown])
                && fitted.len() >= 2
                && !fitted[1].unknown()
            {
                sol[1] = Some(fitted[1].clone());
            } else {
                self.errors.push(Error::new(
                    call.pos,
                    format!(
                        "there is no implementation of `Try` for `{}`",
                        defs.text(&c_conc, body.scope)
                    ),
                ));
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
                return Ty::Unknown;
            }
        }
        // A type an argument names that is not known is that of a mistake
        // already reported, so only one that the result alone names is
        // reported here.
        let only_result = |r: usize| !sig.params.iter().any(|(_, p)| p.mentions(r));
        if (body.in_code > 0 || !self.code_calls.is_empty())
            && (k == defs.eq || k == defs.ord)
            && sol.iter().any(Option::is_none)
            && self.errors.len() == mistakes
        {
            return sig.gives.solved(&sol);
        }
        // A type that nothing but the brackets of the call can name.
        if call.type_args.is_empty()
            && (sol.iter().zip(outs).enumerate()).any(|(i, (t, out))| {
                !out && t.is_none() && !sig.gives.mentions(i) && only_result(i)
            })
            && self.errors.len() == mistakes
        {
            self.errors.push(
                Error::new(
                    call.pos,
                    format!(
                        "`{}` is for a type that nothing it is given names, and the call writes it",
                        call.callee
                    ),
                )
                .with_fix(format!(
                    "write the type after the trait, as in `{}[T].{}(...)`",
                    defs.file.traits[k].name, call.callee
                )),
            );
            self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
            return Ty::Unknown;
        }
        if (sol.iter().zip(outs).enumerate())
            .any(|(i, (t, out))| !out && t.is_none() && only_result(i))
            && self.errors.len() == mistakes
        {
            match want {
                Want::Ty(Ty::Unknown) if !self.errors.is_empty() => {}
                Want::Ty(needed) if !needed.unknown() => {
                    self.errors.push(Error::new(
                        call.pos,
                        format!(
                            "`{}` gives {}, where {} is needed",
                            call.callee,
                            defs.describe_pattern(&sig.gives, &sol, &sig.scope, body.scope),
                            defs.describe(needed, body.scope),
                        ),
                    ));
                }
                _ => {
                    self.errors.push(
                        Error::new(
                            call.pos,
                            format!(
                                "`{}` gives the type that is expected here, and none is",
                                call.callee
                            ),
                        )
                        .with_fix("write the type, as in `y: u32 = Convert.convert(x)`"),
                    );
                }
            }
            self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
            return Ty::Unknown;
        }
        if (sol.iter().zip(outs)).any(|(t, out)| !out && t.is_none()) {
            self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
            return Ty::Unknown;
        }
        // The function's own type parameters follow the trait's, and the
        // arguments (plus `out` positions of bounds) settle them.
        let n = outs.len();
        let before_widen = sol.clone();
        let preserve = mut_type_params(&defs.file.traits[k].functions[fi], sig);
        defs.widen_bounds(&sig.scope.requires, &mut sol, body.scope, &preserve);
        defs.complete_outs(&sig.scope.requires, &mut sol, body.scope);
        let own: Vec<Ty> = sol[n..].iter().flatten().map(Ty::concrete).collect();
        let types: Vec<Ty> = sol[..n]
            .iter()
            .map(|t| t.as_ref().map_or(Ty::Unknown, Ty::concrete))
            .collect();
        self.own_bounds(body, call, sig, n, &sol);
        if sol[n..].iter().any(Option::is_none) {
            if self.errors.len() == mistakes
                && !(matches!(want, Want::Ty(Ty::Unknown)) && !self.errors.is_empty())
            {
                let t = &defs.file.traits[k];
                let own_generics = &t.functions[fi].generics;
                for (offset, g) in own_generics.iter().enumerate() {
                    let p = n + offset;
                    if sol[p].is_none()
                        && !sig.scope.invalid[p]
                        && !t.generics.iter().any(|h| h.name == g.name)
                        && !own_generics[..offset].iter().any(|h| h.name == g.name)
                        && (sig.scope.requires.iter().any(|r| {
                            r.types
                                .iter()
                                .zip(&defs.outs[r.of])
                                .any(|(ty, out)| *out && ty.mentions(p))
                        }) || only_result(p))
                    {
                        self.errors.push(Error::new(
                            call.pos,
                            format!("cannot tell what `{}` is for `{}`", g.name, call.callee),
                        ));
                    }
                }
            }
            self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
            return Ty::Unknown;
        }
        match defs.find(k, &types, body.scope, &mut Vec::new()) {
            Found::Yes(all, impl_idx) => {
                let differs =
                    (sol.iter().zip(&all).zip(outs))
                        .enumerate()
                        .any(|(p, ((t, a), out))| {
                            *out && ((*a == Ty::Unknown
                                && (sig.params.iter().any(|(_, ty)| ty.mentions(p))
                                    || sig.gives.mentions(p)))
                                || t.as_ref().is_some_and(|t| !defs.out_matches(k, p, a, t)))
                        });
                if differs {
                    self.errors.push(Error::new(
                        call.pos,
                        format!(
                            "the types given for `{}` are not those its implementation for \
                             {} has",
                            defs.file.traits[k].name,
                            defs.types_of(k, &types, body.scope)
                        ),
                    ));
                    self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
                    return Ty::Unknown;
                }
                if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                    match &impl_idx {
                        By::Impl(i, args) if !types.iter().any(Ty::has_param) => {
                            let mut full = args.clone();
                            full.extend(own.clone());
                            self.resolved_calls.insert(
                                addr(call),
                                ResolvedCall::Direct(Template::Impl(*i, fi), full),
                            );
                        }
                        By::Impl(..) | By::Bound => {
                            self.resolved_calls.insert(
                                addr(call),
                                ResolvedCall::BoundTrait(k, fi, all.clone(), own.clone()),
                            );
                        }
                        By::Given => {}
                    }
                }
                let mut resolved = all.clone();
                resolved.extend(own.clone());
                if let Some(places) = params_of(&sig.params, sig.by_position(), &call.args) {
                    for (arg, at) in call.args.iter().zip(places) {
                        let from = sig.params[at].1.solved(&before_widen);
                        let to = sig.params[at].1.subst(&resolved);
                        if from != to
                            && functions_calls_and_lambdas::list_stride_changes(defs, &from, &to)
                        {
                            self.errors.push(Error::new(
                                arg.value.pos(),
                                format!(
                                    "this gives {}, where {} is needed",
                                    defs.describe(&from, body.scope),
                                    defs.describe(&to, body.scope)
                                ),
                            ));
                        }
                    }
                }
                let bits = k == defs.bits;
                let function = defs.file.traits[k].functions[fi].name.as_str();
                let shifts =
                    (bits && function.starts_with("shift_")) || function == "wrapping_shift_left";
                if let (true, Ty::Int(t)) = (bits, &all[0]) {
                    body.facts.note_bit_call(call, sig, function, *t);
                }
                if shifts && self.errors.len() == mistakes {
                    self.shift(body, call, sig, &all[0]);
                }
                if matches!(function, "wrapping_div" | "wrapping_rem")
                    && self.errors.len() == mistakes
                {
                    self.wrapping_division(body, call, sig, &all[0]);
                }
                if !defs.file.traits[k].functions[fi].requires.is_empty()
                    && self.errors.len() == mistakes
                {
                    body.facts.sibling = Some(k);
                    self.contract_call(body, call, &defs.file.traits[k].functions[fi], sig);
                    body.facts.sibling = None;
                }
                let gives = sig.gives.subst(&resolved);
                let impl_fn = match impl_idx {
                    By::Impl(i, _) => defs.impls[i]
                        .as_ref()
                        .and_then(|info| info.fns[fi])
                        .map(|m| &defs.file.impls[i].functions[m]),
                    By::Bound | By::Given => None,
                };
                self.finish_call_comptime(body, call, sig, impl_fn, &gives, &resolved, mistakes);
                gives
            }
            Found::No => {
                self.errors
                    .push(self.no_implementation(body, call, k, &types));
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
                Ty::Unknown
            }
            Found::Two(a, b) => {
                self.errors.push(defs.ambiguous(call.pos, a, b));
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
                Ty::Unknown
            }
            Found::Unknown => {
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], mistakes);
                Ty::Unknown
            }
        }
    }

    /// Fills in `sol` the types the call writes in brackets after its trait,
    /// as `Describe[Note].describe(d)` does, which are those of the trait in
    /// order, and notes them for the call's copy. One that the arguments
    /// settled differently is reported.
    fn call_type_args(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        k: usize,
        sol: &mut [Option<Ty>],
    ) {
        if call.type_args.is_empty() {
            return;
        }
        let defs = self.defs;
        let arity = defs.outs[k].len();
        if call.type_args.len() != arity && call.type_args.len() != 1 {
            self.errors.push(Error::new(
                call.pos,
                format!(
                    "`{}` takes {}, and this gives {}",
                    defs.file.traits[k].name,
                    count(arity, "type"),
                    call.type_args.len()
                ),
            ));
            return;
        }
        let mut types: Vec<Ty> = Vec::new();
        for e in &call.type_args {
            let Some(t) = expr_type(e) else {
                self.errors.push(Error::new(e.pos(), "this is not a type"));
                return;
            };
            types.push(defs.resolve(&t, body.scope, &mut self.errors));
        }
        for (i, t) in types.iter().enumerate() {
            if t.unknown() {
                continue;
            }
            match &sol[i] {
                None => sol[i] = Some(t.clone()),
                Some(s) if agrees(s, t) => {}
                Some(_) => self.errors.push(Error::new(
                    call.type_args[i].pos(),
                    format!(
                        "the type written for `{}` is not the type its arguments give",
                        defs.file.traits[k].name
                    ),
                )),
            }
        }
        self.type_args.insert(addr(call), types);
    }

    /// Reports the types a call gives the type parameters of the trait's
    /// function that lack what a bound of the parameter asks.
    fn own_bounds(
        &mut self,
        body: &Body,
        call: &Call,
        sig: &Signature,
        n: usize,
        sol: &[Option<Ty>],
    ) {
        let defs = self.defs;
        for r in sig.scope.requires.iter().filter(|r| {
            r.types
                .iter()
                .any(|t| (n..sol.len()).any(|p| t.mentions(p)))
        }) {
            let types: Vec<Ty> = r.types.iter().map(|t| t.partial(sol)).collect();
            if types
                .iter()
                .zip(&defs.outs[r.of])
                .any(|(t, out)| !out && t.unknown())
            {
                continue;
            }
            match defs.meets_requirement(r, &types, body.scope, &mut Vec::new()) {
                Found::No => {
                    self.errors.push(defs.requirement_error(
                        call.pos,
                        r,
                        &types,
                        body.scope,
                        &call.callee,
                    ));
                }
                Found::Two(a, b) => self.errors.push(defs.ambiguous(call.pos, a, b)),
                Found::Yes(..) | Found::Unknown => {}
            }
        }
    }

    /// The error for a call of a function of trait `k` whose types no
    /// implementation is for.
    pub(super) fn no_implementation(
        &self,
        body: &Body,
        call: &Call,
        k: usize,
        types: &[Ty],
    ) -> Error {
        let defs = self.defs;
        if k == defs.convert()
            && let [Ty::Unit(from_inner, from_dim), Ty::Unit(to_inner, to_dim)] = types
            && from_dim != to_dim
        {
            let from_u = from_dim.format(&defs.file.units);
            let to_u = to_dim.format(&defs.file.units);
            match scale_ratio(from_dim, to_dim, &defs.resolved_units) {
                None => {
                    return Error::new(
                        call.pos,
                        format!(
                            "cannot convert `{}` to `{}`: units `{from_u}` and `{to_u}` have incompatible dimensions",
                            defs.text(&types[0], body.scope),
                            defs.text(&types[1], body.scope),
                        ),
                    );
                }
                Some((num, den))
                    if matches!(
                        (from_inner.as_ref(), to_inner.as_ref()),
                        (Ty::Int(_), Ty::Int(_))
                    ) && den != 1 =>
                {
                    return Error::new(
                        call.pos,
                        format!(
                            "cannot convert whole number `{}` to `{}` with `Convert.convert`: scaling by `{num} / {den}` would truncate whole numbers",
                            defs.text(&types[0], body.scope),
                            defs.text(&types[1], body.scope),
                        ),
                    )
                    .with_fix("divide explicitly (or convert through floats)");
                }
                Some((num, 1))
                    if let (Ty::Int(a), Ty::Int(b)) = (from_inner.as_ref(), to_inner.as_ref()) =>
                {
                    return Error::new(
                        call.pos,
                        format!(
                            "cannot convert `{}` to `{}`: multiplying `{}` by `{num}` does not fit `{}`",
                            defs.text(&types[0], body.scope),
                            defs.text(&types[1], body.scope),
                            defs.spelling(*a),
                            defs.spelling(*b),
                        ),
                    );
                }
                _ => {}
            }
        }
        // A whole number goes to a range that holds every value of it as it is.
        if k == defs.convert()
            && let [Ty::Int(from), Ty::Int(to)] = types
            && from != to
            && to.min() <= from.min()
            && from.max() <= to.max()
        {
            return Error::new(
                call.pos,
                format!(
                    "a wider range takes a narrower one with nothing written, so `{}` is taken \
                     where `{}` is needed as it is, and there is no `convert` between whole \
                     numbers",
                    defs.spelling(*from),
                    defs.spelling(*to)
                ),
            )
            .with_fix("write the value as it is");
        }
        // Only a trait of one type is given automatically, so only then
        // is a part to blame.
        let because = match types {
            [_, _] if k != defs.convert() => defs.blame(k, types, body.scope),
            [t] => defs.because(k, t, body.scope),
            [a, Ty::Enum(e, args)] if k == defs.convert() => {
                let (a, to) = (defs.text(a, body.scope), defs.text(&types[1], body.scope));
                let (a, to) = (format!("`{a}`"), format!("`{to}`"));
                let holding = defs.holding(*e, args, &types[0]);
                if defs.withouts.contains(&(k, Def::Enum(*e))) {
                    format!(
                        ", as `without Convert for {}` takes it away",
                        defs.file.enums[*e].name
                    )
                } else if holding.is_empty() {
                    format!(", as no case of {to} holds {a}")
                } else {
                    let cases: Vec<String> = holding.iter().map(|c| format!("`{c}`")).collect();
                    format!(
                        ", as the cases {} of {to} each hold {a}",
                        cases.join(" and ")
                    )
                }
            }
            _ => String::new(),
        };
        let because = if because.is_empty() {
            defs.unmet_ownership_bound(k, types, body.scope)
        } else {
            because
        };
        Error::new(
            call.pos,
            format!(
                "there is no implementation of `{}` for {}{because}",
                defs.file.traits[k].name,
                defs.types_of(k, types, body.scope)
            ),
        )
    }
}

impl Typed<'_> {
    /// The types of a call of a trait's function, `types` being those its
    /// arguments settle, with the ones that only its result names settled by
    /// the type the call was checked to give.
    pub(super) fn result_types(
        &self,
        call: &Call,
        sig: &Signature,
        env: &[Ty],
        types: Vec<Ty>,
    ) -> Vec<Ty> {
        let Some(result) = self.types.get(&addr(call)) else {
            return types;
        };
        let mut sol: Vec<Option<Ty>> = (types.into_iter())
            .map(|t| (t != Ty::Unknown).then_some(t))
            .collect();
        unify(&sig.gives, &result.subst(env), &mut sol);
        sol.into_iter().map(|t| t.unwrap_or(Ty::Unknown)).collect()
    }
}
