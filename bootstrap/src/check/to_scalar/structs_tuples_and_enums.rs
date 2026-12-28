//! Lowers structs, tuples, and enums: recursive node boxing/unboxing, enum
//! payload layout, tuple element splitting, struct field offsets and nested
//! updates, field reads, tuple expressions, enum cases, and struct
//! construction.

use super::*;

/// How an enum holds its cases' parts: its places after the case number,
/// and, for each case, the place of each scalar of what it holds.
pub(super) struct Layout {
    pub(super) places: Vec<form::Type>,
    pub(super) cases: Vec<Vec<usize>>,
}

impl<'a> Lowering<'a> {
    /// Whether a value of the type is the address of a node of its scalars,
    /// as a struct or an enum that holds itself with no `List` between is.
    pub(super) fn boxed(&self, ty: &Ty) -> bool {
        let defs = self.typed.defs;
        match ty {
            Ty::Struct(s, _) => defs.boxed[*s],
            Ty::Enum(e, _) => defs.boxed_enums[*e],
            _ => false,
        }
    }

    /// The scalars a node of the type holds, which are those a value of it
    /// is lowered to when it is not kept in a node.
    pub(super) fn inner_scalars(&self, ty: &Ty) -> Vec<form::Type> {
        let mut all = Vec::new();
        self.unboxed_into(ty, &mut |t| all.push(t));
        all
    }

    /// The scalars of a value of the type, given its values: those its node
    /// holds, read from it, when it is kept in one, and its values otherwise.
    pub(super) fn open(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
    ) -> Vec<form::Value> {
        if !self.boxed(ty) {
            return values.to_vec();
        }
        let scalars = self.inner_scalars(ty);
        let (places, _) = form::element(&scalars);
        let at: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
        self.load(out, values[0], &at)
    }

    /// The values of a value of the type, given its scalars: the address of
    /// a node they are stored in, asked of `alloc` as one element of a list
    /// is, when it is kept in one, and its scalars otherwise.
    pub(super) fn close(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        scalars: Vec<form::Value>,
    ) -> Vec<form::Value> {
        if !self.boxed(ty) {
            return scalars;
        }
        let (places, stride) = form::element(&self.inner_scalars(ty));
        let bytes = out.int(form::Bits::B64, i128::from(stride.max(1)));
        let start = out.emit(
            form::Op::System {
                call: form::System::Allocate,
                args: vec![bytes],
            },
            vec![form::Type::Address],
        )[0];
        for (value, place) in scalars.into_iter().zip(places) {
            let address = match place {
                0 => start,
                _ => {
                    let by = out.int(form::Bits::B64, i128::from(place));
                    out.binary(form::Binary::Add, start, by)
                }
            };
            let ty = out.types[value.0];
            out.emit(form::Op::Store { ty, address, value }, Vec::new());
        }
        vec![start]
    }

    /// The places of an enum, as the rule in the head of `to_scalar.rs` gives.
    pub(super) fn layout(&self, e: usize, args: &[Ty]) -> Rc<Layout> {
        self.layout_mode(e, args, false)
    }

