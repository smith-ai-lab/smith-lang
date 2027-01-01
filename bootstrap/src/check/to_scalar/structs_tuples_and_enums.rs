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

/// Cached node layout for a boxed struct: its inner scalar types, their byte
/// offsets in the node, total node stride, and each field's `(start, count)`
/// range in `inner` / `places`.
pub(super) struct BoxedStructLayout {
    pub(super) inner: Vec<form::Type>,
    pub(super) places: Vec<u64>,
    pub(super) stride: u64,
    pub(super) field_ranges: Vec<(usize, usize)>,
}

impl<'a> Lowering<'a> {
    /// Whether a value of the type is kept in a node because its definition
    /// holds itself with no `List` between (cyclic struct or enum).
    pub(super) fn is_cyclic_boxed(&self, ty: &Ty) -> bool {
        let defs = self.typed.defs;
        match ty {
            Ty::Struct(s, _) => defs.boxed[*s],
            Ty::Enum(e, _) => defs.boxed_enums[*e],
            _ => false,
        }
    }

    /// Whether `ty` is a non-cyclic large struct (> `BOXED_STRUCT_MAX_UNBOXED`
    /// scalars) kept in a region node addressed by a single `Type::Address`.
    pub(super) fn is_large_boxed_struct(&self, ty: &Ty) -> bool {
        if !self.allow_boxed_arrays || self.in_gpu_kernel {
            return false;
        }
        let Ty::Struct(s, args) = ty else {
            return false;
        };
        let defs = self.typed.defs;
        if defs.boxed[*s]
            || defs.secret == Some(*s)
            || defs.env_lambda(*s).is_some()
            || defs.file.structs[*s].fields.is_empty()
            || self.component_boundary_structs.contains(s)
        {
            return false;
        }
        if let Some(&cached) = self.boxed_struct_cache.borrow().get(ty) {
            return cached;
        }
        let mut total = 0usize;
        let mut large = false;
        for f in &defs.fields[*s] {
            let ft = f.subst(args);
            total = total.saturating_add(self.size(&ft));
            if total > Self::BOXED_STRUCT_MAX_UNBOXED {
                large = true;
                break;
            }
        }
        if large && (self.contains_secret(ty) || self.contains_boxed_array_only(ty)) {
            large = false;
        }
        self.boxed_struct_cache
            .borrow_mut()
            .insert(ty.clone(), large);
        large
    }

    /// Whether a value of the type is the address of a node of its scalars:
    /// either a cyclic struct/enum or a large non-cyclic struct.
    pub(super) fn boxed(&self, ty: &Ty) -> bool {
        self.is_cyclic_boxed(ty) || self.is_large_boxed_struct(ty)
    }

    /// Cached memory layout and per-field scalar ranges for a boxed struct.
    pub(super) fn boxed_struct_layout(&self, ty: &Ty) -> Rc<BoxedStructLayout> {
        if let Some(cached) = self.boxed_struct_layouts.borrow().get(ty) {
            return Rc::clone(cached);
        }
        let Ty::Struct(s, args) = ty else {
            unreachable!("boxed_struct_layout called on non-struct")
        };
        let defs = self.typed.defs;
        let mut inner = Vec::new();
        let mut field_ranges = Vec::with_capacity(defs.fields[*s].len());
        for f in &defs.fields[*s] {
            let start = inner.len();
            let ft = f.subst(args);
            self.scalars_into(&ft, &mut |t| inner.push(t));
            field_ranges.push((start, inner.len() - start));
        }
        let (places, stride) = form::element(&inner);
        let layout = Rc::new(BoxedStructLayout {
            inner,
            places,
            stride,
            field_ranges,
        });
        self.boxed_struct_layouts
            .borrow_mut()
            .insert(ty.clone(), Rc::clone(&layout));
        layout
    }

    /// Stores `values` into `base` at the corresponding byte offsets `places`.
    fn store_at_places(
        &self,
        out: &mut Out<'a>,
        base: form::Value,
        values: &[form::Value],
        places: &[u64],
    ) {
        for (&value, &place) in values.iter().zip(places) {
            let address = match place {
                0 => base,
                _ => {
                    let by = out.int(form::Bits::B64, i128::from(place));
                    out.binary(form::Binary::Add, base, by)
                }
            };
            let ty = out.types[value.0];
            out.emit(form::Op::Store { ty, address, value }, Vec::new());
        }
    }

