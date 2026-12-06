//! Lowers `for i { e }` and `for i, j { e }` as they are built first, with no
//! pass: one loop over the place of each element, from 0 to the number of
//! elements, that writes what the block gives on each round to the element
//! at the place, in bytes of the function's frame, which are read as the array
//! once the loop ends. The elements of a matrix are row after row, so each
//! index is worked out from the place, the last the one that changes first.
//! No memory is asked for.

use super::functions_calls_and_lambdas::used_names;
use super::*;
use crate::parser::{Expr, For, Stmt};
use crate::target::spirv::{
    BufferBinding, DEFAULT_LOCAL_SIZE, ElementType, KernelSpec, ReductionKind,
};

impl<'a> Lowering<'a> {
    pub(super) fn for_expr(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        f: &'a For,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let (element, size) = ty.elements().expect("checked");
        // An array of no elements is made by no round.
        if size == 0 {
            return (ty.clone(), Vec::new());
        }
        if self.in_device > 0
            && self.gpu_kernels.is_some()
            && self.skip_for_addr != Some(addr(expr))
            && let Some(spec) = self.extract_for_kernel(out, &ty, f, ReductionKind::None, env)
            && let Some(kernels) = self.gpu_kernels.as_mut()
        {
            kernels.push(spec);
        }
        let sizes = match &ty {
            Ty::Matrix(_, sizes) => sizes.clone(),
            _ => vec![size],
        };
        let indices: Vec<(&str, u64)> = (f.indices.iter())
            .zip(sizes)
            .map(|((name, _), n)| (name.as_str(), n))
            .collect();
        let kinds = self.scalars(element);
        let (places, stride) = form::element(&kinds);
        let frame = out.emit(
            form::Op::Frame {
                bytes: size * stride,
            },
            vec![form::Type::Address],
        )[0];
        let home = Home {
            frame,
            scalars: kinds.into_iter().zip(places).collect(),
            stride,
            size,
        };
        self.round(out, &f.round, Some((&home, element, &indices)), env);
        (ty.clone(), out.load_array(&home))
    }

    /// Defines each index of a `for` on the round whose counter is the place
    /// `counter`, of the type `t`: the index of the last axis is what is left
    /// of the place over its size, and each one before it is what is left
    /// over its own size of the place divided by the sizes after it.
    pub(super) fn define_indices(
        &mut self,
        out: &mut Out<'a>,
        indices: &[(&str, u64)],
        (counter, t): (form::Value, Int),
    ) {
        let bits = bits_of(t);
        let mut after = 1;
        let mut defined = Vec::new();
        for (k, &(name, size)) in indices.iter().enumerate().rev() {
            let mut at = counter;
            if after > 1 {
                let by = out.int(bits, i128::from(after));
                at = out.binary(form::Binary::DivU, at, by);
            }
            if k > 0 {
                let by = out.int(bits, i128::from(size));
                at = out.binary(form::Binary::RemU, at, by);
            }
            after *= size;
            let index = Ty::Int(Int::between(0, i128::from(size) - 1).expect("a size"));
            let at = self.held_as(out, &Ty::Int(t), &index, vec![at]);
            defined.push((name, index, at));
        }
        for (name, index, at) in defined.into_iter().rev() {
            out.define(name, index, at);
        }
    }

    /// Writes what the block of the `loop` of a `for` gave on a round, of the
    /// type its last expression has, to the element of the array at the
    /// counter, held as an element is.
    pub(super) fn keep_round(
        &mut self,
        out: &mut Out<'a>,
        l: &'a Loop,
        (home, element): (&Home, &Ty),
        counter: form::Value,
        gives: Vec<form::Value>,
        env: &[Ty],
    ) {
        let Some(Stmt::Expr(last)) = l.body.last() else {
            return;
        };
        let given = self.typed.type_of(last, env);
        let held = self.held_as(out, &given, element, gives);
        let place = out.resize(false, counter, form::Bits::B64);
        let width = out.int(form::Bits::B64, i128::from(home.stride));
        let offset = out.binary(form::Binary::Mul, place, width);
        let address = out.binary(form::Binary::Add, home.frame, offset);
        for (value, (ty, at)) in held.into_iter().zip(&home.scalars) {
            let address = out.moved(address, *at);
            out.emit(
                form::Op::Store {
                    ty: *ty,
                    address,
                    value,
                },
                Vec::new(),
            );
        }
    }