    /// The places of an enum, keeping fixed-size arrays/matrices inside
    /// variants unboxed when `in_secret` is true.
    pub(super) fn layout_mode(&self, e: usize, args: &[Ty], in_secret: bool) -> Rc<Layout> {
        let key = (e, args.to_vec(), in_secret);
        if let Some(cached) = self.layouts.borrow().get(&key) {
            return Rc::clone(cached);
        }
        let defs = self.typed.defs;
        let mut held = Vec::new();
        for t in &defs.cases[e] {
            held.push(match t {
                Some(t) => {
                    let sub = t.subst(args);
                    if in_secret {
                        self.unboxed_secret_scalars(&sub)
                    } else {
                        self.scalars(&sub)
                    }
                }
                None => Vec::new(),
            });
        }
        // Each scalar type in the order it first appears, with the most
        // places of it that a case needs.
        let mut kinds: Vec<(form::Type, usize)> = Vec::new();
        for scalars in &held {
            let mut counts: Vec<(form::Type, usize)> = Vec::new();
            for s in scalars {
                match counts.iter_mut().find(|(t, _)| t == s) {
                    Some((_, n)) => *n += 1,
                    None => counts.push((*s, 1)),
                }
            }
            for (t, n) in counts {
                match kinds.iter_mut().find(|(k, _)| *k == t) {
                    Some((_, most)) => *most = (*most).max(n),
                    None => kinds.push((t, n)),
                }
            }
        }
        let mut places = Vec::new();
        let mut start = Vec::new();
        for (t, n) in &kinds {
            start.push(places.len());
            places.extend(std::iter::repeat_n(*t, *n));
        }
        let cases = held
            .iter()
            .map(|scalars| {
                let mut used = vec![0; kinds.len()];
                scalars
                    .iter()
                    .map(|s| {
                        let k = kinds.iter().position(|(t, _)| t == s).expect("a kind");
                        used[k] += 1;
                        start[k] + used[k] - 1
                    })
                    .collect()
            })
            .collect();
        let layout = Rc::new(Layout { places, cases });
        self.layouts.borrow_mut().insert(key, Rc::clone(&layout));
        layout
    }

    /// The values of each element of a tuple of the types `items`, from the
    /// values of the tuple.
    pub(super) fn elements(&self, items: &[Ty], values: &[form::Value]) -> Vec<Vec<form::Value>> {
        let mut at = 0;
        let mut all = Vec::new();
        for t in items {
            let size = self.size(t);
            at += size;
            all.push(values[at - size..at].to_vec());
        }
        all
    }

    /// Where the values of a field, or of a field of a field for each
    /// further name, are among the values of a value of the type, and how
    /// many there are.
    pub(super) fn offset(&self, ty: &Ty, fields: &[(String, Pos)]) -> (usize, usize) {
        let mut ty = ty.clone();
        let mut start = 0;
        let mut in_secret = false;
        for (name, _) in fields {
            let Ty::Struct(s, args) = ty else {
                unreachable!("checked")
            };
            let defs = self.typed.defs;
            if defs.secret == Some(s) {
                in_secret = true;
            }
            let mut found = None;
            for (field, t) in defs.file.structs[s].fields.iter().zip(&defs.fields[s]) {
                let t = t.subst(&args);
                if &field.name == name {
                    found = Some(t);
                    break;
                }
                start += if in_secret {
                    self.unboxed_secret_size(&t)
                } else {
                    self.size(&t)
                };
            }
            ty = found.expect("checked");
        }
        let size = if in_secret {
            self.unboxed_secret_size(&ty)
        } else {
            self.size(&ty)
        };
        (start, size)
    }

    /// Whether a field of a field, for each name, of a value of the type is
    /// reached through a value kept in a node.
    pub(super) fn through_node(&self, ty: &Ty, fields: &[(String, Pos)]) -> bool {
        let mut ty = ty.clone();
        for (name, _) in fields {
            if self.boxed(&ty) {
                return true;
            }
            let Ty::Struct(s, args) = ty else {
                unreachable!("checked")
            };
            let defs = self.typed.defs;
            let at = (defs.file.structs[s].fields.iter())
                .position(|f| &f.name == name)
                .expect("checked");
            ty = defs.fields[s][at].subst(&args);
        }
        false
    }

    /// The values of a value of the type with the field of a field, for each
    /// name, given `value`, each value on the way that is kept in a node
    /// built again in a new one.
    pub(super) fn replaced(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
        fields: &[(String, Pos)],
        value: Vec<form::Value>,
    ) -> Vec<form::Value> {
        let Some((first, rest)) = fields.split_first() else {
            return value;
        };
        let mut inner = self.open(out, ty, values);
        let (start, size) = self.offset(ty, std::slice::from_ref(first));
        let Ty::Struct(s, args) = ty else {
            unreachable!("checked")
        };
        let defs = self.typed.defs;
        let at = (defs.file.structs[*s].fields.iter())
            .position(|f| f.name == first.0)
            .expect("checked");
        let part = defs.fields[*s][at].subst(args);
        let held = inner[start..start + size].to_vec();
        let changed = self.replaced(out, &part, &held, rest, value);
        inner.splice(start..start + size, changed);
        self.close(out, ty, inner)
    }

