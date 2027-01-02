//! Checks struct, type alias, and enum definitions, recursive type and alias
//! cycles, struct construction and proof fields, field reads and assignments
//! (with module visibility), enum cases, and tuple expressions.

use super::*;

/// Whether a field of a struct is private to the module that defines it and
/// `at` is outside that module. The prelude and the file are in the same
/// module, so a field of a struct of the prelude is read by any file.
fn hidden(def: &crate::parser::Struct, field: &crate::parser::Field, at: Pos) -> bool {
    field.public.is_none() && of_library(def.pos) && module_of(def.pos) != module_of(at)
}

/// Whether `at` is in another module than the one that defines the struct,
/// which alone assigns its fields, `pub` or not. The prelude and the file are
/// one module.
fn abroad(def: &crate::parser::Struct, at: Pos) -> bool {
    of_library(def.pos) && module_of(def.pos) != module_of(at)
}

/// The error for a field that code outside the module of its struct assigns.
fn assigned_abroad(
    def: &crate::parser::Struct,
    field: &str,
    at: Pos,
    modules: &[(usize, String)],
) -> Error {
    let name = written_name(&def.name);
    let module = (modules.iter())
        .find(|(n, _)| *n == module_of(def.pos))
        .map_or("its own module", |(_, m)| m.as_str());
    Error::new(
        at,
        format!("the field `{field}` of `{name}` is assigned only in `{module}`, the module that defines `{name}`"),
    )
    .with_fix(format!("change it with a function of `{module}`"))
}

/// The error for a field that code outside its module reads or assigns. A
/// program cannot change a module of the library, so the fix there names the
/// function of that module that gives the field, as `raw_text` gives `text`,
/// when it has one.
fn private_field(def: &crate::parser::Struct, field: &str, at: Pos) -> Error {
    let name = written_name(&def.name);
    let error = Error::new(
        at,
        format!("the field `{field}` of `{name}` is private to the module that defines it"),
    );
    if !of_library(def.pos) {
        return error.with_fix(format!(
            "write `pub` before `{field}` where `{name}` is defined"
        ));
    }
    // The module that defines the struct writes the function in its source.
    let gives = library_names().find_map(|m| {
        let source = library_text(m);
        if !source.contains(&format!("pub struct {name} {{")) {
            return None;
        }
        source.lines().find_map(|line| {
            let head = line.strip_prefix("pub fn ")?;
            let (called, rest) = head.split_once('(')?;
            let own = rest.split_once(')')?.0;
            let takes = own.split_once(": ").is_some_and(|(_, ty)| ty == name);
            (called.ends_with(&format!("_{field}")) && takes).then(|| called.to_string())
        })
    });
    match gives {
        Some(f) => error.with_fix(format!(
            "read it with `{f}`, which the module that defines `{name}` gives"
        )),
        None => error.with_fix(format!(
            "`{field}` is the module's own, and the module gives no function for it"
        )),
    }
}

/// A struct or an enum, by its place among those of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Def {
    Struct(usize),
    Enum(usize),
}

/// The struct or the enum a type is, if it is one.
pub(super) fn head(t: &Ty) -> Option<Def> {
    match t {
        Ty::Struct(s, _) => Some(Def::Struct(*s)),
        Ty::Enum(e, _) => Some(Def::Enum(*e)),
        _ => None,
    }
}

/// The types a struct or an enum holds: those of its fields, or those its
/// cases hold.
fn held_types(file: &File, d: Def) -> Vec<&Type> {
    match d {
        Def::Struct(s) => (file.structs[s].fields.iter().map(|f| &f.ty))
            .chain(&file.structs[s].alias)
            .collect(),
        Def::Enum(e) => file.enums[e]
            .cases
            .iter()
            .filter_map(|c| c.ty.as_ref())
            .collect(),
    }
}

/// The struct or the enum the name written at `pos` is, if it is one.
fn def_at(defs: &Defs, pos: Pos, name: &str) -> Option<Def> {
    match defs.type_at(pos, name) {
        Some(Item::Struct(s)) => Some(Def::Struct(s)),
        Some(Item::Enum(e)) => Some(Def::Enum(e)),
        _ => None,
    }
}

/// Finds the structs and enums that hold themselves with no `List` between,
/// directly or through others, each of which is kept as the address of a
/// node of its scalars. Of those `reached`, refuses each that no value can be
/// made of, at its name, and each type that holds itself as a parameter of a
/// function it holds.
pub(super) fn cycles(defs: &mut Defs, reached: &[Def], errors: &mut Vec<Error>) {
    let file = defs.file;
    let all: Vec<Def> = (0..file.structs.len())
        .map(Def::Struct)
        .chain((0..file.enums.len()).map(Def::Enum))
        .collect();
    // What each holds in place, and what it names anywhere in its types.
    let edges = |in_place: bool| -> Vec<Vec<Def>> {
        (all.iter())
            .map(|&d| {
                let mut to = Vec::new();
                for ty in held_types(file, d) {
                    let names = match in_place {
                        true => held_names(defs, ty),
                        false => named(ty),
                    };
                    to.extend(
                        names
                            .into_iter()
                            .filter_map(|(n, pos)| def_at(defs, pos, n)),
                    );
                }
                to
            })
            .collect()
    };
    let (in_place, anywhere) = (edges(true), edges(false));
    let index = |d: Def| all.iter().position(|&a| a == d).expect("a definition");
    // Whether `to` is reached from `from` by one step or more.
    let reaches = |graph: &[Vec<Def>], from: Def, to: Def| {
        let mut seen: Vec<Def> = graph[index(from)].clone();
        let mut k = 0;
        while k < seen.len() {
            if seen[k] == to {
                return true;
            }
            for &next in &graph[index(seen[k])] {
                if !seen.contains(&next) {
                    seen.push(next);
                }
            }
            k += 1;
        }
        false
    };
    for &d in &all {
        let boxed = match d {
            Def::Struct(s) => file.structs[s].alias.is_none() && reaches(&in_place, d, d),
            Def::Enum(_) => reaches(&in_place, d, d),
        };
        match d {
            Def::Struct(s) => defs.boxed[s] = boxed,
            Def::Enum(e) => defs.boxed_enums[e] = boxed,
        }
    }
    for &d in reached {
        for ty in held_types(file, d) {
            for (name, pos) in function_params(ty) {
                if let Some(t) = def_at(defs, pos, name)
                    && (t == d || reaches(&anywhere, t, d))
                {
                    errors.push(Error::new(
                        pos,
                        format!(
                            "a type may not hold itself as a parameter of a function it holds, as `{}` does through `{name}`",
                            def_name(file, d)
                        ),
                    ));
                }
            }
        }
    }
    let pos = |d: Def| match d {
        Def::Struct(s) => file.structs[s].pos,
        Def::Enum(e) => file.enums[e].pos,
    };
    let unmade: Vec<Def> = (reached.iter().copied())
        .filter(|&d| match d {
            Def::Struct(s) => defs.boxed[s],
            Def::Enum(e) => defs.boxed_enums[e],
        })
        .filter(|&d| !buildable_def(defs, d, &[], &mut Vec::new()))
        .collect();
    for &d in &unmade {
        // A cycle of types none of which can be made is refused once, at the
        // name of the one declared first.
        let first = (unmade.iter())
            .filter(|&&o| o == d || reaches(&in_place, d, o) && reaches(&in_place, o, d))
            .min_by_key(|&&o| (pos(o).line, pos(o).col))
            .copied();
        if first == Some(d) {
            let name = def_name(file, d);
            errors.push(Error::new(
                pos(d),
                format!(
                    "no value of `{name}` can be made, as every way to make one needs a `{name}` already"
                ),
            ));
        }
        match d {
            Def::Struct(s) => defs.cyclic[s] = true,
            Def::Enum(e) => defs.cyclic_enums[e] = true,
        }
    }
}