    /// Loads only the scalars of field `field_idx` from a boxed struct node.
    fn load_field_from_node(
        &mut self,
        out: &mut Out<'a>,
        node_ptr: form::Value,
        layout: &BoxedStructLayout,
        field_idx: usize,
    ) -> Vec<form::Value> {
        let (start, size) = layout.field_ranges[field_idx];
        let at: Vec<(form::Type, u64)> = layout.inner[start..start + size]
            .iter()
            .copied()
            .zip(layout.places[start..start + size].iter().copied())
            .collect();
        self.load(out, node_ptr, &at)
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
        let Ty::Struct(s, args) = ty else {
            unreachable!("checked")
        };
        let defs = self.typed.defs;
        let at = (defs.file.structs[*s].fields.iter())
            .position(|f| f.name == first.0)
            .expect("checked");
        let part = defs.fields[*s][at].subst(args);
        if self.boxed(ty) {
            let old_ptr = values[0];
            let layout = self.boxed_struct_layout(ty);
            let changed = if rest.is_empty() {
                value
            } else {
                let held = self.load_field_from_node(out, old_ptr, &layout, at);
                self.replaced(out, &part, &held, rest, value)
            };
            let bytes = out.int(form::Bits::B64, i128::from(layout.stride.max(1)));
            let dst = out.emit(
                form::Op::System {
                    call: form::System::Allocate,
                    args: vec![bytes],
                },
                vec![form::Type::Address],
            )[0];
            if layout.stride > 0 {
                let copy_bytes = out.int(form::Bits::B64, i128::from(layout.stride));
                let _ = self.call_runtime(
                    out,
                    Runtime::Copy,
                    vec![dst, old_ptr, copy_bytes],
                    Vec::new(),
                );
            }
            let (start, size) = layout.field_ranges[at];
            self.store_at_places(out, dst, &changed, &layout.places[start..start + size]);
            return vec![dst];
        }
        let mut inner = self.open(out, ty, values);
        let (start, size) = self.offset(ty, std::slice::from_ref(first));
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
        if self.boxed(&of_ty) {
            let Ty::Struct(s, args) = &of_ty else {
                unreachable!("checked")
            };
            let node_ptr = values[0];
            let layout = self.boxed_struct_layout(&of_ty);
            for (i, (field, ty)) in defs.file.structs[*s]
                .fields
                .iter()
                .zip(&defs.fields[*s])
                .enumerate()
            {
                if field.name == name {
                    let ty = ty.subst(args);
                    let result_ty = if matches!(ty, Ty::DynArray(..)) {
                        typed.type_of(expr, env)
                    } else {
                        ty
                    };
                    let loaded = self.load_field_from_node(out, node_ptr, &layout, i);
                    return (result_ty, loaded);
                }
            }
            unreachable!("checked")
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
                let (_, value) = self.expr(out, value, env);
                let (name, _) = name.as_ref().expect("checked");
                let at = def
                    .fields
                    .iter()
                    .position(|f| &f.name == name)
                    .expect("checked");
                fields[at] = value;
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
                            && !self.typed.dyn_coerced.contains_key(&addr(&a.value))
                            && self.expr_supports_gpu_resident(&a.value, env)
                    })
                    .count();
                let resident_names = call
                    .args
                    .iter()
                    .filter(|a| {
                        !self.typed.widened.contains_key(&addr(&a.value))
                            && !self.typed.wrapped.contains_key(&addr(&a.value))
                            && !self.typed.dyn_coerced.contains_key(&addr(&a.value))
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
                    && !self.typed.wrapped.contains_key(&addr(value))
                    && !self.typed.dyn_coerced.contains_key(&addr(value));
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
                    fields[at] = self.expr(out, value, env).1;
                }
            }
            for (at, fty, fvals, handle, free_after, is_f16) in deferred {
                fields[at] =
                    self.download_gpu_values(out, handle, &fty, &fvals, free_after, is_f16);
            }
        } else {
            for Arg { name, value, .. } in &call.args {
                let (_, value) = self.expr(out, value, env);
                let (name, _) = name.as_ref().expect("checked");
                let at = def.fields.iter().position(|f| &f.name == name);
                fields[at.expect("checked")] = value;
            }
        }
        for (at, default) in defs.left_out(call) {
            fields[at] = self.expr(out, default, inner).1;
        }
        fields.concat()
    }

    /// Writes the raw little-endian bytes of a pure compile-time constant
    /// default field expression `expr` (of type `ty`) into the zero-initialized
    /// node buffer `buf` at `places`. Returns `false` if the expression is not
    /// a trivial constant or requires runtime evaluation/relocation.
    fn const_default_bytes(
        &self,
        expr: &Expr,
        ty: &Ty,
        buf: &mut [u8],
        places: &[u64],
        inner: &[form::Type],
    ) -> bool {
        if self.typed.widened.contains_key(&addr(expr))
            || self.typed.wrapped.contains_key(&addr(expr))
            || self.typed.dyn_coerced.contains_key(&addr(expr))
        {
            return false;
        }
        let defs = self.typed.defs;
        match expr {
            Expr::Case {
                name,
                payload: None,
                ..
            } => {
                if let Ty::Enum(e, _) = ty
                    && !self.boxed(ty)
                    && let Some(k) = defs.case_of(*e, name)
                    && !places.is_empty()
                {
                    buf[places[0] as usize] = k as u8;
                    return true;
                }
                false
            }
            Expr::Field { of, name, .. } => {
                if defs.qualified_case(of, &[]).is_some()
                    && let Ty::Enum(e, _) = ty
                    && !self.boxed(ty)
                    && let Some(k) = defs.case_of(*e, name)
                    && !places.is_empty()
                {
                    buf[places[0] as usize] = k as u8;
                    return true;
                }
                false
            }
            Expr::Name { name, .. } => {
                if !self.typed.top_value_names.contains_key(&addr(expr))
                    && *ty == defs.bool_ty()
                    && let Some(k) = defs.case_of(defs.boolean, name)
                    && places.len() == 1
                {
                    buf[places[0] as usize] = k as u8;
                    return true;
                }
                false
            }
            Expr::Number {
                magnitude,
                negative,
                ..
            } => {
                if let Ty::Int(int_ty) = ty.strip_unit()
                    && !int_ty.wide()
                    && places.len() == 1
                {
                    let val: i128 = if *negative {
                        -(*magnitude as i128)
                    } else {
                        *magnitude as i128
                    };
                    let raw = (val as u64).to_le_bytes();
                    let n = inner[0].bytes() as usize;
                    let at = places[0] as usize;
                    buf[at..at + n].copy_from_slice(&raw[..n]);
                    return true;
                }
                false
            }
            Expr::Float { text, negative, .. } => {
                if let Ty::Float(float) = ty.strip_unit()
                    && places.len() == 1
                    && let Some(bits) = float.bits_of(text, *negative)
                {
                    let raw = bits.to_le_bytes();
                    let n = inner[0].bytes() as usize;
                    let at = places[0] as usize;
                    buf[at..at + n].copy_from_slice(&raw[..n]);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// Returns (and caches) a static default byte template `(datum_id, baked)`
    /// in `Program::data` for boxed struct `ty`, where `baked[i]` is true when
    /// field `i`'s default expression is already encoded in the template bytes.
    fn default_template(&mut self, s: usize, ty: &Ty, inner: &[Ty]) -> (usize, Vec<bool>) {
        if let Some(cached) = self.default_templates.get(ty) {
            return cached.clone();
        }
        let layout = self.boxed_struct_layout(ty);
        let defs = self.typed.defs;
        let def = &defs.file.structs[s];
        let mut bytes = vec![0u8; layout.stride as usize];
        let mut baked = vec![false; def.fields.len()];
        for (i, (field, fty)) in def.fields.iter().zip(&defs.fields[s]).enumerate() {
            if let Some(default_expr) = &field.default {
                let sub_ty = fty.subst(inner);
                let (start, size) = layout.field_ranges[i];
                if self.const_default_bytes(
                    default_expr,
                    &sub_ty,
                    &mut bytes,
                    &layout.places[start..start + size],
                    &layout.inner[start..start + size],
                ) {
                    baked[i] = true;
                }
            }
        }
        let datum_id = self.datum(form::Datum::from(bytes));
        let entry = (datum_id, baked);
        self.default_templates.insert(ty.clone(), entry.clone());
        entry
    }

    /// Constructs or updates a boxed struct node directly in memory:
    /// - Struct update `S(..base, f: v)`: allocates a node, copies `base` via
    ///   one `Runtime::Copy`, drops any consumed overwritten fields, and
    ///   stores only the overridden fields.
    /// - Struct literal `S(f: v)` with default fields: copies the cached
    ///   static default template via one `Runtime::Copy` and stores only the
    ///   explicitly provided and non-constant default fields.
    pub(super) fn construct_boxed(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        s: usize,
        ty: &Ty,
        env: &[Ty],
        inner: &[Ty],
    ) -> Vec<form::Value> {
        let defs = self.typed.defs;
        let def = &defs.file.structs[s];
        let layout = self.boxed_struct_layout(ty);
        if let Some(base) = call.base() {
            let (_, base_raw) = self.expr(out, &base.value, env);
            let base_ptr = base_raw[0];
            let mut overrides: Vec<(usize, Vec<form::Value>)> = Vec::new();
            for Arg { name, value, .. } in call.field_args() {
                let (_, val) = self.expr(out, value, env);
                let (name, _) = name.as_ref().expect("checked");
                let at = def
                    .fields
                    .iter()
                    .position(|f| &f.name == name)
                    .expect("checked");
                overrides.push((at, val));
            }
            let consumes = self.typed.drops.consumed_updates.contains(&addr(call));
            if consumes {
                for &(at, _) in &overrides {
                    let field_ty = defs.fields[s][at].subst(inner);
                    let needs_drop = !self.holds_none(&field_ty);
                    let needs_close = self.asking && self.holds_handle(&field_ty, &mut Vec::new());
                    if needs_drop || needs_close {
                        let old_vals = self.load_field_from_node(out, base_ptr, &layout, at);
                        if needs_drop {
                            self.drop_value(out, &field_ty, &old_vals);
                        }
                        if needs_close {
                            self.closing = true;
                            self.close_value(out, &field_ty, &old_vals);
                            self.closing = false;
                        }
                    }
                }
            }
            let bytes = out.int(form::Bits::B64, i128::from(layout.stride.max(1)));
            let dst = out.emit(
                form::Op::System {
                    call: form::System::Allocate,
                    args: vec![bytes],
                },
                vec![form::Type::Address],
            )[0];
            if layout.stride > 0 {
                let copy_bytes = out.int(form::Bits::B64, i128::from(layout.stride));
                let _ = self.call_runtime(
                    out,
                    Runtime::Copy,
                    vec![dst, base_ptr, copy_bytes],
                    Vec::new(),
                );
            }
            for (at, vals) in overrides {
                let (start, size) = layout.field_ranges[at];
                self.store_at_places(out, dst, &vals, &layout.places[start..start + size]);
            }
            return vec![dst];
        }

        let left_out = defs.left_out(call);
        let mut provided: Vec<(usize, Vec<form::Value>)> = Vec::with_capacity(call.args.len());
        for Arg { name, value, .. } in &call.args {
            let (_, val) = self.expr(out, value, env);
            let (name, _) = name.as_ref().expect("checked");
            let at = def
                .fields
                .iter()
                .position(|f| &f.name == name)
                .expect("checked");
            provided.push((at, val));
        }

        let use_template = layout.stride > 0 && left_out.len() >= 4;
        if use_template {
            let (template_id, baked) = self.default_template(s, ty, inner);
            let mut dynamic_defaults: Vec<(usize, Vec<form::Value>)> = Vec::new();
            for (at, default) in left_out {
                if !baked[at] {
                    let (_, val) = self.expr(out, default, inner);
                    dynamic_defaults.push((at, val));
                }
            }
            let bytes = out.int(form::Bits::B64, i128::from(layout.stride.max(1)));
            let dst = out.emit(
                form::Op::System {
                    call: form::System::Allocate,
                    args: vec![bytes],
                },
                vec![form::Type::Address],
            )[0];
            let src = out.constant(form::Constant::Data(template_id), form::Type::Address);
            let copy_bytes = out.int(form::Bits::B64, i128::from(layout.stride));
            let _ = self.call_runtime(out, Runtime::Copy, vec![dst, src, copy_bytes], Vec::new());
            for (at, vals) in provided {
                let (start, size) = layout.field_ranges[at];
                self.store_at_places(out, dst, &vals, &layout.places[start..start + size]);
            }
            for (at, vals) in dynamic_defaults {
                let (start, size) = layout.field_ranges[at];
                self.store_at_places(out, dst, &vals, &layout.places[start..start + size]);
            }
            return vec![dst];
        }

        let mut all_fields: Vec<(usize, Vec<form::Value>)> = provided;
        for (at, default) in left_out {
            let (_, val) = self.expr(out, default, inner);
            all_fields.push((at, val));
        }
        let bytes = out.int(form::Bits::B64, i128::from(layout.stride.max(1)));
        let dst = out.emit(
            form::Op::System {
                call: form::System::Allocate,
                args: vec![bytes],
            },
            vec![form::Type::Address],
        )[0];
        for (at, vals) in all_fields {
            let (start, size) = layout.field_ranges[at];
            self.store_at_places(out, dst, &vals, &layout.places[start..start + size]);
        }
        vec![dst]
    }
}