    /// Lowers `of.name`: a qualified enum case, a field of an indexed list
    /// element, `bytes`/`size` on text/lists/slices, or a struct field read.
    pub(super) fn field_expr(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        of: &'a Expr,
        name: &str,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let typed = self.typed;
        let defs = typed.defs;
        let names: Vec<(String, Ty)> = (out.names().iter())
            .map(|l| (l.name.clone(), l.ty.clone()))
            .collect();
        if defs.qualified_case(of, &names).is_some() {
            let ty = typed.type_of(expr, env);
            let Ty::Enum(e, _) = ty else {
                unreachable!("checked")
            };
            let k = defs.case_of(e, name).expect("checked");
            let values = self.case(out, &ty, k, None, env);
            return (ty, values);
        }
        if indexed(of)
            && !self.over_array(of, env)
            && !self.by_trait(of, env)
            && !self.contains_swizzle(expr, env)
        {
            let (ty, address, scalars) = self.element_at(out, expr, env);
            return (ty, self.load(out, address, &scalars));
        }
        let (of_ty, values) = self.expr(out, of, env);
        if matches!(of_ty, Ty::Text) && name == "bytes" {
            return (typed.type_of(expr, env), values);
        }
        if defs.is_sized(&of_ty) && name == "size" {
            return (typed.type_of(expr, env), vec![values[1]]);
        }
        let values = self.open(out, &of_ty, &values);
        let Ty::Struct(s, args) = of_ty else {
            unreachable!("checked")
        };
        if defs.secret == Some(s)
            && let Some((_, ty)) = defs.file.structs[s]
                .fields
                .iter()
                .zip(&defs.fields[s])
                .find(|(f, _)| f.name == name)
        {
            let ty = ty.subst(&args);
            let out_vals = if self.allow_boxed_arrays {
                self.box_from_secret(out, &ty, values)
            } else {
                values
            };
            return (ty, out_vals);
        }
        let mut at = 0;
        for (field, ty) in defs.file.structs[s].fields.iter().zip(&defs.fields[s]) {
            let ty = ty.subst(&args);
            let size = self.size(&ty);
            if field.name == name {
                let result_ty = if matches!(ty, Ty::DynArray(..)) {
                    typed.type_of(expr, env)
                } else {
                    ty
                };
                return (result_ty, values[at..at + size].to_vec());
            }
            at += size;
        }
        if let Some(vec_len) = defs.gpu_vec_len(s)
            && let super::super::SwizzleParse::Valid(indices) =
                super::super::parse_vec_swizzle(vec_len, name)
            && let Some(target_struct) = defs.gpu_vec_struct(indices.len())
        {
            let target_ty = Ty::Struct(target_struct, Vec::new());
            if self.emit_swizzle_op {
                let result_tys = vec![form::Type::Float(form::FloatBits::F32); indices.len()];
                let swizzled = out.emit(form::Op::Swizzle { values, indices }, result_tys);
                return (target_ty, swizzled);
            }
            let swizzled = indices
                .into_iter()
                .map(|idx| values[usize::from(idx)])
                .collect();
            return (target_ty, swizzled);
        }
        unreachable!("checked")
    }

    /// Whether `expr` or any nested `Expr::Field` chain inside it is a vector swizzle.
    fn contains_swizzle(&self, expr: &Expr, env: &[Ty]) -> bool {
        match expr {
            Expr::Field { of, name, .. } => {
                if let Ty::Struct(s, _) = self.typed.type_of(of, env)
                    && let Some(vec_len) = self.typed.defs.gpu_vec_len(s)
                    && !self.typed.defs.file.structs[s]
                        .fields
                        .iter()
                        .any(|f| f.name == *name)
                    && matches!(
                        super::super::parse_vec_swizzle(vec_len, name),
                        super::super::SwizzleParse::Valid(_)
                    )
                {
                    return true;
                }
                self.contains_swizzle(of, env)
            }
            _ => false,
        }
    }