/// The name a struct or an enum is declared with.
fn def_name(file: &File, d: Def) -> &str {
    match d {
        Def::Struct(s) => &file.structs[s].name,
        Def::Enum(e) => &file.enums[e].name,
    }
}

/// Every name in a type, in any place, with where it is.
fn named(t: &Type) -> Vec<(&str, Pos)> {
    fn names<'a>(t: &'a Type, out: &mut Vec<(&'a str, Pos)>) {
        if !t.name.is_empty() {
            out.push((t.name.as_str(), t.pos));
        }
        for a in &t.args {
            names(a, out);
        }
    }
    let mut out = Vec::new();
    names(t, &mut out);
    out
}

/// Every name in the types of the parameters of each function type in a
/// type, with where it is.
fn function_params(t: &Type) -> Vec<(&str, Pos)> {
    let mut out = Vec::new();
    if t.function {
        for p in &t.args[..t.args.len().saturating_sub(1)] {
            out.extend(named(p));
        }
    }
    for a in &t.args {
        out.extend(function_params(a));
    }
    out
}

/// Whether a value of the struct or the enum can be made, with each of its
/// type parameters one that can be made as `params` says, when those in
/// `making` are taken as ones that cannot, as they are being made: a struct
/// whose every field can be made, or an enum with a case that holds nothing
/// or holds what can be made.
fn buildable_def(defs: &Defs, d: Def, params: &[bool], making: &mut Vec<(Def, Vec<bool>)>) -> bool {
    let key = (d, params.to_vec());
    if making.contains(&key) {
        return false;
    }
    making.push(key);
    let file = defs.file;
    let generics = match d {
        Def::Struct(s) => &file.structs[s].generics,
        Def::Enum(e) => &file.enums[e].generics,
    };
    let env: Vec<(&str, bool)> = (generics.iter())
        .enumerate()
        .map(|(i, g)| (g.name.as_str(), params.get(i).copied().unwrap_or(true)))
        .collect();
    let can = |t: &Type, making: &mut Vec<(Def, Vec<bool>)>| buildable(defs, t, &env, making);
    let found = match d {
        Def::Struct(s) => (file.structs[s].fields.iter())
            .map(|f| &f.ty)
            .chain(&file.structs[s].alias)
            .all(|t| can(t, making)),
        Def::Enum(e) => {
            (file.enums[e].cases.iter()).any(|c| c.ty.as_ref().is_none_or(|t| can(t, making)))
        }
    };
    making.pop();
    found
}

/// Whether a value of the type can be made, with the type parameters of
/// `env` ones that can be made as it says.
fn buildable(
    defs: &Defs,
    t: &Type,
    env: &[(&str, bool)],
    making: &mut Vec<(Def, Vec<bool>)>,
) -> bool {
    if t.function {
        return true;
    }
    if let Some(&(_, can)) = env.iter().find(|(n, _)| *n == t.name) {
        return can;
    }
    if let Some(d) = def_at(defs, t.pos, &t.name) {
        let params: Vec<bool> = t
            .args
            .iter()
            .map(|a| buildable(defs, a, env, making))
            .collect();
        return buildable_def(defs, d, &params, making);
    }
    // A list or a slice may be empty, and a tuple or an array holds its parts.
    if matches!(t.name.as_str(), "List" | "Slice") {
        return true;
    }
    t.args.iter().all(|a| buildable(defs, a, env, making))
}

/// Every name in a type that the type holds in place, with where it is: its
/// own, and those of the types in its brackets, but not those of the
/// elements of a `List`, which are held out of line.
fn held_names<'a>(defs: &Defs, t: &'a Type) -> Vec<(&'a str, Pos)> {
    fn names<'a>(defs: &Defs, t: &'a Type, out: &mut Vec<(&'a str, Pos)>) {
        if !t.name.is_empty() {
            out.push((t.name.as_str(), t.pos));
        }
        if t.function || t.name == "List" && defs.type_at(t.pos, "List").is_none() {
            return;
        }
        for a in &t.args {
            names(defs, a, out);
        }
    }
    let mut out = Vec::new();
    names(defs, t, &mut out);
    out
}

impl<'a> Checker<'a> {
    /// Checks a struct: its type parameters, each named by a field, and its
    /// fields, each named once, each of a type there is.
    pub(super) fn structure(&mut self, s: usize) {
        let defs = self.defs;
        let def = &defs.file.structs[s];
        let scope = &defs.struct_scopes[s];
        self.generics(&def.generics, &format!("`{}`", def.name), Owner::Struct);
        for g in &def.generics {
            let named = def
                .fields
                .iter()
                .map(|f| &f.ty)
                .chain(def.fields.iter().filter_map(|f| f.function.as_ref()))
                .chain(&def.alias)
                .any(|t| type_names(t).iter().any(|(n, _)| *n == g.name));
            if !named {
                self.errors.push(Error::unsupported(
                    g.pos,
                    "a type parameter that no field's type names",
                ));
            }
        }
        if let Some(ty) = &def.alias {
            self.ty(ty, scope);
        }
        for (i, field) in def.fields.iter().enumerate() {
            if def.fields[..i].iter().any(|f| f.name == field.name) {
                self.errors.push(Error::new(
                    field.pos,
                    format!("`{}` is already a field of `{}`", field.name, def.name),
                ));
            }
            *defs.bound_params.borrow_mut() = def.fields[..i]
                .iter()
                .map(|prev| (prev.name.clone(), prev.ty.clone(), false))
                .collect();
            self.ty(&field.ty, scope);
            defs.bound_params.borrow_mut().clear();
        }
        for (field, ty) in def.fields.iter().zip(&defs.fields[s]) {
            if let Some(value) = &field.default {
                self.default(value, ty, scope, Vec::new(), Vec::new(), false);
            }
        }
        // What a proof field says is a statement about the other fields.
        if let Some((function, signature)) = &defs.constructions[s] {
            self.contracts(function, signature);
        }
        self.check_struct_compound_proof_defs(s);
    }

    /// Checks an enum: its type parameters, each named by a case's type,
    /// and its cases, each named once, each of a type there is.
    pub(super) fn enumeration(&mut self, e: usize) {
        let defs = self.defs;
        let def = &defs.file.enums[e];
        let scope = &defs.enum_scopes[e];
        self.generics(&def.generics, &format!("`{}`", def.name), Owner::Enum);
        for g in &def.generics {
            let named = (def.cases.iter())
                .filter_map(|c| c.ty.as_ref())
                .any(|t| type_names(t).iter().any(|(n, _)| *n == g.name));
            if !named && e != defs.code {
                self.errors.push(Error::unsupported(
                    g.pos,
                    "a type parameter that no case's type names",
                ));
            }
        }
        for (i, case) in def.cases.iter().enumerate() {
            if def.cases[..i].iter().any(|c| c.name == case.name) {
                self.errors.push(Error::new(
                    case.pos,
                    format!("`{}` is already a case of `{}`", case.name, def.name),
                ));
            }
            if let Some(t) = &case.ty {
                self.ty(t, scope);
            }
        }
    }

