//! Lowers lists and text: a string literal, a string that holds expressions,
//! a list written out, `push`, and reading an element of a list.

use super::*;

/// What the runtime says of bytes: whether they are valid UTF-8, and where the
/// first character that is not begins.
const VALID: [form::Type; 2] = [BYTE, form::Type::Int(form::Bits::B64)];

impl<'a> Lowering<'a> {
    /// The place of the datum among the program's data, which is where the
    /// same datum already is.
    pub(super) fn datum(&mut self, datum: form::Datum) -> usize {
        match self.data.iter().position(|d| *d == datum) {
            Some(at) => at,
            None => {
                self.data.push(datum);
                self.data.len() - 1
            }
        }
    }

    pub(super) fn text(&mut self, out: &mut Out<'a>, text: &[u8]) -> Vec<form::Value> {
        let at = self.datum(text.to_vec().into());
        let address = out.constant(form::Constant::Data(at), form::Type::Address);
        let length = out.constant(
            form::Constant::Int(text.len() as u64),
            form::Type::Int(form::Bits::B64),
        );
        vec![address, length]
    }

    /// Lowers an argument for a parameter of the type: a text or a slice is a
    /// list whose room is its size, so that it is passed as one, with no call.
    pub(super) fn passed(
        &mut self,
        out: &mut Out<'a>,
        value: &'a Expr,
        param: &Ty,
        env: &[Ty],
    ) -> Vec<form::Value> {
        let (ty, mut values) = self.expr(out, value, env);
        if let Ty::Array(of, n) = &ty
            && as_list(&ty, param)
        {
            // An array is a list of its size once its elements are in memory.
            let Ty::List(wanted) = param else {
                unreachable!("checked")
            };
            let size = out.int(form::Bits::B64, i128::from(*n));
            let zero = out.int(form::Bits::B64, 0);
            if self.is_boxed_array(&ty) {
                if self.same_representation(&of[0], &wanted[0]) {
                    return vec![values[0], size, zero];
                }
                let ptr = self.widen_boxed_array(out, &of[0], &wanted[0], *n, values[0]);
                return vec![ptr, size, zero];
            }
            // The elements are given in the size the list's are, a range that is
            // wider than the array's holding the same numbers.
            if let (Ty::Int(from), Ty::Int(to)) = (&of[0], &wanted[0])
                && from != to
            {
                let bits = bits_of(*to);
                values = values
                    .into_iter()
                    .map(|v| out.resize(from.signed(), v, bits))
                    .collect();
            }
            let (frame, ..) = self.written_to_frame(out, &wanted[0], *n, &values);
            return vec![frame, size, zero];
        }
        if as_list(&ty, param) {
            values.push(out.int(form::Bits::B64, 0));
            return values;
        }
        if ty != *param {
            return self.widen_passed(out, &ty, param, values);
        }
        values
    }

    /// Whether `a` and `b` have identical in-memory scalar representations
    /// recursively (including inside boxed arrays, tuples, and structs).
    fn same_representation(&self, a: &Ty, b: &Ty) -> bool {
        if a == b {
            return true;
        }
        match (a, b) {
            (Ty::Int(_), Ty::Int(_)) => self.scalars(a) == self.scalars(b),
            (Ty::Tuple(xs), Ty::Tuple(ys)) => {
                xs.len() == ys.len()
                    && xs
                        .iter()
                        .zip(ys)
                        .all(|(x, y)| self.same_representation(x, y))
            }
            (Ty::Struct(s, xa), Ty::Struct(t, xb)) if s == t => {
                let defs = self.typed.defs;
                defs.fields[*s]
                    .iter()
                    .all(|f| self.same_representation(&f.subst(xa), &f.subst(xb)))
            }
            (Ty::Array(xa, na), Ty::Array(xb, nb)) => {
                na == nb && self.same_representation(&xa[0], &xb[0])
            }
            (Ty::Matrix(xa, sa), Ty::Matrix(xb, sb)) => {
                sa == sb && self.same_representation(&xa[0], &xb[0])
            }
            _ => false,
        }
    }

    /// Widens the scalars of a value of type `from` to match a parameter of
    /// type `to` when a range in `from` is held by a wider range in `to`.
    fn widen_passed(
        &mut self,
        out: &mut Out<'a>,
        from: &Ty,
        to: &Ty,
        values: Vec<form::Value>,
    ) -> Vec<form::Value> {
        if from == to {
            return values;
        }
        match (from.strip_unit(), to.strip_unit()) {
            (Ty::Int(a), Ty::Int(b)) => {
                if self.scalars(from) == self.scalars(to) {
                    return values;
                }
                if b.wide() {
                    self.wide_from(out, *a, &values)
                } else {
                    vec![out.resize(a.signed(), values[0], bits_of(*b))]
                }
            }
            (Ty::Tuple(a), Ty::Tuple(b)) if a.len() == b.len() => {
                let mut at = 0;
                let mut widened = Vec::new();
                for (x, y) in a.iter().zip(b) {
                    let n = self.size(x);
                    widened.extend(self.widen_passed(out, x, y, values[at..at + n].to_vec()));
                    at += n;
                }
                widened
            }
            (Ty::Struct(s, a), Ty::Struct(t, b)) if s == t => {
                let values = self.open(out, from, &values);
                let defs = self.typed.defs;
                let mut at = 0;
                let mut widened = Vec::new();
                for f in &defs.fields[*s] {
                    let (x, y) = (f.subst(a), f.subst(b));
                    let n = self.size(&x);
                    widened.extend(self.widen_passed(out, &x, &y, values[at..at + n].to_vec()));
                    at += n;
                }
                self.close(out, to, widened)
            }
            (Ty::Enum(e, a), Ty::Enum(t, b)) if e == t && !self.boxed(from) => {
                let defs = self.typed.defs;
                let from_layout = self.layout(*e, a);
                let to_layout = self.layout(*e, b);
                let tag = values[0];
                let from_places = &values[1..];
                let n_cases = defs.cases[*e].len();
                let blocks = out.switch(tag, n_cases);
                let mut ends = Vec::with_capacity(n_cases);
                for (k, &block) in blocks.iter().enumerate() {
                    out.current = block;
                    let mut to_places: Vec<Option<form::Value>> =
                        vec![None; to_layout.places.len()];
                    if let Some(case_ty) = &defs.cases[*e][k] {
                        let from_case = case_ty.subst(a);
                        let to_case = case_ty.subst(b);
                        let case_values: Vec<form::Value> = from_layout.cases[k]
                            .iter()
                            .map(|&place| from_places[place])
                            .collect();
                        let widened_case =
                            self.widen_passed(out, &from_case, &to_case, case_values);
                        for (value, &place) in widened_case.into_iter().zip(&to_layout.cases[k]) {
                            to_places[place] = Some(value);
                        }
                    }
                    let mut out_values = vec![tag];
                    for (place, ty) in to_places.into_iter().zip(&to_layout.places) {
                        out_values.push(match place {
                            Some(v) => v,
                            None => out.zero(*ty),
                        });
                    }
                    ends.push((out.current, out_values));
                }
                let out_types = self.scalars(to);
                out.join(&out_types, ends)
            }
            (Ty::Array(a, n), Ty::Array(b, m)) if n == m => {
                if self.is_boxed_array(from) {
                    if self.same_representation(&a[0], &b[0]) {
                        return values;
                    }
                    return vec![self.widen_boxed_array(out, &a[0], &b[0], *n, values[0])];
                }
                let step = self.size(&a[0]);
                let mut widened = Vec::new();
                for i in 0..(*n as usize) {
                    let slice = values[i * step..(i + 1) * step].to_vec();
                    widened.extend(self.widen_passed(out, &a[0], &b[0], slice));
                }
                widened
            }
            (Ty::Matrix(a, sa), Ty::Matrix(b, sb)) if sa == sb => {
                let total: u64 = sa.iter().product();
                if self.is_boxed_array(from) {
                    if self.same_representation(&a[0], &b[0]) {
                        return values;
                    }
                    return vec![self.widen_boxed_array(out, &a[0], &b[0], total, values[0])];
                }
                let step = self.size(&a[0]);
                let mut widened = Vec::new();
                for i in 0..(total as usize) {
                    let slice = values[i * step..(i + 1) * step].to_vec();
                    widened.extend(self.widen_passed(out, &a[0], &b[0], slice));
                }
                widened
            }
            _ => values,
        }
    }