    /// Lowers a tuple expression to the scalars of its elements in order.
    pub(super) fn tuple_expr(
        &mut self,
        out: &mut Out<'a>,
        items: &'a [Expr],
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let mut types = Vec::new();
        let mut values = Vec::new();
        for item in items {
            let (ty, value) = self.expr(out, item, env);
            types.push(ty);
            values.extend(value);
        }
        (Ty::tuple(types), values)
    }

    /// The values of case `k` of the enum `ty`, holding the payload's
    /// values, if it has one: the case, and the places, which the payload's
    /// scalars fill by the rule and the zero of their type fills otherwise.
    pub(super) fn case(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        k: usize,
        payload: Option<&'a Expr>,
        env: &[Ty],
    ) -> Vec<form::Value> {
        let values = match payload {
            Some(p) => self.expr(out, p, env).1,
            None => Vec::new(),
        };
        self.wrap_case(out, ty, k, &values)
    }

    /// Packs already-evaluated payload scalars into case `k` of enum `ty`.
    pub(super) fn wrap_case(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        k: usize,
        payload: &[form::Value],
    ) -> Vec<form::Value> {
        let Ty::Enum(e, args) = ty else {
            unreachable!("checked")
        };
        let layout = self.layout(*e, args);
        let mut places: Vec<Option<form::Value>> = vec![None; layout.places.len()];
        for (value, &place) in payload.iter().zip(&layout.cases[k]) {
            places[place] = Some(*value);
        }
        let case = out.constant(
            form::Constant::Int(k as u64),
            form::Type::Int(form::Bits::B8),
        );
        let mut values = vec![case];
        for (place, ty) in places.into_iter().zip(&layout.places) {
            values.push(match place {
                Some(v) => v,
                None => out.zero(*ty),
            });
        }
        self.close(out, ty, values)
    }