    /// Checks a place being assigned: a `mut` binding, followed by struct
    /// fields, enforcing visibility, module ownership, and proof-field rules.
    pub(super) fn place(
        &mut self,
        body: &Body,
        name: &str,
        pos: Pos,
        fields: &[(String, Pos)],
        indexed: bool,
    ) -> Option<Ty> {
        let defs = self.defs;
        let Some(at) = body.names.iter().position(|(n, _)| n == name) else {
            self.errors.push(Error::new(
                pos,
                format!(
                    "there is no name `{name}` defined before this{}",
                    body.in_owner()
                ),
            ));
            return None;
        };
        if !body.vars.iter().any(|v| v == name) {
            self.errors.push(not_a_var(body, name, pos, at));
            return None;
        }
        let mut ty = body.names[at].1.clone();
        let mut refused_abroad = false;
        for (k, (field, pos)) in fields.iter().enumerate() {
            ty = match ty {
                Ty::Struct(s, args) => {
                    let def = &defs.file.structs[s];
                    match def.fields.iter().position(|f| &f.name == field) {
                        Some(at) => {
                            if hidden(def, &def.fields[at], *pos) {
                                self.errors.push(private_field(def, field, *pos));
                            } else if abroad(def, *pos) && !refused_abroad {
                                // A field of a field is refused once, at the first.
                                refused_abroad = true;
                                let modules = &defs.file.modules;
                                self.errors.push(assigned_abroad(def, field, *pos, modules));
                            }
                            let held: Vec<&str> =
                                fields[..k].iter().map(|(f, _)| f.as_str()).collect();
                            let held = [name].into_iter().chain(held).collect::<Vec<_>>();
                            let prefix = held.join(".");
                            if k + 1 == fields.len() {
                                self.refuse_named_field(def, field, *pos, &prefix, indexed);
                            }
                            let mut field_ty = defs.fields[s][at].subst(&args);
                            let mut dyn_vars = Vec::new();
                            field_ty.collect_dyn_vars(&mut dyn_vars);
                            if !dyn_vars.is_empty() {
                                let map = struct_field_dim_map(defs, s, &args, &prefix);
                                field_ty = field_ty.subst_dims(&map);
                            }
                            field_ty
                        }
                        None => {
                            if let Some(vec_len) = defs.gpu_vec_len(s) {
                                match parse_vec_swizzle(vec_len, field) {
                                    SwizzleParse::Valid(_) => {
                                        self.errors.push(Error::new(
                                            *pos,
                                            format!(
                                                "cannot assign to swizzle `{field}` on `{}`: vector swizzles are read-only",
                                                def.name
                                            ),
                                        ));
                                        return None;
                                    }
                                    SwizzleParse::Mixed => {
                                        self.errors.push(Error::new(
                                            *pos,
                                            format!(
                                                "cannot mix `xyzw` and `rgba` components in swizzle `{field}`"
                                            ),
                                        ));
                                        return None;
                                    }
                                    SwizzleParse::OutOfBounds(ch) => {
                                        self.errors.push(Error::new(
                                            *pos,
                                            format!(
                                                "swizzle `{field}` accesses component `{ch}`, which is out of bounds for `{}`",
                                                def.name
                                            ),
                                        ));
                                        return None;
                                    }
                                    SwizzleParse::TooLong => {
                                        self.errors.push(Error::new(
                                            *pos,
                                            format!(
                                                "swizzle `{field}` has {} components; vector swizzles have 2 to 4 components",
                                                field.len()
                                            ),
                                        ));
                                        return None;
                                    }
                                    SwizzleParse::NotSwizzle => {}
                                }
                            }
                            self.errors.push(Error::new(
                                *pos,
                                format!("`{}` has no field named `{field}`", def.name),
                            ));
                            return None;
                        }
                    }
                }
                Ty::Unknown => return None,
                given => {
                    self.errors.push(Error::new(
                        *pos,
                        format!(
                            "the field `{field}` is assigned in {}, which is not a struct",
                            defs.describe(&given, body.scope)
                        ),
                    ));
                    return None;
                }
            };
        }
        Some(ty)
    }

    /// Refuses the assignment of a field that a proof field's statement, or
    /// the type of another field, names: it would leave the proof proving what
    /// is no longer so. Assigning an element of a list field (`indexed`) does
    /// not change its size, so a proof field that only names `field.size` is
    /// still true.
    fn refuse_named_field(
        &mut self,
        def: &Struct,
        field: &str,
        pos: Pos,
        held: &str,
        indexed: bool,
    ) {
        for other in &def.fields {
            if other.name == field || !names_the_field(&other.ty, field) {
                continue;
            }
            if indexed && only_names_size(&other.ty, field) {
                continue;
            }
            let message = if other.ty.statement.is_some() {
                format!(
                    "`{field}` cannot be assigned, as `{}` is a proof about it",
                    other.name
                )
            } else {
                format!(
                    "`{field}` cannot be assigned, as the type of `{}` names it",
                    other.name
                )
            };
            // The value is built again with the other fields as they are read.
            let data = def.fields.iter().filter(|f| f.ty.statement.is_none());
            let given: Vec<String> = data
                .map(|f| match f.name == field {
                    true => format!("{}: e", f.name),
                    false => format!("{0}: {held}.{0}", f.name),
                })
                .collect();
            let of = crate::values::copy_of(&def.name)
                .map_or(written_name(&def.name), |(template, _)| template);
            let fix = format!("build the value again, as `{of}({})`", given.join(", "));
            self.errors.push(Error::new(pos, message).with_fix(fix));
            return;
        }
    }