    /// Lowers `sum(a)` or `mean(a)` over a float array or matrix.
    pub(super) fn reduction_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let kind = if call.callee == "mean" {
            ReductionKind::Mean
        } else {
            ReductionKind::Sum
        };
        let mut prev_skip = None;
        if self.in_device > 0 && self.gpu_kernels.is_some() {
            let arg_expr = &call.args[0].value;
            let arg_ty = self.typed.type_of(arg_expr, env);
            if let Expr::For(f) = arg_expr {
                if let Some(spec) = self.extract_for_kernel(out, &arg_ty, f, kind, env)
                    && let Some(kernels) = self.gpu_kernels.as_mut()
                {
                    kernels.push(spec);
                    prev_skip = self.skip_for_addr.replace(addr(arg_expr));
                }
            } else if let Some(spec) = self.extract_direct_reduction_kernel(&arg_ty, kind)
                && let Some(kernels) = self.gpu_kernels.as_mut()
            {
                kernels.push(spec);
            }
        }
        let (arg_ty, vals) = self.expr(out, &call.args[0].value, env);
        if self.skip_for_addr == Some(addr(&call.args[0].value)) {
            self.skip_for_addr = prev_skip;
        }
        let (elem_ty, total) = arg_ty.elements().expect("checked");
        let Ty::Float(size) = *elem_ty else {
            unreachable!("checked")
        };
        let fbits = float_bits(size);
        let fty = form::Type::Float(fbits);
        let mut acc = match vals.first() {
            Some(&first) => first,
            None => match fbits {
                form::FloatBits::F32 => {
                    out.constant(form::Constant::Float(0.0f32.to_bits() as u64), fty)
                }
                form::FloatBits::F64 => out.constant(form::Constant::Float(0.0f64.to_bits()), fty),
            },
        };
        for &v in vals.iter().skip(1) {
            acc = out.float_binary(form::FloatBinary::Add, acc, v);
        }
        if call.callee == "mean" {
            let denom = match fbits {
                form::FloatBits::F32 => {
                    out.constant(form::Constant::Float((total as f32).to_bits() as u64), fty)
                }
                form::FloatBits::F64 => {
                    out.constant(form::Constant::Float((total as f64).to_bits()), fty)
                }
            };
            acc = out.float_binary(form::FloatBinary::Div, acc, denom);
        }
        (elem_ty.clone(), vec![acc])
    }

    /// Extracts a standalone GPU compute [`KernelSpec`] for `for` comprehension `f`.
    fn extract_for_kernel(
        &mut self,
        out: &Out<'a>,
        ty: &Ty,
        f: &'a For,
        reduction: ReductionKind,
        env: &[Ty],
    ) -> Option<KernelSpec> {
        let (element, total) = ty.elements()?;
        if total == 0 {
            return None;
        }
        let out_et = element_type_of(element)?;
        let sizes = match ty {
            Ty::Matrix(_, sizes) => sizes.clone(),
            _ => vec![total],
        };
        let shape: Vec<u32> = sizes.iter().map(|&n| n as u32).collect();
        let indices: Vec<(&str, u64)> = f
            .indices
            .iter()
            .zip(&sizes)
            .map(|((name, _), &n)| (name.as_str(), n))
            .collect();

        // Find all free variable names referenced in the `for` body.
        let mut referenced: HashSet<String> = used_names(&f.round.body)
            .into_iter()
            .map(str::to_string)
            .collect();
        for &(idx_name, _) in &indices {
            referenced.remove(idx_name);
        }

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;

        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));

        // Bind captured outer arrays/matrices and scalars as storage buffer inputs.
        let mut inputs = Vec::new();
        let mut seen_names = HashSet::new();
        // Walk from innermost to outermost within the active frame to respect shadowing,
        // then keep deterministic order.
        let mut captured: Vec<&Bound<'a>> = Vec::new();
        for b in out.frames[out.at].iter().rev() {
            if referenced.contains(&b.name) && seen_names.insert(b.name.clone()) {
                captured.push(b);
            }
        }
        captured.reverse();

        for b in captured {
            if let Some((in_elem, in_size)) = b.ty.elements()
                && in_size > 0
                && let Some(in_et) = element_type_of(in_elem)
            {
                let in_shape = match &b.ty {
                    Ty::Matrix(_, s) => s.iter().map(|&n| n as u32).collect(),
                    _ => vec![in_size as u32],
                };
                let binding = inputs.len() as u32;
                inputs.push(BufferBinding {
                    binding,
                    name: b.name.clone(),
                    element: in_et,
                    len: in_size as u32,
                    shape: in_shape,
                    writable: false,
                });
                let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
                let home = Home {
                    frame: buf_addr,
                    scalars: vec![(in_et.scalar_type(), 0)],
                    stride: u64::from(in_et.byte_stride()),
                    size: in_size,
                };
                kout.names_mut().push(Bound {
                    name: b.name.clone(),
                    ty: b.ty.clone(),
                    values: Vec::new(),
                    func: None,
                    home: Some(home),
                    comptime: None,
                });
            } else {
                // Captured variable has a type not supported as a GPU storage buffer
                // (e.g., `bool`, `u64`, struct, or closure); skip kernel extraction cleanly.
                let in_et = element_type_of(&b.ty)?;
                let binding = inputs.len() as u32;
                inputs.push(BufferBinding {
                    binding,
                    name: b.name.clone(),
                    element: in_et,
                    len: 1,
                    shape: vec![1],
                    writable: false,
                });
                let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
                let mut val = kout.emit(
                    form::Op::Load {
                        ty: in_et.scalar_type(),
                        address: buf_addr,
                    },
                    vec![in_et.scalar_type()],
                )[0];
                if let Ty::Int(int_ty) = b.ty {
                    let b_bits = bits_of(int_ty);
                    if b_bits.count() < 32 {
                        val = kout.emit(form::Op::Narrow(val), vec![form::Type::Int(b_bits)])[0];
                    }
                }
                kout.names_mut().push(Bound {
                    name: b.name.clone(),
                    ty: b.ty.clone(),
                    values: vec![val],
                    func: None,
                    home: None,
                    comptime: None,
                });
            }
        }

        // Define the `for` loop indices from the linear invocation ID.
        self.define_indices(&mut kout, &indices, (gid, Int::U32));

        // Temporarily pause nested kernel recording while lowering this kernel's body.
        let saved_kernels = self.gpu_kernels.take();
        let Some(Stmt::Expr(last_expr)) = f.round.body.last() else {
            self.gpu_kernels = saved_kernels;
            return None;
        };
        let gives = self.block(&mut kout, &f.round.body, env);
        let given = self.typed.type_of(last_expr, env);
        let held = self.held_as(&mut kout, &given, element, gives);
        self.gpu_kernels = saved_kernels;

        if held.len() != 1 {
            return None;
        }
        kout.blocks[kout.current].end = form::End::Return(held);

        let out_binding = inputs.len() as u32;
        let (out_len, out_shape) = match reduction {
            ReductionKind::None => (total as u32, shape.clone()),
            ReductionKind::Sum | ReductionKind::Mean => (1, vec![1]),
        };
        let output = BufferBinding {
            binding: out_binding,
            name: "out".to_string(),
            element: out_et,
            len: out_len,
            shape: out_shape,
            writable: true,
        };
        let kind_tag = match reduction {
            ReductionKind::None => "for",
            ReductionKind::Sum => "sum",
            ReductionKind::Mean => "mean",
        };
        let kernel_index = self.gpu_kernels.as_ref().map_or(0, Vec::len);
        let name = format!("gpu_{kind_tag}_{kernel_index}");

        let body_fn = form::Function {
            types: kout.types,
            results: vec![out_et.scalar_type()],
            blocks: kout.blocks,
            cold: false,
            name: name.clone(),
        };

        Some(KernelSpec {
            name,
            shape,
            total_elements: total as u32,
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs,
            output,
            reduction,
            body: body_fn,
        })
    }

    /// Extracts a reduction [`KernelSpec`] for `sum(xs)` or `mean(xs)` over an
    /// existing array or matrix expression.
    fn extract_direct_reduction_kernel(
        &self,
        arg_ty: &Ty,
        reduction: ReductionKind,
    ) -> Option<KernelSpec> {
        let (element, total) = arg_ty.elements()?;
        if total == 0 {
            return None;
        }
        let et = element_type_of(element)?;
        let shape = match arg_ty {
            Ty::Matrix(_, sizes) => sizes.iter().map(|&n| n as u32).collect(),
            _ => vec![total as u32],
        };

        let mut kout = Out::new();
        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));
        let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
        let stride = kout.int(form::Bits::B32, i128::from(et.byte_stride()));
        let offset = kout.binary(form::Binary::Mul, gid, stride);
        let elem_addr = kout.binary(form::Binary::Add, buf_addr, offset);
        let loaded = kout.emit(
            form::Op::Load {
                ty: et.scalar_type(),
                address: elem_addr,
            },
            vec![et.scalar_type()],
        )[0];
        kout.blocks[0].end = form::End::Return(vec![loaded]);

        let kind_tag = match reduction {
            ReductionKind::Sum => "sum",
            ReductionKind::Mean => "mean",
            ReductionKind::None => "for",
        };
        let kernel_index = self.gpu_kernels.as_ref().map_or(0, Vec::len);
        let name = format!("gpu_{kind_tag}_{kernel_index}");

        let body_fn = form::Function {
            types: kout.types,
            results: vec![et.scalar_type()],
            blocks: kout.blocks,
            cold: false,
            name: name.clone(),
        };

        Some(KernelSpec {
            name,
            shape: shape.clone(),
            total_elements: total as u32,
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs: vec![BufferBinding {
                binding: 0,
                name: "in0".to_string(),
                element: et,
                len: total as u32,
                shape,
                writable: false,
            }],
            output: BufferBinding {
                binding: 1,
                name: "out".to_string(),
                element: et,
                len: 1,
                shape: vec![1],
                writable: true,
            },
            reduction,
            body: body_fn,
        })
    }
}

fn add_kernel_param(out: &mut Out<'_>, ty: form::Type) -> form::Value {
    let val = form::Value(out.types.len());
    out.types.push(ty);
    out.blocks[0].params.push(val);
    val
}

fn element_type_of(ty: &Ty) -> Option<ElementType> {
    match ty {
        Ty::Float(size) => match float_bits(*size) {
            form::FloatBits::F32 => Some(ElementType::F32),
            form::FloatBits::F64 => Some(ElementType::F64),
        },
        Ty::Int(int_ty) if bits_of(*int_ty).count() <= 32 => {
            if int_ty.signed() {
                Some(ElementType::I32)
            } else {
                Some(ElementType::U32)
            }
        }
        _ => None,
    }
}