    /// Works out the fields in the order they are written, and then the
    /// defaults of those left out in the order the struct declares them,
    /// and gives their values in the order the struct declares them. `inner`
    /// stands for the struct's type parameters, which its defaults are
    /// written among.
    pub(super) fn construction(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        s: usize,
        env: &[Ty],
        inner: &[Ty],
    ) -> Vec<form::Value> {
        let defs = self.typed.defs;
        let def = &defs.file.structs[s];
        let mut fields: Vec<Vec<form::Value>> = vec![Vec::new(); def.fields.len()];
        if let Some(base) = call.base() {
            let (base_ty, base_raw) = self.expr(out, &base.value, env);
            let base_opened = self.open(out, &base_ty, &base_raw);
            let mut base_fields = Vec::with_capacity(def.fields.len());
            let mut at_scalar = 0;
            for field_ty in &defs.fields[s] {
                let sub_ty = field_ty.subst(inner);
                let sz = self.size(&sub_ty);
                base_fields.push(base_opened[at_scalar..at_scalar + sz].to_vec());
                at_scalar += sz;
            }
            let mut overridden = vec![false; def.fields.len()];
            for Arg { name, value, .. } in call.field_args() {
                let (arg_ty, value) = self.expr(out, value, env);
                let (name, _) = name.as_ref().expect("checked");
                let at = def
                    .fields
                    .iter()
                    .position(|f| &f.name == name)
                    .expect("checked");
                let field_ty = defs.fields[s][at].subst(inner);
                fields[at] = self.coerce_to_dyn_array(out, &arg_ty, value, &field_ty);
                overridden[at] = true;
            }
            let consumes = self.typed.drops.consumed_updates.contains(&addr(call));
            for i in 0..def.fields.len() {
                if !overridden[i] {
                    fields[i] = std::mem::take(&mut base_fields[i]);
                } else if consumes {
                    let field_ty = defs.fields[s][i].subst(inner);
                    self.drop_value(out, &field_ty, &base_fields[i]);
                    if self.asking && self.holds_handle(&field_ty, &mut Vec::new()) {
                        self.closing = true;
                        self.close_value(out, &field_ty, &base_fields[i]);
                        self.closing = false;
                    }
                }
            }
            return fields.concat();
        }
        let batch_gpu_fields = self.in_device > 0
            && !self.in_comptime
            && !self.in_gpu_kernel
            && self.resident_for_addr.is_none()
            && {
                let producers = call
                    .args
                    .iter()
                    .filter(|a| {
                        !self.typed.widened.contains_key(&addr(&a.value))
                            && !self.typed.wrapped.contains_key(&addr(&a.value))
                            && self.expr_supports_gpu_resident(&a.value, env)
                    })
                    .count();
                let resident_names = call
                    .args
                    .iter()
                    .filter(|a| {
                        !self.typed.widened.contains_key(&addr(&a.value))
                            && !self.typed.wrapped.contains_key(&addr(&a.value))
                            && matches!(&a.value, Expr::Name { name, .. } if out.gpu_handles.contains_key(name))
                    })
                    .count();
                producers >= 2 || (producers >= 1 && resident_names >= 1)
            };
        if batch_gpu_fields {
            let mut deferred: Vec<(usize, Ty, Vec<form::Value>, form::Value, bool, bool)> =
                Vec::new();
            for Arg { name, value, .. } in &call.args {
                let (name, _) = name.as_ref().expect("checked");
                let at = def
                    .fields
                    .iter()
                    .position(|f| &f.name == name)
                    .expect("checked");
                let no_coercion = !self.typed.widened.contains_key(&addr(value))
                    && !self.typed.wrapped.contains_key(&addr(value));
                if no_coercion && self.expr_supports_gpu_resident(value, env) {
                    self.last_gpu_handle = None;
                    self.last_gpu_handle_is_f16 = false;
                    self.last_gpu_handle_borrowed = false;
                    let prev_res = self.resident_for_addr;
                    self.resident_for_addr = Some(addr(value));
                    let (fty, fvals) = self.expr(out, value, env);
                    self.resident_for_addr = prev_res;
                    if let Some(handle) = self.last_gpu_handle.take() {
                        let is_f16 = std::mem::take(&mut self.last_gpu_handle_is_f16);
                        let borrowed = std::mem::take(&mut self.last_gpu_handle_borrowed);
                        deferred.push((at, fty, fvals, handle, !borrowed, is_f16));
                    } else {
                        fields[at] = fvals;
                    }
                } else if no_coercion
                    && let Expr::Name { name: var_name, .. } = value
                    && let Some(&handle) = out.gpu_handles.get(var_name)
                    && let Some(bound_at) = out.find(var_name)
                {
                    if let Some(cached) = out.gpu_downloaded.get(var_name) {
                        fields[at] = cached.clone();
                    } else {
                        let fty = out.names()[bound_at].ty.clone();
                        let fvals = out.read(bound_at);
                        let is_f16 = out.gpu_f16_handles.contains(var_name);
                        deferred.push((at, fty, fvals, handle, false, is_f16));
                    }
                } else {
                    let (arg_ty, val) = self.expr(out, value, env);
                    let field_ty = defs.fields[s][at].subst(inner);
                    fields[at] = self.coerce_to_dyn_array(out, &arg_ty, val, &field_ty);
                }
            }
            for (at, fty, fvals, handle, free_after, is_f16) in deferred {
                fields[at] =
                    self.download_gpu_values(out, handle, &fty, &fvals, free_after, is_f16);
            }
        } else {
            for Arg { name, value, .. } in &call.args {
                let (arg_ty, value) = self.expr(out, value, env);
                let (name, _) = name.as_ref().expect("checked");
                let at = def
                    .fields
                    .iter()
                    .position(|f| &f.name == name)
                    .expect("checked");
                let field_ty = defs.fields[s][at].subst(inner);
                fields[at] = self.coerce_to_dyn_array(out, &arg_ty, value, &field_ty);
            }
        }
        for (at, default) in defs.left_out(call) {
            fields[at] = self.expr(out, default, inner).1;
        }
        fields.concat()
    }
}