    /// Checks `of.name`: a qualified enum case, a built-in `size`/`bytes` field
    /// on lists/slices/text, or a struct field read.
    pub(super) fn field_expr(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        name: &str,
        pos: Pos,
        want: &Want,
    ) -> Ty {
        let defs = self.defs;
        if let Some((e, alias_args)) = defs.qualified_case(of, &body.names) {
            let merged = Defs::merge_enum_want(e, alias_args, want);
            return self.case(
                body,
                Some(e),
                name,
                of.pos(),
                pos,
                None,
                merged.as_ref().unwrap_or(want),
            );
        }
        match self.expr(body, of, &Want::Any) {
            ty if self.defs.is_sized(&ty) && name == "size" => Ty::Int(Int::U64),
            Ty::Text if name == "bytes" => Ty::slice(Ty::Int(Int::U8)),
            Ty::List(_) | Ty::Slice(_) => {
                self.errors.push(Error::new(
                    pos,
                    format!("a list has no field named `{name}`"),
                ));
                Ty::Unknown
            }
            Ty::Struct(s, args) => {
                let def = &defs.file.structs[s];
                match def.fields.iter().position(|f| f.name == name) {
                    Some(at) => {
                        if hidden(def, &def.fields[at], pos) {
                            self.errors.push(private_field(def, name, pos));
                        }
                        let held = match defs.fields[s][at].subst(&args) {
                            // A function that is not known yet is of the
                            // function type the field is written with.
                            Ty::Param(_) if defs.field_items[s][at].is_some() => {
                                let items = defs.field_items[s][at].as_ref();
                                Ty::func(
                                    items
                                        .expect("checked")
                                        .iter()
                                        .map(|t| t.subst(&args))
                                        .collect(),
                                )
                            }
                            held => held,
                        };
                        let mut dyn_vars = Vec::new();
                        held.collect_dyn_vars(&mut dyn_vars);
                        if dyn_vars.is_empty() {
                            return held;
                        }
                        match expr_dyn_path(of) {
                            Some((root, base_path)) if !body.vars.iter().any(|v| v == root) => {
                                let map = struct_field_dim_map(defs, s, &args, &base_path);
                                held.subst_dims(&map)
                            }
                            Some((root, _)) => {
                                self.errors.push(
                                    Error::new(
                                        pos,
                                        format!(
                                            "cannot project dependent field `{name}` from `mut` binding `{root}`"
                                        ),
                                    )
                                    .with_fix(format!(
                                        "bind `{root}` to an immutable name first, as `x = {root}`"
                                    )),
                                );
                                Ty::Unknown
                            }
                            None => {
                                let sname = written_name(&def.name);
                                self.errors.push(
                                    Error::new(
                                        pos,
                                        format!(
                                            "cannot project dependent field `{name}` from a temporary `{sname}` value"
                                        ),
                                    )
                                    .with_fix(format!(
                                        "bind the `{sname}` to an immutable name first"
                                    )),
                                );
                                Ty::Unknown
                            }
                        }
                    }
                    None => {
                        if let Some(vec_len) = defs.gpu_vec_len(s) {
                            match parse_vec_swizzle(vec_len, name) {
                                SwizzleParse::Valid(indices) => {
                                    if let Some(target_struct) = defs.gpu_vec_struct(indices.len())
                                    {
                                        return Ty::Struct(target_struct, Vec::new());
                                    }
                                }
                                SwizzleParse::Mixed => {
                                    self.errors.push(Error::new(
                                        pos,
                                        format!(
                                            "cannot mix `xyzw` and `rgba` components in swizzle `{name}`"
                                        ),
                                    ));
                                    return Ty::Unknown;
                                }
                                SwizzleParse::OutOfBounds(ch) => {
                                    self.errors.push(Error::new(
                                        pos,
                                        format!(
                                            "swizzle `{name}` accesses component `{ch}`, which is out of bounds for `{}`",
                                            def.name
                                        ),
                                    ));
                                    return Ty::Unknown;
                                }
                                SwizzleParse::TooLong => {
                                    self.errors.push(Error::new(
                                        pos,
                                        format!(
                                            "swizzle `{name}` has {} components; vector swizzles have 2 to 4 components",
                                            name.len()
                                        ),
                                    ));
                                    return Ty::Unknown;
                                }
                                SwizzleParse::NotSwizzle => {}
                            }
                        }
                        self.errors.push(Error::new(
                            pos,
                            format!("`{}` has no field named `{name}`", def.name),
                        ));
                        Ty::Unknown
                    }
                }
            }
            Ty::Unknown => Ty::Unknown,
            given => {
                self.errors.push(Error::new(
                    pos,
                    format!(
                        "the field `{name}` is read from {}, which is not a struct",
                        defs.describe(&given, body.scope)
                    ),
                ));
                Ty::Unknown
            }
        }
    }

    /// Checks a tuple expression against what is wanted of each element.
    pub(super) fn tuple_expr(&mut self, body: &mut Body<'a>, items: &[Expr], want: &Want) -> Ty {
        if let Some(cands) = self.tuple_candidates.take()
            && !cands.is_empty()
            && cands.iter().all(|c| c.len() == items.len())
        {
            return self.tuple_expr_from_candidates(body, items, cands);
        }
        let defs = self.defs;
        // What is wanted of each element, where it is known.
        let wants: Vec<Want> = match want {
            Want::Ty(Ty::Tuple(of)) if of.len() == items.len() => (of.iter())
                .map(|t| match t {
                    Ty::Unknown => Want::Any,
                    t => Want::Ty(t.clone()),
                })
                .collect(),
            Want::Ty(Ty::Enum(e, args))
                if !defs.withouts.contains(&(defs.convert(), Def::Enum(*e)))
                    && !args.iter().any(Ty::unknown) =>
            {
                let tuple_cases: Vec<Vec<Ty>> = defs.cases[*e]
                    .iter()
                    .filter_map(|held| match held.as_ref()?.subst(args) {
                        Ty::Tuple(of) if of.len() == items.len() => Some(of),
                        _ => None,
                    })
                    .collect();
                if tuple_cases.len() == 1 {
                    (tuple_cases[0].iter())
                        .map(|t| match t {
                            Ty::Unknown => Want::Any,
                            t => Want::Ty(t.clone()),
                        })
                        .collect()
                } else {
                    vec![Want::Any; items.len()]
                }
            }
            Want::Ty(Ty::Unknown) => vec![Want::Ty(Ty::Unknown); items.len()],
            _ => vec![Want::Any; items.len()],
        };
        let mut given: Vec<Ty> = (items.iter().zip(&wants))
            .map(|(item, want)| self.expr(body, item, want))
            .collect();
        // A range is taken as an element where the element the tuple is
        // asked for is a range, as it is taken anywhere a type is needed.
        for ((item, got), want) in items.iter().zip(&mut given).zip(&wants) {
            if let (Ty::Int(g), Want::Ty(Ty::Int(n))) = (&*got, want) {
                let (g, n) = (*g, *n);
                if g != n {
                    self.widened.insert(addr(item), n);
                    if !n.holds(g) {
                        self.enters(body, item, (g, n));
                    }
                    *got = Ty::Int(n);
                }
            } else if let Want::Ty(Ty::Enum(e, args)) = want
                && *got != Ty::Enum(*e, args.clone())
                && self.try_wrap_enum(body, item, got, *e, args)
            {
                *got = Ty::Enum(*e, args.clone());
            }
        }
        Ty::tuple(given)
    }

    /// Checks a tuple argument to a trait call using candidate tuple types
    /// from matching `impl`s (or in-scope bounds), evaluating non-literal
    /// elements first so they narrow the candidates before float literals are
    /// checked.
    fn tuple_expr_from_candidates(
        &mut self,
        body: &mut Body<'a>,
        items: &[Expr],
        mut cands: Vec<Vec<Ty>>,
    ) -> Ty {
        let mut given = vec![Ty::Unknown; items.len()];
        let unique_at = |cands: &[Vec<Ty>], idx: usize| -> Option<Ty> {
            let first = cands.first()?.get(idx)?;
            if first.unknown() {
                return None;
            }
            cands
                .iter()
                .all(|c| c[idx] == *first)
                .then(|| first.clone())
        };
        for (j, item) in items.iter().enumerate() {
            if float_written(item) {
                continue;
            }
            let item_want = unique_at(&cands, j).map_or(Want::Any, Want::Ty);
            let got = self.expr(body, item, &item_want);
            if !got.unknown() {
                cands.retain(|c| match (&c[j], &got) {
                    (Ty::Unknown, _) => true,
                    (Ty::Int(n), Ty::Int(g)) => n.holds(*g),
                    (cand, got) => agrees(cand, got),
                });
            }
            given[j] = got;
        }
        for (j, item) in items.iter().enumerate() {
            if !float_written(item) {
                continue;
            }
            let item_want = unique_at(&cands, j).map_or(Want::Any, Want::Ty);
            given[j] = self.expr(body, item, &item_want);
        }
        for (j, (item, got)) in items.iter().zip(&mut given).enumerate() {
            if let Some(want_ty) = unique_at(&cands, j) {
                if let (Ty::Int(g), Ty::Int(n)) = (&*got, &want_ty) {
                    let (g, n) = (*g, *n);
                    if g != n {
                        self.widened.insert(addr(item), n);
                        if !n.holds(g) {
                            self.enters(body, item, (g, n));
                        }
                        *got = Ty::Int(n);
                    }
                } else if let Ty::Enum(e, args) = &want_ty
                    && *got != Ty::Enum(*e, args.clone())
                    && self.try_wrap_enum(body, item, got, *e, args)
                {
                    *got = Ty::Enum(*e, args.clone());
                }
            }
        }
        Ty::tuple(given)
    }