    /// Allocates a new boxed array buffer and widens `n` elements from `from_elem`
    /// to `to_elem` in a tight loop.
    pub(super) fn widen_boxed_array(
        &mut self,
        out: &mut Out<'a>,
        from_elem: &Ty,
        to_elem: &Ty,
        n: u64,
        src_ptr: form::Value,
    ) -> form::Value {
        let from_kinds = self.scalars(from_elem);
        let (from_places, from_stride) = form::element(&from_kinds);
        let from_layout: Vec<(form::Type, u64)> = from_kinds.into_iter().zip(from_places).collect();
        let (dst_ptr, dst_layout, dst_stride) = self.alloc_boxed_array(out, to_elem, n);

        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(n));
        let header = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[header].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![start],
        });

        out.current = header;
        let cond = out.compare(form::Compare::LessU, idx, limit);
        let exit = out.new_block();
        let body = out.new_block();
        out.blocks[header].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit,
                    args: Vec::new(),
                },
                form::Jump {
                    block: body,
                    args: Vec::new(),
                },
            ],
        };

        out.current = body;
        let f_stride = out.int(form::Bits::B64, i128::from(from_stride));
        let f_off = out.binary(form::Binary::Mul, idx, f_stride);
        let f_addr = out.binary(form::Binary::Add, src_ptr, f_off);
        let loaded = self.load(out, f_addr, &from_layout);
        let widened = self.widen_passed(out, from_elem, to_elem, loaded);

        let d_stride = out.int(form::Bits::B64, i128::from(dst_stride));
        let d_off = out.binary(form::Binary::Mul, idx, d_stride);
        let d_addr = out.binary(form::Binary::Add, dst_ptr, d_off);
        for (val, (ty, place)) in widened.into_iter().zip(&dst_layout) {
            let to = out.moved(d_addr, *place);
            out.emit(
                form::Op::Store {
                    ty: *ty,
                    address: to,
                    value: val,
                },
                Vec::new(),
            );
        }

        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });

        out.current = exit;
        dst_ptr
    }

    /// Lowers `utf8(bytes)`: the text is the address and the size the bytes
    /// have, read once, and the error holds the place the runtime found.
    pub(super) fn utf8(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let Ty::Enum(e, args) = &ty else {
            unreachable!("checked")
        };
        let bytes = self.expr(out, &call.args[0].value, env).1;
        let read = (bytes[0], bytes[1]);
        let seen = self.call_runtime(out, Runtime::Valid, vec![read.0, read.1], VALID.to_vec());
        let layout = self.layout(*e, args);
        let valid = out.int(form::Bits::B8, 1);
        let ok = out.compare(form::Compare::Equal, seen[0], valid);
        let case = out.int(form::Bits::B8, 1);
        let case = out.binary(form::Binary::Sub, case, seen[0]);
        // A place that both cases use holds the value of the case that is held.
        let mut ok_values: Vec<Option<form::Value>> = vec![None; layout.places.len()];
        let mut err_values = ok_values.clone();
        for (value, &place) in [read.0, read.1].iter().zip(&layout.cases[0]) {
            ok_values[place] = Some(*value);
        }
        err_values[layout.cases[1][0]] = Some(seen[1]);
        let mut places = Vec::new();
        for (k, ty) in layout.places.iter().enumerate() {
            let zero = out.zero(*ty);
            let then = ok_values[k].unwrap_or(zero);
            let otherwise = err_values[k].unwrap_or(zero);
            places.push(out.choose(ok, then, otherwise));
        }
        let mut values = vec![case];
        values.extend(places);
        (ty, values)
    }

    /// The types of the scalars of each element of a list of the type.
    pub(super) fn element(&self, list: &Ty) -> Vec<form::Type> {
        match list {
            Ty::List(of) | Ty::Slice(of) | Ty::Array(of, _) | Ty::Matrix(of, _) => {
                self.scalars(&of[0])
            }
            Ty::Struct(s, args)
                if self.typed.defs.secret == Some(*s)
                    && let Some(Ty::Slice(of)) = args.first() =>
            {
                self.scalars(&of[0])
            }
            Ty::Text => self.scalars(&Ty::Int(Int::U8)),
            _ => unreachable!("checked"),
        }
    }

    /// Lowers `freeze`, handing the list's owned buffer to the region stack of
    /// the resulting `Slice` with zero copy.
    pub(super) fn freeze(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let (list_ty, values) = self.expr(out, &call.args[0].value, env);
        let scalars = self.element(&list_ty);
        let (_, stride) = form::element(&scalars);
        let ptr = if stride == 0 {
            values[0]
        } else {
            out.emit(
                form::Op::System {
                    call: form::System::OwnedFreeze,
                    args: vec![values[0], values[2]],
                },
                vec![form::Type::Address],
            )[0]
        };
        (self.typed.type_of(expr, env), vec![ptr, values[1]])
    }

    /// Lowers `__with_capacity(cap)`: returns an empty list `[start, 0, cap]`
    /// with pre-allocated backing storage for `cap` elements. When `cap == 0`
    /// or the element has zero size, no memory is requested. If `cap * stride`
    /// would overflow or exceed the allocator's limit, requests a huge size so
    /// the allocator cleanly refuses it.
    pub(super) fn with_capacity(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let scalars = self.element(&ty);
        let (_, stride) = form::element(&scalars);
        let cap = self.expr(out, &call.args[0].value, env).1[0];
        let zero = out.int(form::Bits::B64, 0);
        let none = out.constant(form::Constant::Null, form::Type::Address);
        if stride == 0 {
            return (ty, vec![none, zero, cap]);
        }
        let is_zero = out.compare(form::Compare::Equal, cap, zero);
        let blocks = out.switch(is_zero, 2);
        let (alloc_block, empty_block) = (blocks[0], blocks[1]);
        out.current = alloc_block;
        let max_cap = ((1u64 << 62) - 1) / stride;
        let limit = out.int(form::Bits::B64, i128::from(max_cap));
        let overflows = out.compare(form::Compare::LessU, limit, cap);
        let width = out.int(form::Bits::B64, i128::from(stride));
        let product = out.binary(form::Binary::Mul, cap, width);
        let huge = out.int(form::Bits::B64, i128::from((1u64 << 62) + 1));
        let bytes = out.choose(overflows, huge, product);
        let start = out.emit(
            form::Op::System {
                call: form::System::OwnedAlloc,
                args: vec![bytes],
            },
            vec![form::Type::Address, form::Type::Int(form::Bits::B64)],
        )[0];
        let alloc_end = out.current;
        out.current = empty_block;
        let empty_end = out.current;
        let list_types = [
            form::Type::Address,
            form::Type::Int(form::Bits::B64),
            form::Type::Int(form::Bits::B64),
        ];
        let values = out.join(
            &list_types,
            vec![
                (alloc_end, vec![start, zero, cap]),
                (empty_end, vec![none, zero, zero]),
            ],
        );
        (ty, values)
    }

    /// Lowers `of[a..b]`, `of[..b]`, or `of[a..]`: the address of element `a`
    /// and `b - a` elements, with nothing copied.
    pub(super) fn piece(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        (of, from, to): (&'a Expr, Option<&'a Expr>, Option<&'a Expr>),
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        if matches!(self.typed.type_of(of, env), Ty::Array(..) | Ty::Matrix(..)) {
            return self.array_slice(out, expr, (of, from, to), env);
        }
        let (ty, values) = self.expr(out, of, env);
        let (_, stride) = form::element(&self.element(&ty));
        let (address, size) = (values[0], values[1]);
        let to = match to {
            Some(to) => self.expr(out, to, env).1[0],
            None => size,
        };
        let (start, count) = match from {
            Some(from) => {
                let from = self.expr(out, from, env).1[0];
                (Some(from), out.binary(form::Binary::Sub, to, from))
            }
            None => (None, to),
        };
        let address = match start {
            Some(from) => {
                let width = out.int(form::Bits::B64, i128::from(stride));
                let offset = out.binary(form::Binary::Mul, from, width);
                out.binary(form::Binary::Add, address, offset)
            }
            None => address,
        };
        (self.typed.type_of(expr, env), vec![address, count])
    }

    /// Lowers a compile-time static slice `of[start..end]` (or `of[..end]`,
    /// `of[start..]`, `of[..]`) on a fixed-size array or matrix.
    fn array_slice(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        (of, _from, _to): (&'a Expr, Option<&'a Expr>, Option<&'a Expr>),
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let src_ty = self.typed.type_of(of, env);
        let result_ty = self.typed.type_of(expr, env);
        let tail_elems: u64 = match &src_ty {
            Ty::Array(_, _) => 1,
            Ty::Matrix(_, sizes) => sizes[1..].iter().product(),
            _ => unreachable!("checked"),
        };
        let (start, end) = self.typed.array_slices[&addr(expr)];
        let slice_elems = (end - start) * tail_elems;
        let start_elem = start * tail_elems;
        if slice_elems == 0 {
            let _ = self.expr(out, of, env);
            return (result_ty, Vec::new());
        }
        if let Expr::Name { name, .. } = of
            && (self.in_gpu_kernel || !out.gpu_handles.contains_key(name))
            && let Some(at) = out.find(name)
            && let Some(home) = out.names()[at].home.clone()
        {
            let address = out.moved(home.frame, start_elem * home.stride);
            let loaded = self.load_subarray(
                out,
                address,
                &home.scalars,
                home.stride,
                slice_elems,
                &result_ty,
            );
            return (result_ty, loaded);
        }
        if self.in_gpu_kernel
            && let Some(path) = super::for_arrays::field_access_path(of)
            && let Some(home) = out.field_homes.get(&path).cloned()
        {
            let address = out.moved(home.frame, start_elem * home.stride);
            let loaded = self.load_subarray(
                out,
                address,
                &home.scalars,
                home.stride,
                slice_elems,
                &result_ty,
            );
            return (result_ty, loaded);
        }
        let (array_ty, values) = self.expr(out, of, env);
        let (element, _) = array_ty.elements().expect("checked");
        if self.is_boxed_array(&array_ty) {
            let kinds = self.scalars(element);
            let (places, stride) = form::element(&kinds);
            let scalars: Vec<(form::Type, u64)> = kinds.into_iter().zip(places).collect();
            let address = out.moved(values[0], start_elem * stride);
            let loaded =
                self.load_subarray(out, address, &scalars, stride, slice_elems, &result_ty);
            return (result_ty, loaded);
        }
        let leaf_size = self.size(element);
        let from_idx = start_elem as usize * leaf_size;
        let len = slice_elems as usize * leaf_size;
        (result_ty, values[from_idx..from_idx + len].to_vec())
    }

    /// Lowers `push`, which gives the list with the item after its last
    /// element, and `append`, which gives it with the elements of another
    /// list there.
    pub(super) fn push(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let (ty, mut args) = self.expr(out, &call.args[0].value, env);
        let more = self.expr(out, &call.args[1].value, env).1;
        let results = self.scalars(&ty);
        let kind = match super::super::written_name(&call.callee).ends_with("append") {
            true => {
                args.extend(&more[..2]);
                Runtime::Append(self.element(&ty))
            }
            false => {
                args.extend(more);
                Runtime::Push(self.element(&ty))
            }
        };
        let values = self.call_runtime(out, kind, args, results);
        (ty, values)
    }

    /// Whether `e`, an index or a field of one, reads through the `Index` of a
    /// type that is not built in, which is a call of its `at`.
    pub(super) fn by_trait(&self, e: &Expr, env: &[Ty]) -> bool {
        match e {
            Expr::Index { .. } => self.typed.indexer(e, env).is_some(),
            Expr::Field { of, .. } => self.by_trait(of, env),
            _ => false,
        }
    }

    /// Whether `e`, an index or a field of one, reads inside an array.
    pub(super) fn over_array(&self, e: &Expr, env: &[Ty]) -> bool {
        match e {
            Expr::Index { of, .. } => match self.typed.type_of(of, env) {
                Ty::Array(..) | Ty::Matrix(..) | Ty::DynArray(..) => true,
                Ty::Struct(s, args)
                    if self.typed.defs.secret == Some(s)
                        && matches!(args.first(), Some(Ty::Array(..))) =>
                {
                    true
                }
                _ => false,
            },
            Expr::Field { of, .. } => self.over_array(of, env),
            _ => false,
        }
    }

    /// Result type and number of leaf elements covered by `array[index]`.
    /// Full indexing returns `(element, 1)`; partial indexing on a matrix
    /// returns `(sub_array_ty, product_of_remaining_dims)`.
    pub(super) fn subarray_shape(&self, array: &Ty, index: &Expr) -> (Ty, u64) {
        match array {
            Ty::Matrix(elem, sizes) => {
                let k = match index {
                    Expr::Tuple { items, .. } => items.len(),
                    _ => 1,
                };
                if k < sizes.len() {
                    let rem = &sizes[k..];
                    let slice_elems: u64 = rem.iter().product();
                    let sub_ty = if rem.len() == 1 {
                        Ty::Array(vec![elem[0].clone()], rem[0])
                    } else {
                        Ty::Matrix(vec![elem[0].clone()], rem.to_vec())
                    };
                    (sub_ty, slice_elems)
                } else {
                    (elem[0].clone(), 1)
                }
            }
            Ty::Array(elem, _) => (elem[0].clone(), 1),
            _ => unreachable!("checked"),
        }
    }

    /// Loads either a single element (`slice_elems == 1`) or a sub-array
    /// starting at `address`. When the sub-array itself is boxed, returns
    /// `address` directly with zero copy; otherwise loads each leaf element.
    pub(super) fn load_subarray(
        &mut self,
        out: &mut Out<'a>,
        address: form::Value,
        leaf_scalars: &[(form::Type, u64)],
        leaf_stride: u64,
        slice_elems: u64,
        result_ty: &Ty,
    ) -> Vec<form::Value> {
        if slice_elems == 0 {
            return Vec::new();
        }
        if slice_elems == 1 {
            return self.load(out, address, leaf_scalars);
        }
        if self.is_boxed_array(result_ty) {
            return vec![address];
        }
        let mut out_vals = Vec::with_capacity(slice_elems as usize * leaf_scalars.len());
        for k in 0..slice_elems {
            let elem_addr = out.moved(address, k * leaf_stride);
            out_vals.extend(self.load(out, elem_addr, leaf_scalars));
        }
        out_vals
    }

    /// Stores either a single element (`slice_elems == 1`) or a sub-array
    /// starting at `address`. When `val_ty` is a boxed array, copies its bytes
    /// with `Runtime::Copy`; otherwise stores each leaf element's scalars.
    pub(super) fn store_subarray(
        &mut self,
        out: &mut Out<'a>,
        address: form::Value,
        (leaf_scalars, leaf_stride): (&[(form::Type, u64)], u64),
        slice_elems: u64,
        (val_ty, values): (&Ty, &[form::Value]),
    ) {
        if slice_elems == 0 {
            return;
        }
        if slice_elems == 1 {
            for ((ty, place), value) in leaf_scalars.iter().zip(values) {
                let to = out.moved(address, *place);
                out.emit(
                    form::Op::Store {
                        ty: *ty,
                        address: to,
                        value: *value,
                    },
                    Vec::new(),
                );
            }
            return;
        }
        if self.is_boxed_array(val_ty) {
            let byte_len = out.int(form::Bits::B64, i128::from(slice_elems * leaf_stride));
            let _ = self.call_runtime(
                out,
                Runtime::Copy,
                vec![address, values[0], byte_len],
                Vec::new(),
            );
            return;
        }
        let step = leaf_scalars.len().max(1);
        for (k, chunk) in values.chunks(step).enumerate().take(slice_elems as usize) {
            let elem_addr = out.moved(address, k as u64 * leaf_stride);
            for ((ty, place), value) in leaf_scalars.iter().zip(chunk) {
                let to = out.moved(elem_addr, *place);
                out.emit(
                    form::Op::Store {
                        ty: *ty,
                        address: to,
                        value: *value,
                    },
                    Vec::new(),
                );
            }
        }
    }

    /// Lowers `of[index]` of an array or matrix, returning either one element
    /// or a sub-array when fewer than all axes of a matrix are indexed.
    pub(super) fn array_element(
        &mut self,
        out: &mut Out<'a>,
        _expr: &'a Expr,
        (of, index): (&'a Expr, &'a Expr),
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        // A fused elementwise `for` producer already evaluated its scalar value
        // at the enclosing consumer's indices, so reading `prod[i, ...]` needs
        // no memory load.
        if let Expr::Name { name, .. } = of
            && let Some((elem_ty, vals)) = out.fused_scalars.get(name).cloned()
        {
            return (elem_ty, vals);
        }
        // An array that is kept in the frame is read at the element or slice alone,
        // unless it currently lives in a resident GPU buffer and is being read
        // on the host.
        if let Expr::Name { name, .. } = of
            && (self.in_gpu_kernel || !out.gpu_handles.contains_key(name))
            && let Some(at) = out.find(name)
            && let Some(home) = out.names()[at].home.clone()
        {
            let array = out.names()[at].ty.clone();
            let (result_ty, slice_elems) = self.subarray_shape(&array, index);
            let address = match self.constant_index(&array, index, env) {
                Some(at) => out.moved(home.frame, at as u64 * home.stride),
                None => self.element_address(out, home.frame, home.stride, (&array, index), env),
            };
            let loaded = self.load_subarray(
                out,
                address,
                &home.scalars,
                home.stride,
                slice_elems,
                &result_ty,
            );
            return (result_ty, loaded);
        }
        if self.in_gpu_kernel
            && let Some(path) = super::for_arrays::field_access_path(of)
            && let Some(home) = out.field_homes.get(&path).cloned()
        {
            let array = self.typed.type_of(of, env);
            let (result_ty, slice_elems) = self.subarray_shape(&array, index);
            let address = match self.constant_index(&array, index, env) {
                Some(at) => out.moved(home.frame, at as u64 * home.stride),
                None => self.element_address(out, home.frame, home.stride, (&array, index), env),
            };
            let loaded = self.load_subarray(
                out,
                address,
                &home.scalars,
                home.stride,
                slice_elems,
                &result_ty,
            );
            return (result_ty, loaded);
        }
        let (raw_ty, values) = self.expr(out, of, env);
        let (secret_struct, array) = match raw_ty {
            Ty::Struct(s, mut args)
                if self.typed.defs.secret == Some(s)
                    && matches!(args.first(), Some(Ty::Array(..))) =>
            {
                (Some(s), args.remove(0))
            }
            other => (None, other),
        };
        if let Ty::DynArray(of, dims) = &array {
            let element = &of[0];
            if self.in_gpu_kernel
                && let Some(gpu_et) = self.gpu_element_type(element)
            {
                let gpu_stride = u64::from(gpu_et.byte_stride());
                let address =
                    self.dyn_element_address(out, values[0], gpu_stride, dims, index, env);
                let k = match index {
                    Expr::Tuple { items, .. } => items.len(),
                    _ => 1,
                };
                if k == dims.len() {
                    let loaded = out.emit(
                        form::Op::Load {
                            ty: gpu_et.scalar_type(),
                            address,
                        },
                        vec![gpu_et.scalar_type()],
                    )[0];
                    let val = self.narrow_gpu_loaded_scalar(out, element, loaded);
                    return (element.clone(), vec![val]);
                }
                let rem = &dims[k..];
                let result_ty =
                    super::super::for_arrays::with_any_array_shape(element.clone(), rem);
                if matches!(result_ty, Ty::DynArray(..)) || self.is_boxed_array(&result_ty) {
                    return (result_ty, vec![address]);
                }
                let (_, slice_elems) = result_ty.elements().expect("static sub-array");
                let mut out_vals = Vec::with_capacity(slice_elems as usize);
                for idx in 0..slice_elems {
                    let elem_addr = out.moved(address, idx * gpu_stride);
                    let loaded = out.emit(
                        form::Op::Load {
                            ty: gpu_et.scalar_type(),
                            address: elem_addr,
                        },
                        vec![gpu_et.scalar_type()],
                    )[0];
                    out_vals.push(self.narrow_gpu_loaded_scalar(out, element, loaded));
                }
                return (result_ty, out_vals);
            }
            let kinds = self.scalars(element);
            let (places, stride) = form::element(&kinds);
            let scalars: Vec<(form::Type, u64)> = kinds.into_iter().zip(places).collect();
            let address = self.dyn_element_address(out, values[0], stride, dims, index, env);
            let k = match index {
                Expr::Tuple { items, .. } => items.len(),
                _ => 1,
            };
            if k == dims.len() {
                return (element.clone(), self.load(out, address, &scalars));
            }
            let rem = &dims[k..];
            let result_ty = super::super::for_arrays::with_any_array_shape(element.clone(), rem);
            if matches!(result_ty, Ty::DynArray(..)) {
                return (result_ty, vec![address]);
            }
            let (_, slice_elems) = result_ty.elements().expect("static sub-array");
            let loaded =
                self.load_subarray(out, address, &scalars, stride, slice_elems, &result_ty);
            return (result_ty, loaded);
        }
        let (element, n) = array.elements().expect("checked");
        let (sub_ty, slice_elems) = self.subarray_shape(&array, index);
        let leaf_ty = match secret_struct {
            Some(s) => Ty::Struct(s, vec![element.clone()]),
            None => element.clone(),
        };
        let result_ty = match secret_struct {
            Some(s) => Ty::Struct(s, vec![sub_ty]),
            None => sub_ty,
        };
        if slice_elems == 0 {
            let _ = self.expr(out, index, env);
            return (result_ty, Vec::new());
        }
        if secret_struct.is_none() && self.is_boxed_array(&array) {
            if self.in_gpu_kernel
                && let Some(gpu_et) = self.gpu_element_type(element)
            {
                let gpu_stride = u64::from(gpu_et.byte_stride());
                let address = match self.constant_index(&array, index, env) {
                    Some(at) => out.moved(values[0], at as u64 * gpu_stride),
                    None => self.element_address(out, values[0], gpu_stride, (&array, index), env),
                };
                if slice_elems > 1 && self.is_boxed_array(&result_ty) {
                    return (result_ty, vec![address]);
                }
                let mut out_vals = Vec::with_capacity(slice_elems as usize);
                for idx in 0..slice_elems {
                    let elem_addr = out.moved(address, idx * gpu_stride);
                    let loaded = out.emit(
                        form::Op::Load {
                            ty: gpu_et.scalar_type(),
                            address: elem_addr,
                        },
                        vec![gpu_et.scalar_type()],
                    )[0];
                    out_vals.push(self.narrow_gpu_loaded_scalar(out, element, loaded));
                }
                return (result_ty, out_vals);
            }
            let kinds = self.scalars(element);
            let (places, stride) = form::element(&kinds);
            let scalars: Vec<(form::Type, u64)> = kinds.into_iter().zip(places).collect();
            let address = match self.constant_index(&array, index, env) {
                Some(at) => out.moved(values[0], at as u64 * stride),
                None => self.element_address(out, values[0], stride, (&array, index), env),
            };
            let loaded =
                self.load_subarray(out, address, &scalars, stride, slice_elems, &result_ty);
            return (result_ty, loaded);
        }
        if let Some(at) = self.constant_index(&array, index, env) {
            let leaf_size = self.size(&leaf_ty);
            let from = at * leaf_size;
            let len = slice_elems as usize * leaf_size;
            return (result_ty, values[from..from + len].to_vec());
        }
        let (frame, scalars, stride) = self.written_to_frame(out, &leaf_ty, n, &values);
        let address = self.element_address(out, frame, stride, (&array, index), env);
        let loaded = self.load_subarray(out, address, &scalars, stride, slice_elems, &result_ty);
        (result_ty, loaded)
    }

    /// The place among the leaf elements of the array or the matrix `of` that an
    /// index reads (or starts at for a sub-array), when it is known where the
    /// program is built. A matrix's elements are held row after row, the last
    /// axis the one that changes first.
    pub(super) fn constant_index(&self, of: &Ty, index: &Expr, env: &[Ty]) -> Option<usize> {
        match (of, index) {
            (Ty::Matrix(_, sizes), Expr::Tuple { items, .. }) => {
                let prefix = (items.iter().zip(sizes)).try_fold(0usize, |at, (e, n)| {
                    Some(at * *n as usize + self.constant_one(e, env)?)
                })?;
                let slice_elems: usize = sizes[items.len()..].iter().map(|&n| n as usize).product();
                Some(prefix * slice_elems)
            }
            (Ty::Matrix(_, sizes), single) => {
                let prefix = self.constant_one(single, env)?;
                let slice_elems: usize = sizes[1..].iter().map(|&n| n as usize).product();
                Some(prefix * slice_elems)
            }
            _ => self.constant_one(index, env),
        }
    }

    /// The number one index is, when it is known where the program is built.
    fn constant_one(&self, index: &Expr, env: &[Ty]) -> Option<usize> {
        match (index, self.typed.type_of(index, env)) {
            (
                Expr::Number {
                    magnitude,
                    negative: false,
                    ..
                },
                _,
            ) => Some(*magnitude as usize),
            (_, Ty::Int(t)) if t.min() == t.max() => Some(t.min() as usize),
            _ => None,
        }
    }

    /// Writes the `n` elements of an array, given as their scalars, to bytes of
    /// the function's frame laid out as the elements of a list are, and gives
    /// where they are, the places of the scalars of an element, and how many
    /// bytes an element takes.
    pub(super) fn written_to_frame(
        &mut self,
        out: &mut Out<'a>,
        element: &Ty,
        n: u64,
        values: &[form::Value],
    ) -> (form::Value, Vec<(form::Type, u64)>, u64) {
        let scalars = self.scalars(element);
        let (places, stride) = form::element(&scalars);
        let frame = out.emit(
            form::Op::Frame { bytes: n * stride },
            vec![form::Type::Address],
        )[0];
        let at = |out: &mut Out<'a>, offset: u64| match offset {
            0 => frame,
            _ => {
                let by = out.int(form::Bits::B64, i128::from(offset));
                out.binary(form::Binary::Add, frame, by)
            }
        };
        for (k, element) in values.chunks(scalars.len().max(1)).enumerate() {
            for (value, place) in element.iter().zip(&places) {
                let address = at(out, k as u64 * stride + place);
                out.emit(
                    form::Op::Store {
                        ty: out.types[value.0],
                        address,
                        value: *value,
                    },
                    Vec::new(),
                );
            }
        }
        (frame, scalars.into_iter().zip(places).collect(), stride)
    }

    /// The address of the element (or start of the sub-array) of the array or
    /// the matrix `of` at `index`, in bytes laid out as a list's, the elements
    /// of a matrix row after row.
    pub(super) fn element_address(
        &mut self,
        out: &mut Out<'a>,
        frame: form::Value,
        stride: u64,
        (of, index): (&Ty, &'a Expr),
        env: &[Ty],
    ) -> form::Value {
        let place = match (of, index) {
            (Ty::Matrix(_, sizes), Expr::Tuple { items, .. }) => {
                let mut place = self.index_number(out, &items[0], env);
                for (e, n) in items.iter().zip(sizes).skip(1) {
                    let size = out.int(form::Bits::B64, i128::from(*n));
                    let row = out.binary(form::Binary::Mul, place, size);
                    let at = self.index_number(out, e, env);
                    place = out.binary(form::Binary::Add, row, at);
                }
                let slice_elems: u64 = sizes[items.len()..].iter().product();
                if slice_elems > 1 {
                    let scale = out.int(form::Bits::B64, i128::from(slice_elems));
                    place = out.binary(form::Binary::Mul, place, scale);
                }
                place
            }
            (Ty::Matrix(_, sizes), single) => {
                let mut place = self.index_number(out, single, env);
                let slice_elems: u64 = sizes[1..].iter().product();
                if slice_elems > 1 {
                    let scale = out.int(form::Bits::B64, i128::from(slice_elems));
                    place = out.binary(form::Binary::Mul, place, scale);
                }
                place
            }
            _ => self.index_number(out, index, env),
        };
        let width = out.int(form::Bits::B64, i128::from(stride));
        let offset = out.binary(form::Binary::Mul, place, width);
        out.binary(form::Binary::Add, frame, offset)
    }

    /// The number one index is, as a 64-bit integer.
    fn index_number(&mut self, out: &mut Out<'a>, index: &'a Expr, env: &[Ty]) -> form::Value {
        let (at, number) = self.expr(out, index, env);
        match at {
            Ty::Int(t) if bits_of(t) == form::Bits::B64 => number[0],
            _ => out.widen(false, number[0]),
        }
    }

    /// Works out where the element or the part of one that `expr` reads is,
    /// without reading it: its type, the address of its first byte, and each
    /// of its scalars with its place from the address. `expr` is an index,
    /// or a field, or the `size`, of a part of one.
    pub(super) fn element_at(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        env: &[Ty],
    ) -> (Ty, form::Value, Vec<(form::Type, u64)>) {
        let defs = self.typed.defs;
        match expr {
            Expr::Index { of, index, .. } => {
                let (list, values) = self.expr(out, of, env);
                let (at, number) = self.expr(out, index, env);
                let scalars = match list {
                    Ty::Text => self.scalars(&Ty::Int(Int::U8)),
                    _ => self.element(&list),
                };
                let (places, stride) = form::element(&scalars);
                let place = match at {
                    Ty::Int(t) if bits_of(t) == form::Bits::B64 => number[0],
                    _ => out.widen(false, number[0]),
                };
                let width = out.int(form::Bits::B64, i128::from(stride));
                let offset = out.binary(form::Binary::Mul, place, width);
                let address = out.binary(form::Binary::Add, values[0], offset);
                let element = match &list {
                    Ty::List(of) | Ty::Slice(of) => of[0].clone(),
                    Ty::Struct(s, args)
                        if defs.secret == Some(*s)
                            && let Some(Ty::Slice(of)) = args.first() =>
                    {
                        Ty::Struct(*s, vec![of[0].clone()])
                    }
                    _ => Ty::Int(Int::U8),
                };
                (element, address, scalars.into_iter().zip(places).collect())
            }
            Expr::Field { of, name, .. } => {
                let (ty, address, scalars) = self.element_at(out, of, env);
                // A struct kept in a node is read from the node its address is.
                let (address, scalars) = match self.boxed(&ty) {
                    true => {
                        let node = self.load(out, address, &scalars)[0];
                        let inner = self.inner_scalars(&ty);
                        let (places, _) = form::element(&inner);
                        (node, inner.into_iter().zip(places).collect())
                    }
                    false => (address, scalars),
                };
                let (start, size, ty) = match ty {
                    ty if defs.is_sized(&ty) && name == "size" => (1, 1, Ty::Int(Int::U64)),
                    Ty::Struct(s, args) => {
                        let mut start = 0;
                        let mut found = None;
                        for (field, t) in defs.file.structs[s].fields.iter().zip(&defs.fields[s]) {
                            let t = t.subst(&args);
                            if &field.name == name {
                                found = Some(t);
                                break;
                            }
                            start += self.size(&t);
                        }
                        let t = found.expect("checked");
                        (start, self.size(&t), t)
                    }
                    _ => unreachable!("checked"),
                };
                (ty, address, scalars[start..start + size].to_vec())
            }
            _ => unreachable!("checked"),
        }
    }

    /// Reads the scalars at their places from the address.
    pub(super) fn load(
        &mut self,
        out: &mut Out<'a>,
        address: form::Value,
        scalars: &[(form::Type, u64)],
    ) -> Vec<form::Value> {
        scalars
            .iter()
            .map(|&(ty, place)| {
                let at = match place {
                    0 => address,
                    _ => {
                        let by = out.int(form::Bits::B64, i128::from(place));
                        out.binary(form::Binary::Add, address, by)
                    }
                };
                out.emit(form::Op::Load { ty, address: at }, vec![ty])[0]
            })
            .collect()
    }

    /// Lowers a string literal that holds expressions: the parts are joined
    /// into one text.
    pub(super) fn interpolation(
        &mut self,
        out: &mut Out<'a>,
        parts: &'a [Part],
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let count = parts.len();
        let mut args = Vec::new();
        for part in parts {
            args.extend(match part {
                Part::Text(text) => self.text(out, text),
                Part::Expr(e) => self.expr(out, e, env).1,
            });
        }
        let values = self.call_runtime(out, Runtime::Join(count), args, TEXT.to_vec());
        (Ty::Text, values)
    }

    /// Lowers a list written out, `[]` or `[a, b, c]`.
    /// The scalars of a value of type `from`, as the scalars of the type `to`
    /// that it is held as, a whole number being the width of its range where
    /// it is made and the width of the range of what holds it where it is kept.
    pub(super) fn held_as(
        &mut self,
        out: &mut Out<'a>,
        from: &Ty,
        to: &Ty,
        values: Vec<form::Value>,
    ) -> Vec<form::Value> {
        let signed = matches!(from.strip_unit(), Ty::Int(t) if t.min() < 0);
        let wanted = self.scalars(to);
        (values.into_iter().zip(wanted))
            .map(|(value, want)| match (out.types[value.0], want) {
                (form::Type::Int(have), form::Type::Int(bits)) if have != bits => {
                    out.resize(signed, value, bits)
                }
                _ => value,
            })
            .collect()
    }

    pub(super) fn list_literal(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        items: &'a [Expr],
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        if let Ty::Array(element, n) = &ty {
            if self.is_boxed_array(&ty) {
                let (ptr, scalars, stride) = self.alloc_boxed_array(out, &element[0], *n);
                for (k, item) in items.iter().enumerate() {
                    let (item_ty, held) = self.expr(out, item, env);
                    let held = self.held_as(out, &item_ty, &element[0], held);
                    let base = out.moved(ptr, k as u64 * stride);
                    for (val, (sty, place)) in held.into_iter().zip(&scalars) {
                        let to = out.moved(base, *place);
                        out.emit(
                            form::Op::Store {
                                ty: *sty,
                                address: to,
                                value: val,
                            },
                            Vec::new(),
                        );
                    }
                }
                return (ty, vec![ptr]);
            }
            // An item is typed by what it is written as, and the array by the
            // range of all its items, so an item is held as an element is.
            let mut values = Vec::new();
            for item in items {
                let (item_ty, held) = self.expr(out, item, env);
                values.extend(self.held_as(out, &item_ty, &element[0], held));
            }
            return (ty, values);
        }
        if matches!(ty, Ty::Matrix(..)) {
            if self.is_boxed_array(&ty) {
                let (element, total) = ty.elements().expect("checked");
                let (ptr, scalars, stride) = self.alloc_boxed_array(out, element, total);
                let row_elems = if items.is_empty() {
                    0
                } else {
                    total / items.len() as u64
                };
                let row_bytes = row_elems * stride;
                for (r, item) in items.iter().enumerate() {
                    let (item_ty, held) = self.expr(out, item, env);
                    let dst = out.moved(ptr, r as u64 * row_bytes);
                    if self.is_boxed_array(&item_ty) {
                        let len = out.int(form::Bits::B64, i128::from(row_bytes));
                        let _ = self.call_runtime(
                            out,
                            Runtime::Copy,
                            vec![dst, held[0], len],
                            Vec::new(),
                        );
                    } else {
                        for (k, elem_vals) in held.chunks(scalars.len().max(1)).enumerate() {
                            let base = out.moved(dst, k as u64 * stride);
                            for (&val, (sty, place)) in elem_vals.iter().zip(&scalars) {
                                let to = out.moved(base, *place);
                                out.emit(
                                    form::Op::Store {
                                        ty: *sty,
                                        address: to,
                                        value: val,
                                    },
                                    Vec::new(),
                                );
                            }
                        }
                    }
                }
                return (ty, vec![ptr]);
            }
            let mut values = Vec::new();
            for item in items {
                let (_, held) = self.expr(out, item, env);
                values.extend(held);
            }
            return (ty, values);
        }
        if matches!(ty, Ty::Struct(s, _) if self.typed.defs.map == Some(s) || self.typed.defs.set == Some(s))
        {
            let values = self.zeros(out, &ty);
            return (ty, values);
        }
        let scalars = self.element(&ty);
        let (places, stride) = form::element(&scalars);
        let is_slice = matches!(ty, Ty::Slice(_));
        if let Ty::Slice(of) = &ty
            && crate::check::lists_and_text::is_static_slice(self.typed.defs, &of[0], items)
        {
            return self.static_slice_literal(out, ty, items, &scalars);
        }
        let elements: Vec<Vec<form::Value>> = items
            .iter()
            .map(|item| self.expr(out, item, env).1)
            .collect();
        let count = out.int(form::Bits::B64, items.len() as i128);
        if items.is_empty() || stride == 0 {
            let none = out.constant(form::Constant::Null, form::Type::Address);
            return if is_slice {
                (ty, vec![none, count])
            } else {
                (ty, vec![none, count, count])
            };
        }
        let bytes = out.int(form::Bits::B64, items.len() as i128 * stride as i128);
        let start = if is_slice {
            out.emit(
                form::Op::System {
                    call: form::System::Allocate,
                    args: vec![bytes],
                },
                vec![form::Type::Address],
            )[0]
        } else {
            out.emit(
                form::Op::System {
                    call: form::System::OwnedAlloc,
                    args: vec![bytes],
                },
                vec![form::Type::Address, form::Type::Int(form::Bits::B64)],
            )[0]
        };
        for (k, element) in elements.into_iter().enumerate() {
            for (value, place) in element.into_iter().zip(&places) {
                let offset = out.int(form::Bits::B64, (k as u64 * stride + place) as i128);
                let address = out.binary(form::Binary::Add, start, offset);
                out.emit(
                    form::Op::Store {
                        ty: out.types[value.0],
                        address,
                        value,
                    },
                    Vec::new(),
                );
            }
        }
        if is_slice {
            (ty, vec![start, count])
        } else {
            (ty, vec![start, count, count])
        }
    }
}

impl<'a> Lowering<'a> {
    /// Lowers a static slice literal into the program's data with no runtime
    /// allocation.
    fn static_slice_literal(
        &mut self,
        out: &mut Out<'a>,
        ty: Ty,
        items: &'a [Expr],
        scalars: &[form::Type],
    ) -> (Ty, Vec<form::Value>) {
        let count = out.int(form::Bits::B64, items.len() as i128);
        if items.is_empty() {
            let none = out.constant(form::Constant::Null, form::Type::Address);
            return (ty, vec![none, count]);
        }
        let Ty::Slice(of) = &ty else {
            unreachable!("checked")
        };
        let defs = self.typed.defs;
        let (places, stride) = form::element(scalars);
        let stride = stride as usize;
        let datum = match &of[0] {
            Ty::Int(_) => {
                let mut bytes = Vec::with_capacity(items.len() * stride);
                for item in items {
                    let Expr::Number {
                        magnitude,
                        negative,
                        ..
                    } = item
                    else {
                        unreachable!("checked")
                    };
                    let magnitude = *magnitude as i128;
                    let number = if *negative {
                        magnitude.wrapping_neg()
                    } else {
                        magnitude
                    };
                    bytes.extend_from_slice(&number.to_le_bytes()[..stride]);
                }
                form::Datum::from(bytes)
            }
            Ty::Float(float) => {
                let mut bytes = Vec::with_capacity(items.len() * stride);
                for item in items {
                    let Expr::Float { text, negative, .. } = item else {
                        unreachable!("checked")
                    };
                    let bits = float.bits_of(text, *negative).expect("checked");
                    bytes.extend_from_slice(&bits.to_le_bytes()[..stride]);
                }
                form::Datum::from(bytes)
            }
            Ty::Text => {
                let mut datum = form::Datum {
                    bytes: vec![0; items.len() * stride],
                    addresses: Vec::with_capacity(items.len()),
                };
                for (k, item) in items.iter().enumerate() {
                    let Expr::Text { text, .. } = item else {
                        unreachable!("checked")
                    };
                    let text_datum = self.datum(text.clone().into());
                    let base = k * stride;
                    datum
                        .addresses
                        .push((base + places[0] as usize, text_datum));
                    let len_at = base + places[1] as usize;
                    datum.bytes[len_at..len_at + 8]
                        .copy_from_slice(&(text.len() as u64).to_le_bytes());
                }
                datum
            }
            elem if *elem == defs.bool_ty() => {
                let mut bytes = Vec::with_capacity(items.len());
                for item in items {
                    let Expr::Name { name, .. } = item else {
                        unreachable!("checked")
                    };
                    let case = defs.case_of(defs.boolean, name).expect("a case");
                    bytes.push(case as u8);
                }
                form::Datum::from(bytes)
            }
            _ => unreachable!("checked"),
        };
        let at = self.datum(datum);
        let address = out.constant(form::Constant::Data(at), form::Type::Address);
        (ty, vec![address, count])
    }
}

/// Whether the expression is an index, or a field, or the `size`, of a part of
/// one, so that only the scalars it reads need be read.
pub(super) fn indexed(e: &Expr) -> bool {
    match e {
        Expr::Index { .. } => true,
        Expr::Field { of, .. } => indexed(of),
        _ => false,
    }
}