    /// Checks a case named `name`: of enum `e` if it is written in full, or
    /// else of the enum `want` expects. `pos` is where it starts, and `at`
    /// where its name is.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn case(
        &mut self,
        body: &mut Body<'a>,
        e: Option<usize>,
        name: &str,
        pos: Pos,
        at: Pos,
        payload: Option<&Expr>,
        want: &Want,
    ) -> Ty {
        let defs = self.defs;
        let quiet = Want::Ty(Ty::Unknown);
        let expected = match want {
            Want::Ty(t) => Some(t),
            Want::Any | Want::Unused | Want::Proof => None,
        };
        let error = |checker: &mut Self, body: &mut Body<'a>, error: Option<Error>| {
            checker.errors.extend(error);
            if let Some(p) = payload {
                checker.expr(body, p, &quiet);
            }
            Ty::Unknown
        };
        let e = match (e, expected) {
            (Some(e), _) => e,
            (None, Some(Ty::Enum(e, _))) => *e,
            (None, Some(Ty::Unknown)) => return error(self, body, None),
            (None, Some(t)) => {
                let needed = defs.describe(t, body.scope);
                let message = format!("`.{name}` is a case of an enum, where {needed} is needed");
                return error(self, body, Some(Error::new(pos, message)));
            }
            (None, None) => {
                let message = format!("the enum of `.{name}` is not known here");
                let fix = "write the enum's name before the dot, or give the binding a type";
                return error(self, body, Some(Error::new(pos, message).with_fix(fix)));
            }
        };
        let def = &defs.file.enums[e];
        let Some(k) = defs.case_of(e, name) else {
            let message = format!("`{}` has no case named `{name}`", def.name);
            return error(self, body, Some(Error::new(at, message)));
        };
        let vars = &defs.enum_scopes[e];
        let mut sol: Vec<Option<Ty>> = match expected {
            Some(Ty::Enum(f, args)) if *f == e => (args.iter())
                .map(|t| (!t.unknown()).then(|| t.clone()))
                .collect(),
            _ => vec![None; def.generics.len()],
        };
        let before = self.errors.len();
        match (&defs.cases[e][k], payload) {
            (Some(pattern), Some(p)) => {
                // A payload whose type nothing has settled yet is found from
                // the payload itself.
                let wanted = match pattern.partial(&sol) {
                    Ty::Unknown => Want::Any,
                    t => Want::Ty(t),
                };
                let gives = self.expr(body, p, &wanted);
                if gives.unknown() {
                    return Ty::Unknown;
                }
                self.settled = true;
                self.fit(body, p, &gives, pattern, &mut sol, vars);
                self.settled = false;
            }
            (Some(pattern), None) if pattern.solved(&sol) == Ty::Nothing => {}
            (Some(pattern), None) => {
                let holds = defs.describe_pattern(pattern, &sol, vars, body.scope);
                let message = format!("`.{name}` holds {holds}, and none is given");
                return error(self, body, Some(Error::new(pos, message)));
            }
            (None, Some(p)) => {
                let message = format!("`.{name}` holds nothing, so it takes no value");
                return error(self, body, Some(Error::new(p.pos(), message)));
            }
            (None, None) => {}
        }
        if self.errors.len() > before || self.function_for_parameter(&sol, pos) {
            return Ty::Unknown;
        }
        if let Some(g) = sol.iter().position(Option::is_none) {
            self.errors.push(Error::new(
                pos,
                format!(
                    "the type `{}` of `{}` is not known here",
                    def.generics[g].name, def.name
                ),
            ));
            return Ty::Unknown;
        }
        if defs.cyclic_enums[e] {
            return Ty::Unknown;
        }
        Ty::enumeration(e, sol.into_iter().map(|t| t.expect("solved")).collect())
    }

    /// Checks a qualified enum case written with arguments, as `Option.some(x)`.
    pub(super) fn qualified_case(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        e: usize,
        want: &Want,
    ) -> Ty {
        let quiet = Want::Ty(Ty::Unknown);
        let mut ok = true;
        for (i, arg) in call.args.iter().enumerate() {
            if let Some((_, pos)) = &arg.name {
                self.errors.push(Error::new(
                    *pos,
                    "the value a case holds is given by position",
                ));
                ok = false;
            } else if i > 0 {
                self.errors.push(Error::new(
                    arg.value.pos(),
                    "a case holds one value, and this is one more",
                ));
                ok = false;
            }
        }
        if !ok {
            for arg in &call.args {
                self.expr(body, &arg.value, &quiet);
            }
            return Ty::Unknown;
        }
        let payload = call.args.first().map(|a| &a.value);
        let (callee, pos, at) = (&call.callee, call.pos, call.name_pos);
        self.case(body, Some(e), callee, pos, at, payload, want)
    }

    /// Checks the construction of struct `s`, which gives each of its
    /// fields once by name, in any order, except those it leaves to their
    /// defaults.
    pub(super) fn construction(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        s: usize,
        want: &Want,
    ) -> Ty {
        let defs = self.defs;
        let def = &defs.file.structs[s];
        let vars = &defs.struct_scopes[s];
        let mut sol: Vec<Option<Ty>> = match want {
            Want::Ty(Ty::Struct(t, args)) if *t == s => (args.iter())
                .map(|t| (!t.unknown()).then(|| t.clone()))
                .collect(),
            _ => vec![None; vars.names.len()],
        };
        let mut given = vec![false; def.fields.len()];
        let mut by_position = false;
        if let Some(field) = def.fields.iter().find(|f| hidden(def, f, call.pos)) {
            self.errors.push(
                Error::new(
                    call.pos,
                    format!(
                        "`{}` has the private field `{}`, so only the module that defines it builds one",
                        written_name(&def.name),
                        field.name
                    ),
                )
                .with_fix(format!(
                    "call a `pub` function of that module that gives a `{}`",
                    written_name(&def.name)
                )),
            );
        }
        let before = self.errors.len();
        let mut unknown = false;
        let mut needed_dims = Vec::new();
        for ft in &defs.fields[s] {
            ft.collect_dyn_vars(&mut needed_dims);
        }
        let has_dep_fields = !needed_dims.is_empty();
        if let Some(base) = call.base() {
            let base_want = Want::Ty(Ty::structure(
                s,
                sol.iter()
                    .map(|t| t.clone().unwrap_or(Ty::Unknown))
                    .collect(),
            ));
            let base_gives = self.expr(body, &base.value, &base_want);
            unknown |= base_gives.unknown();
            let pattern = Ty::structure(s, (0..vars.names.len()).map(Ty::Param).collect());
            self.settled = true;
            self.fit(body, &base.value, &base_gives, &pattern, &mut sol, vars);
            self.settled = false;
        }
        let (dim_subst, bad_dims, base_dim_map) = if has_dep_fields {
            self.struct_dim_subst(body, call, s, &needed_dims)
        } else {
            (Vec::new(), Vec::new(), None)
        };
        for arg in call.field_args() {
            let field = (arg.name.as_ref())
                .and_then(|(name, _)| def.fields.iter().position(|f| &f.name == name));
            let is_compound_proof = field.is_some_and(|i| {
                def.fields[i].ty.statement.is_none() && defs.is_proof_ty(&defs.fields[s][i])
            });
            if is_compound_proof {
                if let Some(i) = field {
                    if given[i] {
                        self.errors.push(Error::new(
                            arg.name.as_ref().expect("named").1,
                            format!("the `{}` field is given twice", def.fields[i].name),
                        ));
                    } else {
                        given[i] = true;
                    }
                    self.types
                        .insert(addr(&arg.value), defs.fields[s][i].clone());
                }
                continue;
            }
            if let Expr::Lambda(l) = &arg.value
                && defs.env_of(l).is_none()
            {
                self.errors.push(Error::new(
                    l.pos,
                    "a lambda cannot be stored in a field, as it is only passed to a call",
                ));
                if let Some(i) = field {
                    given[i] = true;
                }
                by_position |= arg.name.is_none() && !arg.after;
                continue;
            }
            let field_ty = field.map(|i| {
                if has_dep_fields {
                    defs.fields[s][i]
                        .scrub_dyn_vars(&bad_dims)
                        .subst_dims(&dim_subst)
                } else {
                    defs.fields[s][i].clone()
                }
            });
            let wanted = match (field, &field_ty) {
                (Some(i), _) if def.fields[i].ty.statement.is_some() => Want::Proof,
                (Some(_), Some(ft)) => match ft.partial(&sol) {
                    // A type that is not known yet is not one a mistake
                    // already explains.
                    Ty::Unknown if *ft != Ty::Unknown => Want::Any,
                    t => Want::Ty(t),
                },
                _ => Want::Ty(Ty::Unknown),
            };
            let written =
                field.map(|i| (defs.fields[s][i].clone(), written_type(&def.fields[i].ty)));
            let (here, written) = written.unzip();
            let here: Ty = here.unwrap_or(Ty::Unknown);
            let gives = defs.writing(&here, written.clone(), || {
                self.expr(body, &arg.value, &wanted)
            });
            unknown |= gives.unknown();
            match &arg.name {
                None => {
                    if !by_position {
                        let mut error = Error::new(
                            arg.value.pos(),
                            format!("the fields of `{}` are given by name", def.name),
                        );
                        if let Some(at) = given.iter().position(|g| !g) {
                            error = error
                                .with_fix(format!("write `{}: ` before it", def.fields[at].name));
                        }
                        self.errors.push(error);
                    }
                    by_position = true;
                }
                Some((name, pos)) => match def.fields.iter().position(|f| &f.name == name) {
                    Some(i) if given[i] => self.errors.push(Error::new(
                        *pos,
                        format!("the `{name}` field is given twice"),
                    )),
                    Some(i) => {
                        given[i] = true;
                        let pattern = field_ty.as_ref().expect("field present");
                        // `Never` (an enum with no case) is accepted wherever
                        // any statement is owed.
                        if matches!(wanted, Want::Proof)
                            && matches!(&gives, Ty::Enum(e, _) if defs.file.enums[*e].cases.is_empty())
                        {
                            continue;
                        }
                        self.settled = true;
                        defs.writing(&here, written, || {
                            self.fit(body, &arg.value, &gives, pattern, &mut sol, vars)
                        });
                        self.settled = false;
                        // A lambda that reads names or a function parameter is of
                        // the function type the field is written with.
                        if let Some(declared) = &defs.field_items[s][i] {
                            let given_items = match &gives {
                                Ty::Struct(e, held) => defs.env_items(*e, held),
                                Ty::Fn(items) => Some(items.clone()),
                                _ => None,
                            };
                            if let Some(items) = given_items {
                                let wanted: Vec<Ty> = (declared.iter())
                                    .map(|t| t.subst(&sol_types(&sol)))
                                    .collect();
                                if !wanted.iter().any(Ty::unknown) && wanted != items {
                                    let (given, needed) = (Ty::func(items), Ty::func(wanted));
                                    let message = self.mismatch(
                                        body,
                                        &arg.value,
                                        defs.describe(&given, body.scope),
                                        defs.describe(&needed, body.scope),
                                    );
                                    self.errors.push(Error::new(arg.value.pos(), message));
                                }
                            }
                        }
                    }
                    None => self.errors.push(Error::new(
                        *pos,
                        format!("`{}` has no field named `{name}`", def.name),
                    )),
                },
            }
        }
        if has_dep_fields && let Some(base) = call.base() {
            for (i, f) in def.fields.iter().enumerate() {
                if given[i] {
                    continue;
                }
                let mut fvars = Vec::new();
                defs.fields[s][i].collect_dyn_vars(&mut fvars);
                if fvars.is_empty() {
                    continue;
                }
                let needed_ty = defs.fields[s][i]
                    .scrub_dyn_vars(&bad_dims)
                    .subst_dims(&dim_subst);
                let Some(ref base_map) = base_dim_map else {
                    if fvars.iter().all(|v| !bad_dims.contains(v)) {
                        let need = defs.describe(&needed_ty, body.scope);
                        self.errors.push(
                            Error::new(
                                base.value.pos(),
                                format!(
                                    "cannot copy dependent field `{}` from `..` of a `mut` or temporary value where {need} is needed",
                                    f.name
                                ),
                            )
                            .with_fix(format!(
                                "provide `{}: ` explicitly, or bind the base to an immutable name first",
                                f.name
                            )),
                        );
                    }
                    continue;
                };
                let base_ty = defs.fields[s][i].subst_dims(base_map);
                if let (Ty::DynArray(_, bd), Ty::DynArray(_, nd)) = (&base_ty, &needed_ty)
                    && !self.dyn_shapes_equal(body, bd, nd)
                {
                    let got = defs.describe(&base_ty, body.scope);
                    let need = defs.describe(&needed_ty, body.scope);
                    self.errors.push(Error::new(
                        base.value.pos(),
                        format!(
                            "field `{}` from `..` has type {got}, where {need} is needed",
                            f.name
                        ),
                    ));
                }
            }
        }
        if call.base().is_none() {
            let missing: Vec<&str> = (def.fields.iter())
                .zip(&given)
                .filter(|(f, given)| !**given && f.default.is_none() && f.ty.statement.is_none())
                .map(|(f, _)| f.name.as_str())
                .collect();
            // A field given by position may be one of those missing.
            if !missing.is_empty() && !by_position {
                self.errors.push(Error::new(
                    call.end,
                    format!("`{}` needs a value for {}", def.name, names(&missing)),
                ));
            }
        } else {
            let missing_proofs: Vec<&str> = (def.fields.iter().enumerate())
                .zip(&given)
                .filter(|((i, f), given)| {
                    !**given && f.ty.statement.is_none() && defs.is_proof_ty(&defs.fields[s][*i])
                })
                .map(|((_, f), _)| f.name.as_str())
                .collect();
            if !missing_proofs.is_empty() {
                self.errors.push(Error::new(
                    call.end,
                    format!(
                        "`{}` needs a value for {} when updated",
                        def.name,
                        names(&missing_proofs)
                    ),
                ));
            }
        }
        if defs.cyclic[s] {
            return Ty::Unknown;
        }
        if self.errors.len() == before && def.fields.iter().any(|f| f.ty.statement.is_some()) {
            self.owe_proof_fields(body, call, s);
        }
        if self.errors.len() == before
            && def
                .fields
                .iter()
                .enumerate()
                .any(|(i, f)| f.ty.statement.is_none() && defs.is_proof_ty(&defs.fields[s][i]))
        {
            self.check_struct_proof_fields(body, call, s, &sol);
        }
        if self.errors.len() == before && self.function_for_parameter(&sol, call.pos) {
            return Ty::Unknown;
        }
        if self.errors.len() == before
            && !unknown
            && let Some(g) = sol.iter().position(Option::is_none)
        {
            self.errors.push(Error::new(
                call.pos,
                format!(
                    "the type `{}` of `{}` is not known here",
                    vars.names[g].trim_end_matches("@function"),
                    def.name
                ),
            ));
        }
        let args = sol.into_iter().map(|t| t.unwrap_or(Ty::Unknown)).collect();
        Ty::structure(s, args)
    }

    /// Computes dimension substitutions for a struct construction whose fields
    /// include dependent array dimensions referencing earlier `Nat`/`Pos`
    /// fields of the same struct.
    #[allow(clippy::type_complexity)]
    fn struct_dim_subst(
        &mut self,
        body: &Body<'a>,
        call: &Call,
        s: usize,
        needed_dims: &[String],
    ) -> (
        Vec<(String, DynDim)>,
        Vec<String>,
        Option<Vec<(String, DynDim)>>,
    ) {
        let defs = self.defs;
        let def = &defs.file.structs[s];
        let base_dim_map = call.base().and_then(|base| {
            let (root, prefix) = expr_dyn_path(&base.value)?;
            if body.vars.iter().any(|v| v == root) {
                return None;
            }
            Some(struct_field_dim_map(defs, s, &[], &prefix))
        });

        let mut out = Vec::new();
        let mut bad = Vec::new();
        for dim_name in needed_dims {
            let Some(fi) = def.fields.iter().position(|f| &f.name == dim_name) else {
                bad.push(dim_name.clone());
                continue;
            };
            let explicit = call
                .field_args()
                .iter()
                .find(|a| a.name.as_ref().is_some_and(|(n, _)| n == dim_name));
            if let Some(arg) = explicit {
                if let Some((root, path)) = expr_dyn_path(&arg.value) {
                    if body.vars.iter().any(|v| v == root) {
                        self.errors.push(
                            Error::new(
                                arg.value.pos(),
                                format!(
                                    "`{root}` is `mut`, so it cannot be passed as array dimension `{dim_name}`"
                                ),
                            )
                            .with_fix(
                                "bind it to an immutable `Nat` name first, or pass an immutable binding",
                            ),
                        );
                        bad.push(dim_name.clone());
                    } else if let Some(Ty::Int(int)) = dyn_dim_ty(defs, &body.names, &path) {
                        if int.min() == int.max() && int.min() >= 0 {
                            out.push((dim_name.clone(), DynDim::Const(int.min() as u64)));
                        } else {
                            out.push((dim_name.clone(), DynDim::Var(path)));
                        }
                    } else {
                        bad.push(dim_name.clone());
                    }
                } else if let Some(v) = for_arrays::eval_const_nat(
                    &arg.value,
                    &|e| match e {
                        Expr::Name { name, .. } => body
                            .names
                            .iter()
                            .rfind(|(n, _)| n == name)
                            .map(|(_, t)| t.clone()),
                        _ => None,
                    },
                    &|n| body.lookup_const_int(n),
                ) && v >= 0
                    && let Ok(u) = u64::try_from(v)
                {
                    out.push((dim_name.clone(), DynDim::Const(u)));
                } else {
                    self.errors.push(
                        Error::new(
                            arg.value.pos(),
                            format!(
                                "array dimension `{dim_name}` must be an immutable `Nat` binding or a compile-time constant"
                            ),
                        )
                        .with_fix("bind the size to an immutable `Nat` name before passing it"),
                    );
                    bad.push(dim_name.clone());
                }
            } else if let Some(ref bmap) = base_dim_map {
                if let Some((_, d)) = bmap.iter().find(|(k, _)| k == dim_name) {
                    out.push((dim_name.clone(), d.clone()));
                } else {
                    bad.push(dim_name.clone());
                }
            } else if let Some(base) = call.base() {
                self.errors.push(
                    Error::new(
                        base.value.pos(),
                        format!(
                            "updating `{}` without `{dim_name}` requires an immutable base binding",
                            written_name(&def.name)
                        ),
                    )
                    .with_fix(format!(
                        "bind the `{}` to an immutable name first, or pass `{dim_name}: ` explicitly",
                        written_name(&def.name)
                    )),
                );
                bad.push(dim_name.clone());
            } else if let Some(default) = &def.fields[fi].default
                && let Some(v) = for_arrays::eval_const_nat(default, &|_| None, &|_| None)
                && v >= 0
                && let Ok(u) = u64::try_from(v)
            {
                out.push((dim_name.clone(), DynDim::Const(u)));
            } else {
                bad.push(dim_name.clone());
            }
        }
        (out, bad, base_dim_map)
    }

    /// A construction owes the proof of each proof field of the struct: one
    /// written for it is of the statement with the values given put in, and
    /// one left out is built by `arith` from what is known.
    fn owe_proof_fields(&mut self, body: &mut Body<'a>, call: &Call, s: usize) {
        let defs = self.defs;
        let def = &defs.file.structs[s];
        let Some((function, signature)) = &defs.constructions[s] else {
            return;
        };
        let mut next = 0;
        let mut explicit = Vec::new();
        let mut given_places = vec![false; def.fields.len()];
        for arg in call.field_args() {
            let place = match &arg.name {
                Some((name, _)) => def.fields.iter().position(|f| &f.name == name),
                None => {
                    next += 1;
                    Some(next - 1)
                }
            };
            if let Some(place) = place {
                given_places[place] = true;
                explicit.push((&arg.value, place));
            }
        }
        let mut synthetic: Vec<(Expr, usize)> = Vec::new();
        let mut temp_types: Vec<usize> = Vec::new();
        if let Some(base) = call.base() {
            let base_type_args = match self.types.get(&addr(&base.value)) {
                Some(Ty::Struct(_, type_args)) => type_args.clone(),
                _ => Vec::new(),
            };
            for (i, field) in def.fields.iter().enumerate() {
                if !given_places[i]
                    && field.ty.statement.is_none()
                    && !defs.is_proof_ty(&defs.fields[s][i])
                {
                    synthetic.push((
                        Expr::Field {
                            of: Box::new(base.value.clone()),
                            name: field.name.clone(),
                            pos: base.value.pos(),
                        },
                        i,
                    ));
                }
            }
            for (expr, i) in &synthetic {
                let Expr::Field { of, .. } = expr else {
                    unreachable!()
                };
                // Register types for the cloned base chain so proof checking
                // can recover the struct's type and its proof field facts.
                let mut orig_cur = &base.value;
                let mut clone_cur = &**of;
                loop {
                    if let Some(ty) = self.types.get(&addr(orig_cur)).cloned() {
                        let key = addr(clone_cur);
                        self.types.insert(key, ty);
                        temp_types.push(key);
                    }
                    match (orig_cur, clone_cur) {
                        (Expr::Field { of: o1, .. }, Expr::Field { of: o2, .. })
                        | (Expr::Index { of: o1, .. }, Expr::Index { of: o2, .. }) => {
                            orig_cur = o1;
                            clone_cur = o2;
                        }
                        _ => break,
                    }
                }
                let field_ty = defs.fields[s][*i].subst(&base_type_args);
                let key = addr(expr);
                self.types.insert(key, field_ty);
                temp_types.push(key);
            }
        }
        let mut args: Vec<(&Expr, usize)> = explicit;
        for (expr, place) in &synthetic {
            args.push((expr, *place));
        }
        self.contract_at(
            body,
            (call.pos, addr(call), Some(call)),
            args,
            function,
            signature,
        );
        for key in temp_types {
            self.types.remove(&key);
        }
    }
}

/// The function a construction of the struct `s` is checked as: its fields
/// are its parameters, and the statement of each proof field is a proof
/// parameter with the default `arith`, so that what a construction owes is
/// what a call owes.
pub(super) fn construction_as_call(defs: &Defs, s: usize) -> (Function, Signature) {
    let def = &defs.file.structs[s];
    let mut params = Vec::new();
    let mut requires = Vec::new();
    for field in &def.fields {
        let proof = field.ty.statement.is_some();
        if let Some(statement) = field.ty.statement.as_deref() {
            requires.push(statement.clone());
        }
        params.push(crate::parser::Param {
            name: field.name.clone(),
            pos: field.pos,
            ty: field.ty.clone(),
            default: proof.then(|| Expr::Name {
                name: "arith".to_string(),
                pos: field.pos,
            }),
            take: false,
            mutable: false,
            takes: Vec::new(),
            muts: Vec::new(),
            effects: Vec::new(),
            by_name: false,
        });
    }
    let function = Function {
        name: written_name(&def.name).to_string(),
        pos: def.pos,
        generics: Vec::new(),
        params,
        result: None,
        result_name: None,
        effects: Vec::new(),
        requires,
        needs: Vec::new(),
        notes: Vec::new(),
        ensures: Vec::new(),
        decreases: Vec::new(),
        body: Vec::new(),
        end: def.pos,
    };
    let signature = Signature {
        scope: defs.struct_scopes[s].clone(),
        params: (def.fields.iter().zip(&defs.fields[s]))
            .map(|(f, t)| (f.name.clone(), t.clone()))
            .collect(),
        written: Vec::new(),
        defaults: def
            .fields
            .iter()
            .map(|f| f.ty.statement.is_some())
            .collect(),
        proofs: def
            .fields
            .iter()
            .map(|f| f.ty.statement.is_some())
            .collect(),
        mutable: Vec::new(),
        param_defaults: Vec::new(),
        named_from: None,
        gives: Ty::Nothing,
        gives_param: None,
        gives_held: Vec::new(),
        effects: Vec::new(),
        fn_effects: Vec::new(),
    };
    (function, signature)
}

/// Whether a type written in a struct names the field `field`: a statement
/// that reads it, a bound of a range, or the type of an element.
fn names_the_field(t: &Type, field: &str) -> bool {
    if let Some(statement) = t.statement.as_deref() {
        let mut all = Vec::new();
        walk(statement, &mut all);
        return all
            .iter()
            .any(|e| matches!(e, Expr::Name { name, .. } if name == field));
    }
    let bound = |b: &Bound| matches!(b.named(), Some(n) if n == field);
    t.range.as_ref().is_some_and(|(a, b)| bound(a) || bound(b))
        || t.name == field
        || t.sizes
            .iter()
            .any(|s| matches!(s, crate::parser::ArraySize::Var(n) if n == field))
        || t.args.iter().any(|a| names_the_field(a, field))
}

/// Whether `t` is a statement that only mentions `field` through `field.size`,
/// so assigning an element `x.field[i] = v` preserves it.
fn only_names_size(t: &Type, field: &str) -> bool {
    let Some(statement) = t.statement.as_deref() else {
        return false;
    };
    let mut all = Vec::new();
    walk(statement, &mut all);
    let sized: HashSet<usize> = all
        .iter()
        .filter_map(|e| match e {
            Expr::Field { of, name, .. }
                if name == "size"
                    && matches!(of.as_ref(), Expr::Name { name: n, .. } if n == field) =>
            {
                Some(addr(of.as_ref()))
            }
            _ => None,
        })
        .collect();
    all.iter()
        .filter(|e| matches!(e, Expr::Name { name, .. } if name == field))
        .all(|e| sized.contains(&addr(*e)))
}

/// Refuses type aliases that name themselves, directly or through other
/// aliases, marking every alias in each cycle as `cyclic`.
pub(super) fn alias_cycles(defs: &mut Defs, errors: &mut Vec<Error>) {
    let file = defs.file;
    let aliases: Vec<usize> = (file.structs.iter().enumerate())
        .filter(|(_, s)| s.alias.is_some())
        .map(|(i, _)| i)
        .collect();
    // The aliases that the type of `a` names, in the order it writes them.
    let named = |defs: &Defs, a: usize| -> Vec<usize> {
        let mut out = Vec::new();
        if let Some(ty) = &file.structs[a].alias {
            for (name, pos) in type_names(ty) {
                if let Some(Item::Struct(s)) = defs.type_at(pos, name)
                    && file.structs[s].alias.is_some()
                {
                    out.push(s);
                }
            }
        }
        out
    };
    for &a in &aliases {
        if defs.cyclic[a] {
            continue;
        }
        // A path from `a` back to `a`.
        let mut path = vec![a];
        let mut seen = vec![a];
        let mut stack = vec![named(defs, a)];
        let mut found = None;
        while let Some(next) = stack.last_mut() {
            let Some(n) = next.pop() else {
                stack.pop();
                path.pop();
                continue;
            };
            if n == a {
                found = Some(path.clone());
                break;
            }
            if !seen.contains(&n) {
                seen.push(n);
                path.push(n);
                stack.push(named(defs, n));
            }
        }
        if let Some(mut chain) = found {
            chain.push(a);
            let names: Vec<&str> = chain
                .iter()
                .map(|&s| file.structs[s].name.as_str())
                .collect();
            let mut error = Error::new(
                file.structs[a].pos,
                format!(
                    "the alias `{}` names itself: {}",
                    file.structs[a].name,
                    names.join(" -> ")
                ),
            );
            error.fix =
                Some("write a type that holds itself as a `struct` or an `enum`".to_string());
            errors.push(error);
            for &s in &chain {
                defs.cyclic[s] = true;
            }
        }
    }
}
