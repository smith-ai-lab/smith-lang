//! Lowers `for i { e }` and `for i, j { e }` as they are built first, with no
//! pass: one loop over the place of each element, from 0 to the number of
//! elements, that writes what the block gives on each round to the element
//! at the place, in bytes of the function's frame, which are read as the array
//! once the loop ends. The elements of a matrix are row after row, so each
//! index is worked out from the place, the last the one that changes first.
//! No memory is asked for.

use super::functions_calls_and_lambdas::used_names;
use super::*;
use crate::parser::{ArithOp, Expr, For, Stmt};
use crate::scalar::runtime::Runtime;
use crate::target::gpu_runtime::{BINDING_INLINE, BINDING_RESIDENT, OUT_INLINE, OUT_RESIDENT};
use crate::target::spirv::{
    BufferBinding, DEFAULT_LOCAL_SIZE, ElementType, GEMM_TILE, GemmSpec, KernelSpec, ReductionKind,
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
        let extracted_spec = if self.in_device > 0
            && !self.in_comptime
            && !self.in_gpu_kernel
            && self.skip_for_addr != Some(addr(expr))
        {
            match self.extract_for_kernel(out, &ty, f, ReductionKind::None, env) {
                Ok(spec) => Some(spec),
                Err(reason) => {
                    self.errors.push(Error::new(
                        expr.pos(),
                        format!("cannot compile `for` comprehension to GPU kernel: {reason}"),
                    ));
                    None
                }
            }
        } else {
            None
        };
        if let Some(ref spec) = extracted_spec
            && let Some(kernels) = self.gpu_kernels.as_mut()
        {
            kernels.push((spec.clone(), expr.pos()));
        }
        let sizes = match &ty {
            Ty::Matrix(_, sizes) => sizes.clone(),
            _ => vec![size],
        };
        let indices: Vec<(&str, u64)> = (f.indices.iter())
            .zip(sizes)
            .map(|((name, _), n)| (name.as_str(), n))
            .collect();
        let boxed = self.is_boxed_array(&ty);
        let home = if boxed {
            let (frame, scalars, stride) = self.alloc_boxed_array(out, element, size);
            Home {
                frame,
                scalars,
                stride,
                size,
            }
        } else {
            let kinds = self.scalars(element);
            let (places, stride) = form::element(&kinds);
            let frame = out.emit(
                form::Op::Frame {
                    bytes: size * stride,
                },
                vec![form::Type::Address],
            )[0];
            Home {
                frame,
                scalars: kinds.into_iter().zip(places).collect(),
                stride,
                size,
            }
        };
        if let Some(ref spec) = extracted_spec {
            let bindings_res = self.build_gpu_bindings(out, spec);
            let (bindings_ptr, binding_count) = match bindings_res {
                Ok(b) => b,
                Err(reason) => {
                    self.errors.push(Error::new(
                        expr.pos(),
                        format!("cannot bind GPU kernel inputs: {reason}"),
                    ));
                    self.lower_for_cpu(out, f, &home, element, &indices, boxed, env);
                    return (
                        ty.clone(),
                        if boxed {
                            vec![home.frame]
                        } else {
                            out.load_array(&home)
                        },
                    );
                }
            };
            let (kernel_id, datum_idx) = self.embed_gpu_kernel_blob(spec, expr.pos());
            let is_resident = self.resident_for_addr == Some(addr(expr));
            let out_mode = if is_resident {
                OUT_RESIDENT
            } else {
                OUT_INLINE
            };
            let elem_stride = u64::from(spec.output.element.byte_stride());
            let out_bytes = u64::from(spec.output.len) * elem_stride;
            let needs_narrow = !is_resident && home.stride != elem_stride;
            let recv_frame = if needs_narrow {
                if boxed {
                    let bytes = out.int(form::Bits::B64, i128::from(out_bytes.max(8)));
                    out.emit(
                        form::Op::System {
                            call: form::System::Allocate,
                            args: vec![bytes],
                        },
                        vec![form::Type::Address],
                    )[0]
                } else {
                    out.emit(
                        form::Op::Frame {
                            bytes: out_bytes.max(8),
                        },
                        vec![form::Type::Address],
                    )[0]
                }
            } else {
                home.frame
            };
            let kid = out.int(form::Bits::B32, i128::from(kernel_id));
            let blob_addr = out.constant(form::Constant::Data(datum_idx), form::Type::Address);
            let bcount = out.int(form::Bits::B64, i128::from(binding_count));
            let omode = out.int(form::Bits::B32, i128::from(out_mode));
            let obytes = out.int(form::Bits::B64, i128::from(out_bytes));
            let res = self.call_runtime(
                out,
                Runtime::GpuDispatch,
                vec![
                    kid,
                    blob_addr,
                    bindings_ptr,
                    bcount,
                    omode,
                    recv_frame,
                    obytes,
                ],
                vec![
                    form::Type::Int(form::Bits::B8),
                    form::Type::Int(form::Bits::B64),
                ],
            );
            let ok = res[0];
            let out_handle = res[1];
            let cpu_blk = out.new_block();
            let done_blk = out.new_block();

            if is_resident {
                let gpu_blk = out.new_block();
                let done_params = if boxed {
                    vec![out.fresh(form::Type::Address)]
                } else {
                    let mut params = Vec::with_capacity((size as usize) * home.scalars.len());
                    for _ in 0..size {
                        for &(sty, _) in &home.scalars {
                            params.push(out.fresh(sty));
                        }
                    }
                    params
                };
                out.blocks[done_blk].params = done_params.clone();
                out.switch_to(ok, vec![cpu_blk, gpu_blk]);

                out.current = gpu_blk;
                let gpu_args = if boxed {
                    let zero_vals: Vec<form::Value> = home
                        .scalars
                        .iter()
                        .map(|&(sty, _)| match sty {
                            form::Type::Int(bits) => out.int(bits, 0),
                            form::Type::Float(bits) => out.float(bits, 0),
                            form::Type::Address => out.constant(form::Constant::Null, sty),
                            form::Type::Vector(_) => unreachable!("scalar element"),
                        })
                        .collect();
                    let start_z = out.int(form::Bits::B64, 0);
                    let limit_z = out.int(form::Bits::B64, i128::from(size));
                    let z_head = out.new_block();
                    let z_idx = out.fresh(form::Type::Int(form::Bits::B64));
                    out.blocks[z_head].params = vec![z_idx];
                    out.blocks[out.current].end = form::End::Jump(form::Jump {
                        block: z_head,
                        args: vec![start_z],
                    });
                    out.current = z_head;
                    let z_cond = out.compare(form::Compare::LessU, z_idx, limit_z);
                    let z_body = out.new_block();
                    let z_done = out.new_block();
                    out.blocks[z_head].end = form::End::Switch {
                        on: z_cond,
                        jumps: vec![
                            form::Jump {
                                block: z_done,
                                args: Vec::new(),
                            },
                            form::Jump {
                                block: z_body,
                                args: Vec::new(),
                            },
                        ],
                    };
                    out.current = z_body;
                    let stride_v = out.int(form::Bits::B64, i128::from(home.stride));
                    let off = out.binary(form::Binary::Mul, z_idx, stride_v);
                    let base = out.binary(form::Binary::Add, home.frame, off);
                    for (&zv, &(sty, place)) in zero_vals.iter().zip(&home.scalars) {
                        let to = out.moved(base, place);
                        out.emit(
                            form::Op::Store {
                                ty: sty,
                                address: to,
                                value: zv,
                            },
                            Vec::new(),
                        );
                    }
                    let one = out.int(form::Bits::B64, 1);
                    let next_z = out.binary(form::Binary::Add, z_idx, one);
                    out.blocks[out.current].end = form::End::Jump(form::Jump {
                        block: z_head,
                        args: vec![next_z],
                    });
                    out.current = z_done;
                    vec![home.frame]
                } else {
                    let mut gpu_zeros = Vec::with_capacity(done_params.len());
                    for _ in 0..size {
                        for &(sty, _) in &home.scalars {
                            let z = match sty {
                                form::Type::Int(bits) => out.int(bits, 0),
                                form::Type::Float(bits) => out.float(bits, 0),
                                form::Type::Address => out.constant(form::Constant::Null, sty),
                                form::Type::Vector(_) => unreachable!("scalar element"),
                            };
                            gpu_zeros.push(z);
                        }
                    }
                    gpu_zeros
                };
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: gpu_args,
                });

                out.current = cpu_blk;
                let saved_in_device = self.in_device;
                let saved_in_f16 = self.in_f16_device;
                let saved_kernels = self.gpu_kernels.take();
                self.in_device = 0;
                self.in_f16_device = 0;
                self.lower_for_cpu(out, f, &home, element, &indices, boxed, env);
                self.in_device = saved_in_device;
                self.in_f16_device = saved_in_f16;
                self.gpu_kernels = saved_kernels;
                let cpu_vals = if boxed {
                    vec![home.frame]
                } else {
                    out.load_array(&home)
                };
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: cpu_vals,
                });

                out.current = done_blk;
                self.last_gpu_handle = Some(out_handle);
                self.gpu_run_temp_handles.push(out_handle);
                return (ty.clone(), done_params);
            }

            if needs_narrow {
                let gpu_blk = out.new_block();
                out.switch_to(ok, vec![cpu_blk, gpu_blk]);

                out.current = gpu_blk;
                let want_ty = spec.output.element.scalar_type();
                if let Some(&(dst_ty, dst_place)) = home.scalars.first() {
                    if spec.output.element == ElementType::F16
                        && dst_ty == form::Type::Float(form::FloatBits::F32)
                    {
                        self.copy_f16_to_f32_loop(
                            out,
                            recv_frame,
                            home.frame,
                            size,
                            home.stride,
                            dst_place,
                        );
                    } else if boxed {
                        Self::copy_gpu_narrow_loop(
                            out,
                            recv_frame,
                            home.frame,
                            size,
                            elem_stride,
                            want_ty,
                            dst_ty,
                            home.stride,
                            dst_place,
                        );
                    } else {
                        for k in 0..size {
                            let src_addr = out.moved(recv_frame, k * elem_stride);
                            let mut loaded = out.emit(
                                form::Op::Load {
                                    ty: want_ty,
                                    address: src_addr,
                                },
                                vec![want_ty],
                            )[0];
                            if dst_ty != want_ty {
                                loaded = out.emit(form::Op::Narrow(loaded), vec![dst_ty])[0];
                            }
                            let dst_addr = out.moved(home.frame, k * home.stride + dst_place);
                            out.emit(
                                form::Op::Store {
                                    ty: dst_ty,
                                    address: dst_addr,
                                    value: loaded,
                                },
                                Vec::new(),
                            );
                        }
                    }
                }
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: Vec::new(),
                });
            } else {
                out.switch_to(ok, vec![cpu_blk, done_blk]);
            }

            out.current = cpu_blk;
            let saved_in_device = self.in_device;
            let saved_in_f16 = self.in_f16_device;
            let saved_kernels = self.gpu_kernels.take();
            self.in_device = 0;
            self.in_f16_device = 0;
            self.lower_for_cpu(out, f, &home, element, &indices, boxed, env);
            self.in_device = saved_in_device;
            self.in_f16_device = saved_in_f16;
            self.gpu_kernels = saved_kernels;
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: Vec::new(),
            });
            out.current = done_blk;
            return (
                ty.clone(),
                if boxed {
                    vec![home.frame]
                } else {
                    out.load_array(&home)
                },
            );
        }
        self.lower_for_cpu(out, f, &home, element, &indices, boxed, env);
        (
            ty.clone(),
            if boxed {
                vec![home.frame]
            } else {
                out.load_array(&home)
            },
        )
    }

    /// Lowers a `for` comprehension on CPU, recognizing:
    /// 1. 2D and 3D batched float (`f32` and `f64`) GEMM contractions
    ///    (`for i, j { sum(for k { a[i, k] * b[k, j] }) }` and batched
    ///    `for b, i, j { sum(for k { ... }) }`, including transposed `a_trans`
    ///    and `b_trans` and broadcast 2D operands) into cache-tiled
    ///    `<gemm_f32_rows>` / `<gemm_f64_rows>` (lowered directly to AVX2+FMA
    ///    on x86-64 and NEON+FMLA on arm64, and dispatched across worker
    ///    threads via `System::ParallelFor` for large workloads).
    /// 2. 1D/2D `f32` elementwise `for` comprehensions into flat stride-4 loops
    ///    (vectorized to 4-wide SIMD by `scalar::unroll`, and partitioned across
    ///    worker threads via `System::ParallelFor` for large tensors).
    #[allow(clippy::too_many_arguments)]
    fn lower_for_cpu(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        home: &Home,
        element: &Ty,
        indices: &[(&str, u64)],
        boxed: bool,
        env: &[Ty],
    ) {
        if self.try_lower_cpu_gemm(out, f, home, element, indices, boxed, env) {
            return;
        }
        if self.try_lower_cpu_elementwise_f32(out, f, home, element, indices, env) {
            return;
        }
        self.round(out, &f.round, Some((home, element, indices)), env);
    }

    #[allow(clippy::too_many_arguments)]
    fn try_lower_cpu_gemm(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        home: &Home,
        element: &Ty,
        indices: &[(&str, u64)],
        _boxed: bool,
        env: &[Ty],
    ) -> bool {
        let Ty::Float(fsize) = *element else {
            return false;
        };
        let fbits = float_bits(fsize);
        let elem_bytes: u64 = match fbits {
            form::FloatBits::F32 => 4,
            form::FloatBits::F64 => 8,
        };
        if home.stride != elem_bytes {
            return false;
        }
        let (batch_info, i_name, m, j_name, n) = match *indices {
            [(i_name, m), (j_name, n)] => (None, i_name, m, j_name, n),
            [(b_name, batch), (i_name, m), (j_name, n)] => {
                if batch == 0 || b_name == i_name || b_name == j_name {
                    return false;
                }
                (Some((b_name, batch)), i_name, m, j_name, n)
            }
            _ => return false,
        };
        if m == 0 || n == 0 || i_name == j_name || f.round.body.len() != 1 {
            return false;
        }
        let Stmt::Expr(Expr::Call(sum_call)) = &f.round.body[0] else {
            return false;
        };
        if sum_call.callee != "sum"
            || !crate::check::for_arrays::is_reduction_call(self.typed.defs, sum_call)
        {
            return false;
        }
        let arg_expr = &sum_call.args[0].value;
        let Expr::For(inner_f) = arg_expr else {
            return false;
        };
        if inner_f.indices.len() != 1 || inner_f.round.body.len() != 1 {
            return false;
        }
        let k_name = inner_f.indices[0].0.as_str();
        if k_name == i_name
            || k_name == j_name
            || batch_info.is_some_and(|(b_name, _)| k_name == b_name)
        {
            return false;
        }
        let Some((_, k)) = self.typed.type_of(arg_expr, env).elements() else {
            return false;
        };
        if k == 0 {
            return false;
        }
        let Stmt::Expr(Expr::Arith {
            op: ArithOp::Mul,
            left,
            right,
            ..
        }) = &inner_f.round.body[0]
        else {
            return false;
        };

        let lookup_mat = |name: &str, want_shape: &[u64]| -> Option<form::Value> {
            if out.gpu_handles.contains_key(name) {
                return None;
            }
            let at = out.find(name)?;
            let bound = &out.names()[at];
            let Ty::Matrix(of, shape) = &bound.ty else {
                return None;
            };
            if of[0] != *element || shape.as_slice() != want_shape {
                return None;
            }
            if let Some(ref h) = bound.home {
                Some(h.frame)
            } else if self.is_boxed_array(&bound.ty) && bound.values.len() == 1 {
                Some(bound.values[0])
            } else {
                None
            }
        };

        // Returns (ptr, transposed, batch_stride_bytes)
        let match_a = |expr: &Expr| -> Option<(form::Value, bool, u64)> {
            let (name, idxs) = Self::extract_indexed_names(expr)?;
            match (batch_info, idxs.as_slice()) {
                (None, [x0, x1]) if *x0 == i_name && *x1 == k_name => {
                    Some((lookup_mat(&name, &[m, k])?, false, 0))
                }
                (None, [x0, x1]) if *x0 == k_name && *x1 == i_name => {
                    Some((lookup_mat(&name, &[k, m])?, true, 0))
                }
                (Some((b_name, batch)), [xb, x0, x1])
                    if *xb == b_name && *x0 == i_name && *x1 == k_name =>
                {
                    Some((
                        lookup_mat(&name, &[batch, m, k])?,
                        false,
                        m * k * elem_bytes,
                    ))
                }
                (Some((b_name, batch)), [xb, x0, x1])
                    if *xb == b_name && *x0 == k_name && *x1 == i_name =>
                {
                    Some((lookup_mat(&name, &[batch, k, m])?, true, k * m * elem_bytes))
                }
                (Some(_), [x0, x1]) if *x0 == i_name && *x1 == k_name => {
                    Some((lookup_mat(&name, &[m, k])?, false, 0))
                }
                (Some(_), [x0, x1]) if *x0 == k_name && *x1 == i_name => {
                    Some((lookup_mat(&name, &[k, m])?, true, 0))
                }
                _ => None,
            }
        };

        // Returns (ptr, transposed, batch_stride_bytes)
        let match_b = |expr: &Expr| -> Option<(form::Value, bool, u64)> {
            let (name, idxs) = Self::extract_indexed_names(expr)?;
            match (batch_info, idxs.as_slice()) {
                (None, [x0, x1]) if *x0 == k_name && *x1 == j_name => {
                    Some((lookup_mat(&name, &[k, n])?, false, 0))
                }
                (None, [x0, x1]) if *x0 == j_name && *x1 == k_name => {
                    Some((lookup_mat(&name, &[n, k])?, true, 0))
                }
                (Some((b_name, batch)), [xb, x0, x1])
                    if *xb == b_name && *x0 == k_name && *x1 == j_name =>
                {
                    Some((
                        lookup_mat(&name, &[batch, k, n])?,
                        false,
                        k * n * elem_bytes,
                    ))
                }
                (Some((b_name, batch)), [xb, x0, x1])
                    if *xb == b_name && *x0 == j_name && *x1 == k_name =>
                {
                    Some((lookup_mat(&name, &[batch, n, k])?, true, n * k * elem_bytes))
                }
                (Some(_), [x0, x1]) if *x0 == k_name && *x1 == j_name => {
                    Some((lookup_mat(&name, &[k, n])?, false, 0))
                }
                (Some(_), [x0, x1]) if *x0 == j_name && *x1 == k_name => {
                    Some((lookup_mat(&name, &[n, k])?, true, 0))
                }
                _ => None,
            }
        };

        let ((a_ptr, a_trans, a_bstride), (b_ptr, b_trans, b_bstride)) =
            if let (Some(a), Some(b)) = (match_a(left), match_b(right)) {
                (a, b)
            } else if let (Some(a), Some(b)) = (match_a(right), match_b(left)) {
                (a, b)
            } else {
                return false;
            };

        let c_ptr = home.frame;
        let gemm_fn = self.place(Body::Runtime(match fbits {
            form::FloatBits::F32 => Runtime::GemmF32Rows,
            form::FloatBits::F64 => Runtime::GemmF64Rows,
        }));
        let m_val = out.int(form::Bits::B64, i128::from(m));
        let n_val = out.int(form::Bits::B64, i128::from(n));
        let k_val = out.int(form::Bits::B64, i128::from(k));
        let at_val = out.int(form::Bits::B64, i128::from(u64::from(a_trans)));
        let bt_val = out.int(form::Bits::B64, i128::from(u64::from(b_trans)));
        let slice_work = m.saturating_mul(n).saturating_mul(k);

        let batch = batch_info.map_or(1, |(_, b)| b);
        if batch == 1 {
            // Pack 64-byte context: [c_ptr, a_ptr, b_ptr, m, n, k, a_trans, b_trans].
            let ctx = out.emit(form::Op::Frame { bytes: 64 }, vec![form::Type::Address])[0];
            let fields = [
                (0u64, form::Type::Address, c_ptr),
                (8, form::Type::Address, a_ptr),
                (16, form::Type::Address, b_ptr),
                (24, form::Type::Int(form::Bits::B64), m_val),
                (32, form::Type::Int(form::Bits::B64), n_val),
                (40, form::Type::Int(form::Bits::B64), k_val),
                (48, form::Type::Int(form::Bits::B64), at_val),
                (56, form::Type::Int(form::Bits::B64), bt_val),
            ];
            for (off, ty, val) in fields {
                let slot = out.moved(ctx, off);
                out.emit(
                    form::Op::Store {
                        ty,
                        address: slot,
                        value: val,
                    },
                    Vec::new(),
                );
            }
            if self.allow_boxed_arrays && !self.in_comptime && m >= 64 && slice_work >= 262_144 {
                let runner = self.place(Body::Runtime(Runtime::ParallelFor));
                out.emit(
                    form::Op::System {
                        call: form::System::ParallelFor {
                            worker: gemm_fn,
                            runner,
                        },
                        args: vec![m_val, ctx],
                    },
                    Vec::new(),
                );
            } else {
                let zero64 = out.int(form::Bits::B64, 0);
                out.emit(
                    form::Op::Call {
                        function: gemm_fn,
                        args: vec![zero64, m_val, ctx],
                    },
                    Vec::new(),
                );
            }
            return true;
        }

        // Batched 3D GEMM (batch > 1).
        let c_bstride = m * n * elem_bytes;
        let total_work = batch.saturating_mul(slice_work);
        if self.allow_boxed_arrays && !self.in_comptime && total_work >= 262_144 {
            // Pack 24-byte batch context: [c_ptr, a_ptr, b_ptr].
            let bctx = out.emit(form::Op::Frame { bytes: 24 }, vec![form::Type::Address])[0];
            for (off, val) in [(0u64, c_ptr), (8, a_ptr), (16, b_ptr)] {
                let slot = out.moved(bctx, off);
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Address,
                        address: slot,
                        value: val,
                    },
                    Vec::new(),
                );
            }
            let u64_ty = form::Type::Int(form::Bits::B64);
            let addr_ty = form::Type::Address;
            let mut wb = form::Builder::new();
            let wp = wb.params(&[u64_ty, u64_ty, addr_ty]);
            let (b_start, b_end, w_bctx) = (wp[0], wp[1], wp[2]);
            let wc_base = wb.load(addr_ty, w_bctx);
            let wa_off = wb.int(form::Bits::B64, 8);
            let wa_slot = wb.binary(form::Binary::Add, w_bctx, wa_off);
            let wa_base = wb.load(addr_ty, wa_slot);
            let wb_off = wb.int(form::Bits::B64, 16);
            let wb_slot = wb.binary(form::Binary::Add, w_bctx, wb_off);
            let wb_base = wb.load(addr_ty, wb_slot);

            let sub_ctx = wb.emit(form::Op::Frame { bytes: 64 }, &[addr_ty])[0];
            let wm = wb.int(form::Bits::B64, m);
            let wn = wb.int(form::Bits::B64, n);
            let wk = wb.int(form::Bits::B64, k);
            let wat = wb.int(form::Bits::B64, u64::from(a_trans));
            let wbt = wb.int(form::Bits::B64, u64::from(b_trans));
            for (off, val) in [(24u64, wm), (32, wn), (40, wk), (48, wat), (56, wbt)] {
                let o = wb.int(form::Bits::B64, off);
                let s = wb.binary(form::Binary::Add, sub_ctx, o);
                wb.store(s, val);
            }
            let w_cb = wb.int(form::Bits::B64, c_bstride);
            let w_ab = wb.int(form::Bits::B64, a_bstride);
            let w_bb = wb.int(form::Bits::B64, b_bstride);
            let zero64 = wb.int(form::Bits::B64, 0);
            let one64 = wb.int(form::Bits::B64, 1);
            let o8 = wb.int(form::Bits::B64, 8);
            let o16 = wb.int(form::Bits::B64, 16);
            let s_a = wb.binary(form::Binary::Add, sub_ctx, o8);
            let s_b = wb.binary(form::Binary::Add, sub_ctx, o16);

            let (head, hp) = wb.block(&[u64_ty]);
            let (body, _) = wb.block(&[]);
            let (done, _) = wb.block(&[]);
            wb.jump(head, vec![b_start]);

            wb.at(head);
            let bi = hp[0];
            let cond = wb.compare(form::Compare::LessU, bi, b_end);
            wb.switch(cond, vec![(done, vec![]), (body, vec![])]);

            wb.at(body);
            let c_off = wb.binary(form::Binary::Mul, bi, w_cb);
            let c_cur = wb.binary(form::Binary::Add, wc_base, c_off);
            let a_off = wb.binary(form::Binary::Mul, bi, w_ab);
            let a_cur = wb.binary(form::Binary::Add, wa_base, a_off);
            let b_off = wb.binary(form::Binary::Mul, bi, w_bb);
            let b_cur = wb.binary(form::Binary::Add, wb_base, b_off);
            wb.store(sub_ctx, c_cur);
            wb.store(s_a, a_cur);
            wb.store(s_b, b_cur);
            wb.emit(
                form::Op::Call {
                    function: gemm_fn,
                    args: vec![zero64, wm, sub_ctx],
                },
                &[],
            );
            let bi_next = wb.binary(form::Binary::Add, bi, one64);
            wb.jump(head, vec![bi_next]);

            wb.at(done);
            wb.ret(vec![]);

            let mut worker_fn = wb.finish(&[]);
            worker_fn.name = match fbits {
                form::FloatBits::F32 => "<gemm_f32_batch_worker>",
                form::FloatBits::F64 => "<gemm_f64_batch_worker>",
            }
            .to_string();
            let worker = self.place(Body::Prebuilt(worker_fn));
            let runner = self.place(Body::Runtime(Runtime::ParallelFor));
            let batch_val = out.int(form::Bits::B64, i128::from(batch));
            out.emit(
                form::Op::System {
                    call: form::System::ParallelFor { worker, runner },
                    args: vec![batch_val, bctx],
                },
                Vec::new(),
            );
            return true;
        }

        // Small batched GEMM: inline loop over 0..batch calling gemm_fn(0, m, ctx).
        let ctx = out.emit(form::Op::Frame { bytes: 64 }, vec![form::Type::Address])[0];
        for (off, val) in [
            (24u64, m_val),
            (32, n_val),
            (40, k_val),
            (48, at_val),
            (56, bt_val),
        ] {
            let slot = out.moved(ctx, off);
            out.emit(
                form::Op::Store {
                    ty: form::Type::Int(form::Bits::B64),
                    address: slot,
                    value: val,
                },
                Vec::new(),
            );
        }
        let zero64 = out.int(form::Bits::B64, 0);
        let one64 = out.int(form::Bits::B64, 1);
        let batch_lim = out.int(form::Bits::B64, i128::from(batch));
        let cb_val = out.int(form::Bits::B64, i128::from(c_bstride));
        let ab_val = out.int(form::Bits::B64, i128::from(a_bstride));
        let bb_val = out.int(form::Bits::B64, i128::from(b_bstride));

        let b_head = out.new_block();
        let b_var = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[b_head].params = vec![b_var];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: b_head,
            args: vec![zero64],
        });

        out.current = b_head;
        let b_cond = out.compare(form::Compare::LessU, b_var, batch_lim);
        let b_exit = out.new_block();
        let b_body = out.new_block();
        out.blocks[b_head].end = form::End::Switch {
            on: b_cond,
            jumps: vec![
                form::Jump {
                    block: b_exit,
                    args: Vec::new(),
                },
                form::Jump {
                    block: b_body,
                    args: Vec::new(),
                },
            ],
        };

        out.current = b_body;
        let c_off = out.binary(form::Binary::Mul, b_var, cb_val);
        let c_cur = out.binary(form::Binary::Add, c_ptr, c_off);
        let a_off = out.binary(form::Binary::Mul, b_var, ab_val);
        let a_cur = out.binary(form::Binary::Add, a_ptr, a_off);
        let b_off = out.binary(form::Binary::Mul, b_var, bb_val);
        let b_cur = out.binary(form::Binary::Add, b_ptr, b_off);
        for (off, val) in [(0u64, c_cur), (8, a_cur), (16, b_cur)] {
            let slot = out.moved(ctx, off);
            out.emit(
                form::Op::Store {
                    ty: form::Type::Address,
                    address: slot,
                    value: val,
                },
                Vec::new(),
            );
        }
        out.emit(
            form::Op::Call {
                function: gemm_fn,
                args: vec![zero64, m_val, ctx],
            },
            Vec::new(),
        );
        let b_next = out.binary(form::Binary::Add, b_var, one64);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: b_head,
            args: vec![b_next],
        });

        out.current = b_exit;
        true
    }

    /// Recognizes 1D and 2D pure elementwise `f32` `for` comprehensions
    /// (`for i { a[i] + b[i] }`, `for i, j { a[i, j] * k + b[i, j] }`, etc.)
    /// and lowers them to a flat stride-4 loop over `0..total` (avoiding 2D
    /// `DivU`/`RemU` index reconstruction so `scalar::unroll` vectorizes them
    /// to 4-wide SIMD). For large tensors (`total >= 4096`), dispatches the
    /// flat loop across worker threads via `System::ParallelFor`.
    fn try_lower_cpu_elementwise_f32(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        home: &Home,
        element: &Ty,
        indices: &[(&str, u64)],
        _env: &[Ty],
    ) -> bool {
        if *element != Ty::Float(Float::F32) || home.stride != 4 || home.size < 4 {
            return false;
        }
        if f.round.body.len() != 1 {
            return false;
        }
        let Stmt::Expr(root_expr) = &f.round.body[0] else {
            return false;
        };
        let want_shape: Vec<u64> = match indices {
            [(_, n)] => vec![*n],
            [(i_name, m), (j_name, n)] if i_name != j_name => vec![*m, *n],
            _ => return false,
        };
        let idx_names: Vec<&str> = indices.iter().map(|(name, _)| *name).collect();

        #[derive(Clone)]
        enum ElemF32 {
            Load(usize),
            Scalar(usize),
            Const(u32),
            Bin(form::FloatBinary, Box<ElemF32>, Box<ElemF32>),
        }

        let mut array_ptrs: Vec<form::Value> = Vec::new();
        let mut array_names: Vec<String> = Vec::new();
        let mut scalar_vals: Vec<form::Value> = Vec::new();
        let mut scalar_names: Vec<String> = Vec::new();
        let mut nodes = 0usize;

        #[allow(clippy::too_many_arguments)]
        fn parse_elem(
            this: &Lowering<'_>,
            out: &Out<'_>,
            expr: &Expr,
            idx_names: &[&str],
            want_shape: &[u64],
            array_ptrs: &mut Vec<form::Value>,
            array_names: &mut Vec<String>,
            scalar_vals: &mut Vec<form::Value>,
            scalar_names: &mut Vec<String>,
            nodes: &mut usize,
        ) -> Option<ElemF32> {
            *nodes += 1;
            if *nodes > 24 {
                return None;
            }
            match expr {
                Expr::Float { text, negative, .. } => {
                    let bits = Float::F32.bits_of(text, *negative)? as u32;
                    Some(ElemF32::Const(bits))
                }
                Expr::Name { name, .. } => {
                    if idx_names.contains(&name.as_str()) {
                        return None;
                    }
                    let at = out.find(name)?;
                    let bound = &out.names()[at];
                    if bound.ty != Ty::Float(Float::F32) || bound.values.len() != 1 {
                        return None;
                    }
                    if let Some(pos) = scalar_names.iter().position(|n| n == name) {
                        return Some(ElemF32::Scalar(pos));
                    }
                    let pos = scalar_vals.len();
                    scalar_names.push(name.clone());
                    scalar_vals.push(bound.values[0]);
                    Some(ElemF32::Scalar(pos))
                }
                Expr::Index { .. } => {
                    let (name, idxs) = Lowering::extract_indexed_names(expr)?;
                    if idxs.len() != idx_names.len()
                        || !idxs.iter().zip(idx_names).all(|(a, b)| a == b)
                    {
                        return None;
                    }
                    if out.gpu_handles.contains_key(&name) {
                        return None;
                    }
                    let at = out.find(&name)?;
                    let bound = &out.names()[at];
                    let matches_shape = match (&bound.ty, want_shape) {
                        (Ty::Array(of, n), [wn]) => of[0] == Ty::Float(Float::F32) && n == wn,
                        (Ty::Matrix(of, shape), [wm, wn]) => {
                            of[0] == Ty::Float(Float::F32) && shape.as_slice() == [*wm, *wn]
                        }
                        _ => false,
                    };
                    if !matches_shape {
                        return None;
                    }
                    let ptr = if let Some(ref h) = bound.home {
                        h.frame
                    } else if this.is_boxed_array(&bound.ty) && bound.values.len() == 1 {
                        bound.values[0]
                    } else {
                        return None;
                    };
                    if let Some(pos) = array_names.iter().position(|n| n == &name) {
                        return Some(ElemF32::Load(pos));
                    }
                    let pos = array_ptrs.len();
                    array_names.push(name);
                    array_ptrs.push(ptr);
                    Some(ElemF32::Load(pos))
                }
                Expr::Arith {
                    op, left, right, ..
                } => {
                    let fop = match op {
                        ArithOp::Add => form::FloatBinary::Add,
                        ArithOp::Sub => form::FloatBinary::Sub,
                        ArithOp::Mul => form::FloatBinary::Mul,
                        _ => return None,
                    };
                    let l = parse_elem(
                        this,
                        out,
                        left,
                        idx_names,
                        want_shape,
                        array_ptrs,
                        array_names,
                        scalar_vals,
                        scalar_names,
                        nodes,
                    )?;
                    let r = parse_elem(
                        this,
                        out,
                        right,
                        idx_names,
                        want_shape,
                        array_ptrs,
                        array_names,
                        scalar_vals,
                        scalar_names,
                        nodes,
                    )?;
                    Some(ElemF32::Bin(fop, Box::new(l), Box::new(r)))
                }
                _ => None,
            }
        }

        let Some(tree) = parse_elem(
            self,
            out,
            root_expr,
            &idx_names,
            &want_shape,
            &mut array_ptrs,
            &mut array_names,
            &mut scalar_vals,
            &mut scalar_names,
            &mut nodes,
        ) else {
            return false;
        };

        let fty = form::Type::Float(form::FloatBits::F32);

        // Parallel dispatch for large elementwise tensors (`total >= 4096`).
        if self.allow_boxed_arrays && !self.in_comptime && home.size >= 4096 {
            let n_arrays = array_ptrs.len();
            let n_scalars = scalar_vals.len();
            let ctx_bytes = ((1 + n_arrays) * 8 + n_scalars * 4).max(8) as u64;
            let ctx = out.emit(
                form::Op::Frame { bytes: ctx_bytes },
                vec![form::Type::Address],
            )[0];
            out.emit(
                form::Op::Store {
                    ty: form::Type::Address,
                    address: ctx,
                    value: home.frame,
                },
                Vec::new(),
            );
            for (k, &ptr) in array_ptrs.iter().enumerate() {
                let slot = out.moved(ctx, ((k + 1) * 8) as u64);
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Address,
                        address: slot,
                        value: ptr,
                    },
                    Vec::new(),
                );
            }
            let scalar_base = ((1 + n_arrays) * 8) as u64;
            for (k, &sv) in scalar_vals.iter().enumerate() {
                let slot = out.moved(ctx, scalar_base + (k * 4) as u64);
                out.emit(
                    form::Op::Store {
                        ty: fty,
                        address: slot,
                        value: sv,
                    },
                    Vec::new(),
                );
            }

            let mut wb = form::Builder::new();
            let wp = wb.params(&[
                form::Type::Int(form::Bits::B64),
                form::Type::Int(form::Bits::B64),
                form::Type::Address,
            ]);
            let (w_start, w_end, w_ctx) = (wp[0], wp[1], wp[2]);
            let dst_p = wb.load(form::Type::Address, w_ctx);
            let mut w_arrays = Vec::with_capacity(n_arrays);
            for k in 0..n_arrays {
                let off = wb.int(form::Bits::B64, ((k + 1) * 8) as u64);
                let slot = wb.binary(form::Binary::Add, w_ctx, off);
                w_arrays.push(wb.load(form::Type::Address, slot));
            }
            let mut w_scalars = Vec::with_capacity(n_scalars);
            for k in 0..n_scalars {
                let off = wb.int(form::Bits::B64, scalar_base + (k * 4) as u64);
                let slot = wb.binary(form::Binary::Add, w_ctx, off);
                w_scalars.push(wb.load(fty, slot));
            }
            let four64 = wb.int(form::Bits::B64, 4);
            let one64 = wb.int(form::Bits::B64, 1);

            let (head, head_p) = wb.block(&[form::Type::Int(form::Bits::B64)]);
            let (body, _) = wb.block(&[]);
            let (done, _) = wb.block(&[]);
            wb.jump(head, vec![w_start]);

            wb.at(head);
            let idx = head_p[0];
            let cond = wb.compare(form::Compare::LessU, idx, w_end);
            wb.switch(cond, vec![(done, vec![]), (body, vec![])]);

            wb.at(body);
            let byte_off = wb.binary(form::Binary::Mul, idx, four64);
            fn emit_builder(
                wb: &mut form::Builder,
                node: &ElemF32,
                byte_off: form::Value,
                arrays: &[form::Value],
                scalars: &[form::Value],
            ) -> form::Value {
                match node {
                    ElemF32::Load(k) => {
                        let a = wb.binary(form::Binary::Add, arrays[*k], byte_off);
                        wb.load(form::Type::Float(form::FloatBits::F32), a)
                    }
                    ElemF32::Scalar(k) => scalars[*k],
                    ElemF32::Const(bits) => wb.float(form::FloatBits::F32, u64::from(*bits)),
                    ElemF32::Bin(op, l, r) => {
                        let lv = emit_builder(wb, l, byte_off, arrays, scalars);
                        let rv = emit_builder(wb, r, byte_off, arrays, scalars);
                        wb.float_binary(*op, lv, rv)
                    }
                }
            }
            let val = emit_builder(&mut wb, &tree, byte_off, &w_arrays, &w_scalars);
            let dst_addr = wb.binary(form::Binary::Add, dst_p, byte_off);
            wb.store(dst_addr, val);
            let next_idx = wb.binary(form::Binary::Add, idx, one64);
            wb.jump(head, vec![next_idx]);

            wb.at(done);
            wb.ret(vec![]);

            let mut worker_fn = wb.finish(&[]);
            worker_fn.name = "<elem_f32_worker>".to_string();
            let worker = self.place(Body::Prebuilt(worker_fn));
            let runner = self.place(Body::Runtime(Runtime::ParallelFor));
            let total_v = out.int(form::Bits::B64, i128::from(home.size));
            out.emit(
                form::Op::System {
                    call: form::System::ParallelFor { worker, runner },
                    args: vec![total_v, ctx],
                },
                Vec::new(),
            );
            return true;
        }

        // Inline flat stride-4 loop (vectorized to 4-wide SIMD by `scalar::unroll`).
        let zero64 = out.int(form::Bits::B64, 0);
        let lim64 = out.int(form::Bits::B64, i128::from(home.size));
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![zero64],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, lim64);
        let body = out.new_block();
        let exit = out.new_block();
        out.blocks[head].end = form::End::Switch {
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
        let four64 = out.int(form::Bits::B64, 4);
        let byte_off = out.binary(form::Binary::Mul, idx, four64);
        fn emit_out(
            out: &mut Out<'_>,
            node: &ElemF32,
            byte_off: form::Value,
            arrays: &[form::Value],
            scalars: &[form::Value],
        ) -> form::Value {
            let fty = form::Type::Float(form::FloatBits::F32);
            match node {
                ElemF32::Load(k) => {
                    let a = out.binary(form::Binary::Add, arrays[*k], byte_off);
                    out.emit(
                        form::Op::Load {
                            ty: fty,
                            address: a,
                        },
                        vec![fty],
                    )[0]
                }
                ElemF32::Scalar(k) => scalars[*k],
                ElemF32::Const(bits) => out.constant(form::Constant::Float(u64::from(*bits)), fty),
                ElemF32::Bin(op, l, r) => {
                    let lv = emit_out(out, l, byte_off, arrays, scalars);
                    let rv = emit_out(out, r, byte_off, arrays, scalars);
                    out.float_binary(*op, lv, rv)
                }
            }
        }
        let val = emit_out(out, &tree, byte_off, &array_ptrs, &scalar_vals);
        let dst_addr = out.binary(form::Binary::Add, home.frame, byte_off);
        out.emit(
            form::Op::Store {
                ty: fty,
                address: dst_addr,
                value: val,
            },
            Vec::new(),
        );
        let one64 = out.int(form::Bits::B64, 1);
        let next_idx = out.binary(form::Binary::Add, idx, one64);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx],
        });
        out.current = exit;
        true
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
        if (self.in_gpu_kernel || self.in_device == 0)
            && let Some(res) = self.reduction_loop(out, &call.args[0].value, kind, env)
        {
            return res;
        }
        let mut prev_skip = None;
        let mut temp_red_bound: Option<(usize, Ty, Vec<form::Value>)> = None;
        let extracted_spec = if self.in_device > 0 && !self.in_comptime && !self.in_gpu_kernel {
            let arg_expr = &call.args[0].value;
            let arg_ty = self.typed.type_of(arg_expr, env);
            if let Expr::For(f) = arg_expr {
                match self.extract_for_kernel(out, &arg_ty, f, kind, env) {
                    Ok(spec) => {
                        prev_skip = self.skip_for_addr.replace(addr(arg_expr));
                        Some(spec)
                    }
                    Err(reason) => {
                        self.errors.push(Error::new(
                            call.pos,
                            format!(
                                "cannot compile `{}` reduction to GPU kernel: {reason}",
                                call.callee
                            ),
                        ));
                        None
                    }
                }
            } else {
                let direct_name = match arg_expr {
                    Expr::Name { name, .. } => name.as_str(),
                    _ => {
                        let saved_len = out.names().len();
                        let (eval_ty, eval_vals) = self.expr(out, arg_expr, env);
                        out.define("__gpu_red_in", eval_ty.clone(), eval_vals.clone());
                        temp_red_bound = Some((saved_len, eval_ty, eval_vals));
                        "__gpu_red_in"
                    }
                };
                match self.extract_direct_reduction_kernel(&arg_ty, kind, Some(direct_name)) {
                    Ok(spec) => Some(spec),
                    Err(reason) => {
                        self.errors.push(Error::new(
                            call.pos,
                            format!(
                                "cannot compile `{}` reduction to GPU kernel: {reason}",
                                call.callee
                            ),
                        ));
                        None
                    }
                }
            }
        } else {
            None
        };
        if let Some(ref spec) = extracted_spec
            && let Some(kernels) = self.gpu_kernels.as_mut()
        {
            kernels.push((spec.clone(), call.pos));
        }

        if let Some(ref spec) = extracted_spec {
            let bindings_res = self.build_gpu_bindings(out, spec);
            if let Some((saved_len, _, _)) = &temp_red_bound {
                out.names_mut().truncate(*saved_len);
            }
            let (bindings_ptr, binding_count) = match bindings_res {
                Ok(b) => b,
                Err(reason) => {
                    self.errors.push(Error::new(
                        call.pos,
                        format!("cannot bind GPU reduction inputs: {reason}"),
                    ));
                    if self.skip_for_addr == Some(addr(&call.args[0].value)) {
                        self.skip_for_addr = prev_skip;
                    }
                    let (arg_ty, _) = self.expr(out, &call.args[0].value, env);
                    let (elem_ty, _) = arg_ty.elements().expect("checked");
                    let zeros = self
                        .scalars(elem_ty)
                        .into_iter()
                        .map(|k| match k {
                            form::Type::Int(bits) => out.int(bits, 0),
                            form::Type::Float(bits) => out.float(bits, 0),
                            form::Type::Address => out.constant(form::Constant::Null, k),
                            form::Type::Vector(_) => out.int(form::Bits::B64, 0),
                        })
                        .collect();
                    return (elem_ty.clone(), zeros);
                }
            };
            let (kernel_id, datum_idx) = self.embed_gpu_kernel_blob(spec, call.pos);
            let out_bytes = u64::from(spec.output.element.byte_stride());
            let fty = spec.output.element.scalar_type();
            let out_slot = out.emit(
                form::Op::Frame {
                    bytes: out_bytes.max(8),
                },
                vec![form::Type::Address],
            )[0];
            let kid = out.int(form::Bits::B32, i128::from(kernel_id));
            let blob_addr = out.constant(form::Constant::Data(datum_idx), form::Type::Address);
            let bcount = out.int(form::Bits::B64, i128::from(binding_count));
            let omode = out.int(form::Bits::B32, i128::from(OUT_INLINE));
            let obytes = out.int(form::Bits::B64, i128::from(out_bytes));
            let res = self.call_runtime(
                out,
                Runtime::GpuDispatch,
                vec![
                    kid,
                    blob_addr,
                    bindings_ptr,
                    bcount,
                    omode,
                    out_slot,
                    obytes,
                ],
                vec![
                    form::Type::Int(form::Bits::B8),
                    form::Type::Int(form::Bits::B64),
                ],
            );
            let ok = res[0];
            let cpu_blk = out.new_block();
            let gpu_blk = out.new_block();
            let done_blk = out.new_block();
            let done_param = out.fresh(fty);
            out.blocks[done_blk].params = vec![done_param];
            out.switch_to(ok, vec![cpu_blk, gpu_blk]);

            out.current = gpu_blk;
            let gpu_val = out.emit(
                form::Op::Load {
                    ty: fty,
                    address: out_slot,
                },
                vec![fty],
            )[0];
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: vec![gpu_val],
            });

            out.current = cpu_blk;
            let saved_in_device = self.in_device;
            let saved_in_f16 = self.in_f16_device;
            let saved_kernels = self.gpu_kernels.take();
            self.in_device = 0;
            self.in_f16_device = 0;
            let (elem_ty, acc) = if let Some((_, eval_ty, eval_vals)) = temp_red_bound.take() {
                let (elem_ty, total) = eval_ty.elements().expect("checked");
                let Ty::Float(size) = *elem_ty else {
                    unreachable!("checked")
                };
                let fbits = float_bits(size);
                let vals = if self.is_boxed_array(&eval_ty) && eval_vals.len() == 1 {
                    let elem_scalars = self.scalars(elem_ty);
                    let (_, stride) = form::element(&elem_scalars);
                    let mut loaded = Vec::with_capacity(total as usize);
                    for i in 0..total {
                        let a = out.moved(eval_vals[0], i * stride);
                        loaded.push(
                            out.emit(
                                form::Op::Load {
                                    ty: fty,
                                    address: a,
                                },
                                vec![fty],
                            )[0],
                        );
                    }
                    loaded
                } else {
                    eval_vals
                };
                let mut acc = match vals.first() {
                    Some(&first) => first,
                    None => match fbits {
                        form::FloatBits::F32 => {
                            out.constant(form::Constant::Float(0.0f32.to_bits() as u64), fty)
                        }
                        form::FloatBits::F64 => {
                            out.constant(form::Constant::Float(0.0f64.to_bits()), fty)
                        }
                    },
                };
                for &v in vals.iter().skip(1) {
                    acc = out.float_binary(form::FloatBinary::Add, acc, v);
                }
                if call.callee == "mean" {
                    let denom = match fbits {
                        form::FloatBits::F32 => out
                            .constant(form::Constant::Float((total as f32).to_bits() as u64), fty),
                        form::FloatBits::F64 => {
                            out.constant(form::Constant::Float((total as f64).to_bits()), fty)
                        }
                    };
                    acc = out.float_binary(form::FloatBinary::Div, acc, denom);
                }
                (elem_ty.clone(), acc)
            } else if let Some((et, vals)) =
                self.reduction_loop(out, &call.args[0].value, kind, env)
            {
                if self.skip_for_addr == Some(addr(&call.args[0].value)) {
                    self.skip_for_addr = prev_skip;
                }
                (et, vals[0])
            } else {
                let (arg_ty, vals) = self.expr(out, &call.args[0].value, env);
                if self.skip_for_addr == Some(addr(&call.args[0].value)) {
                    self.skip_for_addr = prev_skip;
                }
                let (elem_ty, total) = arg_ty.elements().expect("checked");
                let Ty::Float(size) = *elem_ty else {
                    unreachable!("checked")
                };
                let fbits = float_bits(size);
                let mut acc = match vals.first() {
                    Some(&first) => first,
                    None => match fbits {
                        form::FloatBits::F32 => {
                            out.constant(form::Constant::Float(0.0f32.to_bits() as u64), fty)
                        }
                        form::FloatBits::F64 => {
                            out.constant(form::Constant::Float(0.0f64.to_bits()), fty)
                        }
                    },
                };
                for &v in vals.iter().skip(1) {
                    acc = out.float_binary(form::FloatBinary::Add, acc, v);
                }
                if call.callee == "mean" {
                    let denom = match fbits {
                        form::FloatBits::F32 => out
                            .constant(form::Constant::Float((total as f32).to_bits() as u64), fty),
                        form::FloatBits::F64 => {
                            out.constant(form::Constant::Float((total as f64).to_bits()), fty)
                        }
                    };
                    acc = out.float_binary(form::FloatBinary::Div, acc, denom);
                }
                (elem_ty.clone(), acc)
            };
            self.in_device = saved_in_device;
            self.in_f16_device = saved_in_f16;
            self.gpu_kernels = saved_kernels;
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: vec![acc],
            });

            out.current = done_blk;
            return (elem_ty, vec![done_param]);
        }

        if let Some(res) = self.reduction_loop(out, &call.args[0].value, kind, env) {
            if self.skip_for_addr == Some(addr(&call.args[0].value)) {
                self.skip_for_addr = prev_skip;
            }
            return res;
        }
        let (arg_ty, vals) = self.expr(out, &call.args[0].value, env);
        if self.skip_for_addr == Some(addr(&call.args[0].value)) {
            self.skip_for_addr = prev_skip;
        }
        let (elem_ty, total) = arg_ty.elements().expect("checked");
        debug_assert!(
            !self.is_boxed_array(&arg_ty),
            "boxed arrays must be handled by reduction_loop"
        );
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

    /// Lowers `sum(for k { ... })`, `mean(for k { ... })`, or `sum(arr)` (for a
    /// boxed or homed array) directly into a tight scalar accumulator loop so
    /// contractions like matmul (`for i, j { sum(for k { a[i, k] * b[k, j] }) }`)
    /// and matvec (`for o { sum(for k { w[o, k] * x[k] }) }`) require no
    /// intermediate array buffer and emit a compact loop on both CPU and GPU.
    fn reduction_loop(
        &mut self,
        out: &mut Out<'a>,
        arg_expr: &'a Expr,
        kind: ReductionKind,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        let arg_ty = self.typed.type_of(arg_expr, env);
        let (elem_ty, total) = arg_ty.elements()?;
        let Ty::Float(size) = *elem_ty else {
            return None;
        };
        let fbits = float_bits(size);
        let fty = form::Type::Float(fbits);
        let zero = match fbits {
            form::FloatBits::F32 => {
                out.constant(form::Constant::Float(0.0f32.to_bits() as u64), fty)
            }
            form::FloatBits::F64 => out.constant(form::Constant::Float(0.0f64.to_bits()), fty),
        };
        if total == 0 {
            return Some((elem_ty.clone(), vec![zero]));
        }

        // Determine the source: either a `for` comprehension, a homed name, or
        // any expression evaluating to a boxed array pointer.
        let direct_ptr_and_stride: Option<(form::Value, u64)> = if matches!(arg_expr, Expr::For(_))
        {
            None
        } else if let Expr::Name { name, .. } = arg_expr
            && (self.in_gpu_kernel || !out.gpu_handles.contains_key(name))
            && let Some(home) = out.frames[out.at]
                .iter()
                .rev()
                .find(|b| b.name == *name)
                .and_then(|b| b.home.clone())
        {
            Some((home.frame, home.stride))
        } else if self.in_gpu_kernel
            && let Some(path) = field_access_path(arg_expr)
            && let Some(home) = out.field_homes.get(&path)
        {
            Some((home.frame, home.stride))
        } else if self.is_boxed_array(&arg_ty) {
            let (_, vals) = self.expr(out, arg_expr, env);
            let (_, stride) = form::element(&self.scalars(elem_ty));
            Some((vals[0], stride))
        } else {
            return None;
        };

        let (idx_bits, idx_int) = if self.in_gpu_kernel {
            (form::Bits::B32, Int::U32)
        } else {
            (form::Bits::B64, Int::U64)
        };
        let start_k = out.int(idx_bits, 0);
        let limit_k = out.int(idx_bits, i128::from(total));
        let header = out.new_block();
        let k_param = out.fresh(form::Type::Int(idx_bits));
        let acc_param = out.fresh(fty);
        out.blocks[header].params = vec![k_param, acc_param];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![start_k, zero],
        });

        out.current = header;
        let cond = out.compare(form::Compare::LessU, k_param, limit_k);
        let exit = out.new_block();
        let body = out.new_block();
        let exit_acc = out.fresh(fty);
        out.blocks[exit].params = vec![exit_acc];
        out.blocks[header].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit,
                    args: vec![acc_param],
                },
                form::Jump {
                    block: body,
                    args: Vec::new(),
                },
            ],
        };

        out.current = body;
        let elem_val = if let Expr::For(inner_f) = arg_expr {
            let sizes = match &arg_ty {
                Ty::Matrix(_, s) => s.clone(),
                _ => vec![total],
            };
            let indices: Vec<(&str, u64)> = inner_f
                .indices
                .iter()
                .zip(&sizes)
                .map(|((name, _), &n)| (name.as_str(), n))
                .collect();
            let saved_len = out.names().len();
            self.define_indices(out, &indices, (k_param, idx_int));
            let gives = self.block(out, &inner_f.round.body, env);
            out.names_mut().truncate(saved_len);
            let Stmt::Expr(last_expr) = inner_f.round.body.last()? else {
                return None;
            };
            let given = self.typed.type_of(last_expr, env);
            let held = self.held_as(out, &given, elem_ty, gives);
            *held.first()?
        } else {
            let (base_ptr, stride_bytes) = direct_ptr_and_stride.expect("checked");
            let stride = out.int(idx_bits, i128::from(stride_bytes));
            let offset = out.binary(form::Binary::Mul, k_param, stride);
            let addr = out.binary(form::Binary::Add, base_ptr, offset);
            out.emit(
                form::Op::Load {
                    ty: fty,
                    address: addr,
                },
                vec![fty],
            )[0]
        };

        let next_acc = out.float_binary(form::FloatBinary::Add, acc_param, elem_val);
        let one = out.int(idx_bits, 1);
        let next_k = out.binary(form::Binary::Add, k_param, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next_k, next_acc],
        });

        out.current = exit;
        let mut final_acc = exit_acc;
        if kind == ReductionKind::Mean {
            let denom = match fbits {
                form::FloatBits::F32 => {
                    out.constant(form::Constant::Float((total as f32).to_bits() as u64), fty)
                }
                form::FloatBits::F64 => {
                    out.constant(form::Constant::Float((total as f64).to_bits()), fty)
                }
            };
            final_acc = out.float_binary(form::FloatBinary::Div, final_acc, denom);
        }
        Some((elem_ty.clone(), vec![final_acc]))
    }

    /// Extracts a standalone GPU compute [`KernelSpec`] for `for` comprehension `f`.
    fn extract_for_kernel(
        &mut self,
        out: &Out<'a>,
        ty: &Ty,
        f: &'a For,
        reduction: ReductionKind,
        env: &[Ty],
    ) -> Result<KernelSpec, String> {
        let Some((element, total)) = ty.elements() else {
            return Err("expected fixed-size array or matrix type".to_string());
        };
        if total == 0 {
            return Err(
                "cannot compile empty zero-length `for` comprehension to GPU kernel".to_string(),
            );
        }
        let Some(out_et) = self.gpu_element_type(element) else {
            let desc = self.typed.defs.describe(element, &Scope::default());
            return Err(format!(
                "unsupported GPU kernel element type `{desc}` (expected scalar numeric or enum)"
            ));
        };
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
        let mut used_paths: HashSet<(String, Vec<String>)> = HashSet::new();
        let mut bare_names: HashSet<String> = HashSet::new();
        collect_field_uses(&f.round.body, &mut used_paths, &mut bare_names);

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;

        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));

        // Bind captured outer arrays/matrices, scalars, structs, and tuples as storage buffer inputs.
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
                && let Some(in_et) = self.gpu_element_type(in_elem)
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
                    values: if self.is_boxed_array(&b.ty) {
                        vec![buf_addr]
                    } else {
                        Vec::new()
                    },
                    func: None,
                    home: Some(home),
                    comptime: None,
                });
            } else if let Some(in_et) = self.gpu_element_type(&b.ty) {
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
                let loaded = kout.emit(
                    form::Op::Load {
                        ty: in_et.scalar_type(),
                        address: buf_addr,
                    },
                    vec![in_et.scalar_type()],
                )[0];
                let val = self.narrow_gpu_loaded_scalar(&mut kout, &b.ty, loaded);
                kout.names_mut().push(Bound {
                    name: b.name.clone(),
                    ty: b.ty.clone(),
                    values: vec![val],
                    func: None,
                    home: None,
                    comptime: None,
                });
            } else if matches!(b.ty, Ty::Struct(..) | Ty::Tuple(..)) {
                let bind_all = bare_names.contains(&b.name);
                let mut path = Vec::new();
                let vals = self.bind_gpu_capture_ty(
                    &mut kout,
                    &mut inputs,
                    &b.name,
                    &mut path,
                    &b.ty,
                    &used_paths,
                    bind_all,
                )?;
                kout.names_mut().push(Bound {
                    name: b.name.clone(),
                    ty: b.ty.clone(),
                    values: vals,
                    func: None,
                    home: None,
                    comptime: None,
                });
            } else if self.size(&b.ty) == 0 {
                kout.names_mut().push(Bound {
                    name: b.name.clone(),
                    ty: b.ty.clone(),
                    values: Vec::new(),
                    func: None,
                    home: None,
                    comptime: None,
                });
            } else {
                let desc = self.typed.defs.describe(&b.ty, &Scope::default());
                return Err(format!(
                    "captured variable `{}` has unsupported GPU type `{desc}`",
                    b.name
                ));
            }
        }

        // Define the `for` loop indices from the linear invocation ID.
        self.define_indices(&mut kout, &indices, (gid, Int::U32));

        // Temporarily pause nested kernel recording while lowering this kernel's body.
        let saved_kernels = self.gpu_kernels.take();
        let prev_in_gpu_kernel = self.in_gpu_kernel;
        let Some(Stmt::Expr(last_expr)) = f.round.body.last() else {
            self.gpu_kernels = saved_kernels;
            return Err("`for` comprehension body must end with a value expression".to_string());
        };
        self.in_gpu_kernel = true;
        let gives = self.block(&mut kout, &f.round.body, env);
        let given = self.typed.type_of(last_expr, env);
        let held = self.held_as(&mut kout, &given, element, gives);
        self.in_gpu_kernel = prev_in_gpu_kernel;
        self.gpu_kernels = saved_kernels;

        if held.len() != 1 {
            return Err(format!(
                "GPU kernel body must produce a single scalar value, got {}",
                held.len()
            ));
        }
        kout.blocks[kout.current].end = form::End::Return(held);

        let out_binding = inputs.len() as u32;
        let (out_len, out_shape) = match reduction {
            ReductionKind::None => (total as u32, shape.clone()),
            ReductionKind::Sum | ReductionKind::Mean => (1, vec![1]),
        };
        let mut output = BufferBinding {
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

        let gemm = if reduction == ReductionKind::None {
            self.detect_gemm_spec(f, &indices, &inputs, &output, env)
        } else {
            None
        };
        // Inside `std.gpu.run_f16`, upgrade tiled f32 GEMM contractions to half-precision
        // (`f16`) storage buffers with `f32` accumulation.
        if self.in_f16_device > 0
            && let Some(ref g) = gemm
            && output.element == ElementType::F32
            && inputs[g.a_input].element == ElementType::F32
            && inputs[g.b_input].element == ElementType::F32
        {
            inputs[g.a_input].element = ElementType::F16;
            inputs[g.b_input].element = ElementType::F16;
            if let Some(bi) = g.bias_input
                && inputs[bi].element == ElementType::F32
            {
                inputs[bi].element = ElementType::F16;
            }
            output.element = ElementType::F16;
        }
        let local_size = if gemm.is_some() {
            [GEMM_TILE, GEMM_TILE, 1]
        } else {
            [DEFAULT_LOCAL_SIZE, 1, 1]
        };

        Ok(KernelSpec {
            name,
            shape,
            total_elements: total as u32,
            local_size,
            inputs,
            output,
            reduction,
            gemm,
            body: body_fn,
        })
    }

    /// Recursively binds leaf fields of a captured struct or tuple for GPU kernel
    /// extraction, emitting buffer bindings only for fields that are referenced.
    #[allow(clippy::too_many_arguments)]
    fn bind_gpu_capture_ty(
        &self,
        kout: &mut Out<'a>,
        inputs: &mut Vec<BufferBinding>,
        root_name: &str,
        path: &mut Vec<String>,
        ty: &Ty,
        used_paths: &HashSet<(String, Vec<String>)>,
        bind_all: bool,
    ) -> Result<Vec<form::Value>, String> {
        let needed = bind_all
            || used_paths.iter().any(|(r, p)| {
                r == root_name && (p.starts_with(path.as_slice()) || path.starts_with(p.as_slice()))
            });
        if !needed {
            let kinds = self.scalars(ty);
            let mut zeros = Vec::with_capacity(kinds.len());
            for k in kinds {
                let z = match k {
                    form::Type::Int(bits) => kout.int(bits, 0),
                    form::Type::Float(bits) => kout.float(bits, 0),
                    form::Type::Address => kout.constant(form::Constant::Null, k),
                    form::Type::Vector(_) => {
                        return Err("unsupported SIMD vector in captured GPU struct".to_string());
                    }
                };
                zeros.push(z);
            }
            return Ok(zeros);
        }

        if let Some((in_elem, in_size)) = ty.elements()
            && in_size > 0
            && let Some(in_et) = self.gpu_element_type(in_elem)
        {
            let in_shape = match ty {
                Ty::Matrix(_, s) => s.iter().map(|&n| n as u32).collect(),
                _ => vec![in_size as u32],
            };
            let full_name = if path.is_empty() {
                root_name.to_string()
            } else {
                format!("{root_name}.{}", path.join("."))
            };
            let binding = inputs.len() as u32;
            inputs.push(BufferBinding {
                binding,
                name: full_name,
                element: in_et,
                len: in_size as u32,
                shape: in_shape,
                writable: false,
            });
            let buf_addr = add_kernel_param(kout, form::Type::Address);
            let home = Home {
                frame: buf_addr,
                scalars: vec![(in_et.scalar_type(), 0)],
                stride: u64::from(in_et.byte_stride()),
                size: in_size,
            };
            kout.field_homes
                .insert((root_name.to_string(), path.clone()), home);
            if self.is_boxed_array(ty) {
                return Ok(vec![buf_addr]);
            }
            if bind_all {
                let mut loaded = Vec::with_capacity(in_size as usize);
                let stride = u64::from(in_et.byte_stride());
                for i in 0..in_size {
                    let addr = kout.moved(buf_addr, i * stride);
                    let raw = kout.emit(
                        form::Op::Load {
                            ty: in_et.scalar_type(),
                            address: addr,
                        },
                        vec![in_et.scalar_type()],
                    )[0];
                    let val = self.narrow_gpu_loaded_scalar(kout, in_elem, raw);
                    loaded.push(val);
                }
                return Ok(loaded);
            }
            // Accessed directly via `kout.field_homes`; fill placeholder scalars.
            let kinds = self.scalars(ty);
            let mut zeros = Vec::with_capacity(kinds.len());
            for k in kinds {
                zeros.push(match k {
                    form::Type::Int(bits) => kout.int(bits, 0),
                    form::Type::Float(bits) => kout.float(bits, 0),
                    form::Type::Address => kout.constant(form::Constant::Null, k),
                    form::Type::Vector(_) => {
                        return Err("unsupported SIMD vector in captured GPU struct".to_string());
                    }
                });
            }
            return Ok(zeros);
        }

        if let Some(in_et) = self.gpu_element_type(ty) {
            let full_name = if path.is_empty() {
                root_name.to_string()
            } else {
                format!("{root_name}.{}", path.join("."))
            };
            let binding = inputs.len() as u32;
            inputs.push(BufferBinding {
                binding,
                name: full_name,
                element: in_et,
                len: 1,
                shape: vec![1],
                writable: false,
            });
            let buf_addr = add_kernel_param(kout, form::Type::Address);
            let raw = kout.emit(
                form::Op::Load {
                    ty: in_et.scalar_type(),
                    address: buf_addr,
                },
                vec![in_et.scalar_type()],
            )[0];
            let val = self.narrow_gpu_loaded_scalar(kout, ty, raw);
            return Ok(vec![val]);
        }

        match ty {
            Ty::Struct(s, args) => {
                let mut vals = Vec::new();
                for (fdef, fty_raw) in self.typed.defs.file.structs[*s]
                    .fields
                    .iter()
                    .zip(&self.typed.defs.fields[*s])
                {
                    let fty = fty_raw.subst(args);
                    path.push(fdef.name.clone());
                    let fvals = self.bind_gpu_capture_ty(
                        kout, inputs, root_name, path, &fty, used_paths, bind_all,
                    )?;
                    path.pop();
                    vals.extend(fvals);
                }
                Ok(vals)
            }
            Ty::Tuple(items) => {
                let mut vals = Vec::new();
                for (i, item_ty) in items.iter().enumerate() {
                    path.push(i.to_string());
                    let ivals = self.bind_gpu_capture_ty(
                        kout, inputs, root_name, path, item_ty, used_paths, bind_all,
                    )?;
                    path.pop();
                    vals.extend(ivals);
                }
                Ok(vals)
            }
            _ if self.size(ty) == 0 => Ok(Vec::new()),
            _ => {
                let desc = self.typed.defs.describe(ty, &Scope::default());
                Err(format!(
                    "captured field `{root_name}.{}` has unsupported GPU type `{desc}`",
                    path.join(".")
                ))
            }
        }
    }

    /// Detects 2D or batched 3D matrix-multiply contraction patterns:
    /// - `for i, j { sum(for k { a[i, k] * b[k, j] }) }` (and transposed `a[k, i]`, `b[j, k]`, commutative `b * a`, optional `+ bias[j]`)
    /// - `for b, i, j { sum(for k { a[b, i, k] * b_mat[b, k, j] }) }` (with optional 2D broadcast or transposition and optional `+ bias[j]`)
    fn detect_gemm_spec(
        &self,
        f: &'a For,
        indices: &[(&str, u64)],
        inputs: &[BufferBinding],
        output: &BufferBinding,
        env: &[Ty],
    ) -> Option<GemmSpec> {
        if !output.element.is_float() {
            return None;
        }
        let (batch_idx_name, batch, i_name, m, j_name, n) = match indices {
            [(i_n, m), (j_n, n)] => (None, 1u32, *i_n, *m as u32, *j_n, *n as u32),
            [(b_n, b), (i_n, m), (j_n, n)] => {
                (Some(*b_n), *b as u32, *i_n, *m as u32, *j_n, *n as u32)
            }
            _ => return None,
        };
        if batch == 0 || m == 0 || n == 0 || i_name == j_name {
            return None;
        }
        if let Some(bn) = batch_idx_name
            && (bn == i_name || bn == j_name)
        {
            return None;
        }
        if f.round.body.len() != 1 {
            return None;
        }
        let Stmt::Expr(body_expr) = &f.round.body[0] else {
            return None;
        };

        // Parse either `sum(for k { ... })` or `sum(for k { ... }) + bias[j]` (either order).
        let (sum_call, bias_input) = match body_expr {
            Expr::Call(call) => (call, None),
            Expr::Arith {
                op: ArithOp::Add,
                left,
                right,
                ..
            } => {
                if let Expr::Call(call) = left.as_ref()
                    && let Some(bi) = Self::match_bias_index(right, j_name, n, inputs)
                {
                    (call, Some(bi))
                } else if let Expr::Call(call) = right.as_ref()
                    && let Some(bi) = Self::match_bias_index(left, j_name, n, inputs)
                {
                    (call, Some(bi))
                } else {
                    return None;
                }
            }
            _ => return None,
        };

        if sum_call.callee != "sum"
            || sum_call.qualifier.is_some()
            || sum_call.through.is_some()
            || sum_call.args.len() != 1
        {
            return None;
        }
        let arg_expr = &sum_call.args[0].value;
        let Expr::For(inner_f) = arg_expr else {
            return None;
        };
        if inner_f.indices.len() != 1 || inner_f.round.body.len() != 1 {
            return None;
        }
        let k_name = inner_f.indices[0].0.as_str();
        if k_name == i_name || k_name == j_name || batch_idx_name == Some(k_name) {
            return None;
        }
        let (_, k_u64) = self.typed.type_of(arg_expr, env).elements()?;
        let k = k_u64 as u32;
        if k == 0 {
            return None;
        }
        let Stmt::Expr(Expr::Arith {
            op: ArithOp::Mul,
            left,
            right,
            ..
        }) = &inner_f.round.body[0]
        else {
            return None;
        };

        let match_operand_a = |expr: &Expr| -> Option<(usize, bool, u32)> {
            let (buf_name, idx_names) = Self::extract_indexed_names(expr)?;
            let buf_idx = inputs.iter().position(|b| b.name == buf_name)?;
            let buf = &inputs[buf_idx];
            if !buf.element.is_float() {
                return None;
            }
            match (batch_idx_name, idx_names.as_slice()) {
                (Some(bn), [x0, x1, x2]) if *x0 == bn => {
                    if *x1 == i_name && *x2 == k_name && buf.shape == [batch, m, k] {
                        Some((buf_idx, false, m * k))
                    } else if *x1 == k_name && *x2 == i_name && buf.shape == [batch, k, m] {
                        Some((buf_idx, true, k * m))
                    } else {
                        None
                    }
                }
                (_, [x0, x1]) => {
                    if *x0 == i_name && *x1 == k_name && buf.shape == [m, k] {
                        Some((buf_idx, false, 0))
                    } else if *x0 == k_name && *x1 == i_name && buf.shape == [k, m] {
                        Some((buf_idx, true, 0))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        };

        let match_operand_b = |expr: &Expr| -> Option<(usize, bool, u32)> {
            let (buf_name, idx_names) = Self::extract_indexed_names(expr)?;
            let buf_idx = inputs.iter().position(|b| b.name == buf_name)?;
            let buf = &inputs[buf_idx];
            if !buf.element.is_float() {
                return None;
            }
            match (batch_idx_name, idx_names.as_slice()) {
                (Some(bn), [x0, x1, x2]) if *x0 == bn => {
                    if *x1 == k_name && *x2 == j_name && buf.shape == [batch, k, n] {
                        Some((buf_idx, false, k * n))
                    } else if *x1 == j_name && *x2 == k_name && buf.shape == [batch, n, k] {
                        Some((buf_idx, true, n * k))
                    } else {
                        None
                    }
                }
                (_, [x0, x1]) => {
                    if *x0 == k_name && *x1 == j_name && buf.shape == [k, n] {
                        Some((buf_idx, false, 0))
                    } else if *x0 == j_name && *x1 == k_name && buf.shape == [n, k] {
                        Some((buf_idx, true, 0))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        };

        let ((a_input, a_trans, a_batch_stride), (b_input, b_trans, b_batch_stride)) =
            if let (Some(a), Some(b)) = (match_operand_a(left), match_operand_b(right)) {
                (a, b)
            } else if let (Some(a), Some(b)) = (match_operand_a(right), match_operand_b(left)) {
                (a, b)
            } else {
                return None;
            };

        Some(GemmSpec {
            batch,
            m,
            n,
            k,
            a_input,
            b_input,
            a_trans,
            b_trans,
            a_batch_stride,
            b_batch_stride,
            bias_input,
        })
    }

    fn extract_indexed_names(expr: &Expr) -> Option<(String, Vec<&str>)> {
        let Expr::Index { of, index, .. } = expr else {
            return None;
        };
        let buf_name = match of.as_ref() {
            Expr::Name { name, .. } => name.clone(),
            other => {
                let (root, fields) = field_access_path(other)?;
                format!("{root}.{}", fields.join("."))
            }
        };
        let idxs = match index.as_ref() {
            Expr::Name { name, .. } => vec![name.as_str()],
            Expr::Tuple { items, .. } => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let Expr::Name { name, .. } = item else {
                        return None;
                    };
                    out.push(name.as_str());
                }
                out
            }
            _ => return None,
        };
        Some((buf_name, idxs))
    }

    fn match_bias_index(
        expr: &Expr,
        j_name: &str,
        n: u32,
        inputs: &[BufferBinding],
    ) -> Option<usize> {
        let (buf_name, idx_names) = Self::extract_indexed_names(expr)?;
        if idx_names.as_slice() != [j_name] {
            return None;
        }
        let buf_idx = inputs.iter().position(|b| b.name == buf_name)?;
        let buf = &inputs[buf_idx];
        if buf.element.is_float() && buf.shape == [n] {
            Some(buf_idx)
        } else {
            None
        }
    }

    /// Extracts a reduction [`KernelSpec`] for `sum(xs)` or `mean(xs)` over an
    /// existing array or matrix expression.
    fn extract_direct_reduction_kernel(
        &self,
        arg_ty: &Ty,
        reduction: ReductionKind,
        direct_name: Option<&str>,
    ) -> Result<KernelSpec, String> {
        let Some((element, total)) = arg_ty.elements() else {
            return Err("expected fixed-size array or matrix for GPU reduction".to_string());
        };
        if total == 0 {
            return Err("cannot compile empty zero-length GPU reduction".to_string());
        }
        let Some(et) = element_type_of(element) else {
            let desc = self.typed.defs.describe(element, &Scope::default());
            return Err(format!("unsupported GPU reduction element type `{desc}`"));
        };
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

        Ok(KernelSpec {
            name,
            shape: shape.clone(),
            total_elements: total as u32,
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs: vec![BufferBinding {
                binding: 0,
                name: direct_name.unwrap_or("in0").to_string(),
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
            gemm: None,
            body: body_fn,
        })
    }

    /// Reserves a data slot for `spec` and schedules deferred SPIR-V + MSL
    /// compilation once all helper functions have been lowered and can be inlined.
    fn embed_gpu_kernel_blob(&mut self, spec: &KernelSpec, pos: Pos) -> (u32, usize) {
        let kernel_id = self.next_gpu_kernel_id;
        self.next_gpu_kernel_id += 1;
        let datum_idx = self.data.len();
        self.data.push(form::Datum::from(Vec::new()));
        self.pending_compute_blobs
            .push((datum_idx, kernel_id, spec.clone(), pos));
        (kernel_id, datum_idx)
    }

    /// Copies `count` elements from `src_ptr` (GPU element stride `src_stride`,
    /// type `src_ty`) to `dst_ptr` (native stride `dst_stride`, type `dst_ty`,
    /// field offset `dst_place`), narrowing integer widths in a tight loop.
    #[allow(clippy::too_many_arguments)]
    fn copy_gpu_narrow_loop(
        out: &mut Out<'a>,
        src_ptr: form::Value,
        dst_ptr: form::Value,
        count: u64,
        src_stride: u64,
        src_ty: form::Type,
        dst_ty: form::Type,
        dst_stride: u64,
        dst_place: u64,
    ) {
        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(count));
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
        let s_stride = out.int(form::Bits::B64, i128::from(src_stride));
        let s_off = out.binary(form::Binary::Mul, idx, s_stride);
        let s_addr = out.binary(form::Binary::Add, src_ptr, s_off);
        let mut loaded = out.emit(
            form::Op::Load {
                ty: src_ty,
                address: s_addr,
            },
            vec![src_ty],
        )[0];
        if dst_ty != src_ty {
            loaded = out.emit(form::Op::Narrow(loaded), vec![dst_ty])[0];
        }
        let d_stride = out.int(form::Bits::B64, i128::from(dst_stride));
        let d_off = out.binary(form::Binary::Mul, idx, d_stride);
        let d_base = out.binary(form::Binary::Add, dst_ptr, d_off);
        let d_addr = out.moved(d_base, dst_place);
        out.emit(
            form::Op::Store {
                ty: dst_ty,
                address: d_addr,
                value: loaded,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });

        out.current = exit;
    }

    /// Allocates a region buffer of `count * et.byte_stride()` bytes and copies
    /// (widening narrow ints to 32-bit as needed) from a boxed array `src_ptr`
    /// in a tight loop.
    fn copy_boxed_to_gpu_buf(
        out: &mut Out<'a>,
        src_ptr: form::Value,
        count: u64,
        src_ty: form::Type,
        src_stride: u64,
        et: ElementType,
    ) -> form::Value {
        let dst_stride = u64::from(et.byte_stride());
        let byte_len = count * dst_stride;
        let bytes = out.int(form::Bits::B64, i128::from(byte_len.max(8)));
        let dst_ptr = out.emit(
            form::Op::System {
                call: form::System::Allocate,
                args: vec![bytes],
            },
            vec![form::Type::Address],
        )[0];
        let want_ty = et.scalar_type();

        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(count));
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
        let s_stride = out.int(form::Bits::B64, i128::from(src_stride));
        let s_off = out.binary(form::Binary::Mul, idx, s_stride);
        let s_addr = out.binary(form::Binary::Add, src_ptr, s_off);
        let loaded = out.emit(
            form::Op::Load {
                ty: src_ty,
                address: s_addr,
            },
            vec![src_ty],
        )[0];
        let coerced = match (src_ty, want_ty) {
            (a, b) if a == b => loaded,
            (form::Type::Int(from_b), form::Type::Int(form::Bits::B32)) if from_b.count() < 32 => {
                let signed = matches!(et, ElementType::I32);
                out.resize(signed, loaded, form::Bits::B32)
            }
            _ => loaded,
        };
        let d_stride = out.int(form::Bits::B64, i128::from(dst_stride));
        let d_off = out.binary(form::Binary::Mul, idx, d_stride);
        let d_addr = out.binary(form::Binary::Add, dst_ptr, d_off);
        out.emit(
            form::Op::Store {
                ty: want_ty,
                address: d_addr,
                value: coerced,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });

        out.current = exit;
        dst_ptr
    }

    /// Stores `vals` (representing a fixed-size GPU array/matrix/scalar of
    /// `et`) into a fresh stack frame and returns `(frame_addr, byte_len)`.
    fn store_gpu_values_to_frame(
        out: &mut Out<'a>,
        vals: &[form::Value],
        et: ElementType,
    ) -> (form::Value, u64) {
        let stride = u64::from(et.byte_stride());
        let byte_len = (vals.len() as u64) * stride;
        let frame = out.emit(
            form::Op::Frame {
                bytes: byte_len.max(8),
            },
            vec![form::Type::Address],
        )[0];
        let want_ty = et.scalar_type();
        for (i, &v) in vals.iter().enumerate() {
            let coerced = match (out.types[v.0], want_ty) {
                (a, b) if a == b => v,
                (form::Type::Int(from_b), form::Type::Int(form::Bits::B32))
                    if from_b.count() < 32 =>
                {
                    let signed = matches!(et, ElementType::I32);
                    out.resize(signed, v, form::Bits::B32)
                }
                _ => v,
            };
            let addr = out.moved(frame, (i as u64) * stride);
            out.emit(
                form::Op::Store {
                    ty: want_ty,
                    address: addr,
                    value: coerced,
                },
                Vec::new(),
            );
        }
        (frame, byte_len)
    }

    /// Finds the scalar function index for `std.gpu.f32_to_f16` or `std.gpu.f16_to_f32`
    /// as a CPU copy (`Body::Copy`) for host staging conversions.
    fn std_gpu_f16_helper(&mut self, helper_name: &str) -> Option<usize> {
        let defs = self.typed.defs;
        let f_idx = defs.file.functions.iter().position(|f| {
            written_name(&f.name) == helper_name
                && defs
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(f.pos) && label == "std.gpu")
        })?;
        let saved_in_device = self.in_device;
        let saved_in_f16 = self.in_f16_device;
        self.in_device = 0;
        self.in_f16_device = 0;
        let fn_id = self.place(Body::Copy(Instance {
            template: Template::Free(f_idx),
            args: Vec::new(),
        }));
        self.in_device = saved_in_device;
        self.in_f16_device = saved_in_f16;
        Some(fn_id)
    }

    /// Packs `count` `f32` values from `src_ptr` (stride `src_stride`) into
    /// `dst_ptr` (2 bytes per element `u16` IEEE 754 binary16) in a tight loop.
    fn copy_f32_to_f16_loop(
        &mut self,
        out: &mut Out<'a>,
        src_ptr: form::Value,
        dst_ptr: form::Value,
        count: u64,
        src_stride: u64,
    ) {
        let f32_to_f16 = self
            .std_gpu_f16_helper("f32_to_f16")
            .expect("std.gpu.f32_to_f16");
        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(count));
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
        let s_stride = out.int(form::Bits::B64, i128::from(src_stride));
        let s_off = out.binary(form::Binary::Mul, idx, s_stride);
        let s_addr = out.binary(form::Binary::Add, src_ptr, s_off);
        let fval = out.emit(
            form::Op::Load {
                ty: form::Type::Float(form::FloatBits::F32),
                address: s_addr,
            },
            vec![form::Type::Float(form::FloatBits::F32)],
        )[0];
        let packed = out.emit(
            form::Op::Call {
                function: f32_to_f16,
                args: vec![fval],
            },
            vec![form::Type::Int(form::Bits::B16)],
        )[0];
        let d_stride = out.int(form::Bits::B64, 2);
        let d_off = out.binary(form::Binary::Mul, idx, d_stride);
        let d_addr = out.binary(form::Binary::Add, dst_ptr, d_off);
        out.emit(
            form::Op::Store {
                ty: form::Type::Int(form::Bits::B16),
                address: d_addr,
                value: packed,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });

        out.current = exit;
    }

    /// Unpacks `count` `u16` IEEE 754 binary16 values from `src_ptr` (2 bytes/elem)
    /// into `f32` values at `dst_ptr` (stride `dst_stride`, field offset `dst_place`).
    fn copy_f16_to_f32_loop(
        &mut self,
        out: &mut Out<'a>,
        src_ptr: form::Value,
        dst_ptr: form::Value,
        count: u64,
        dst_stride: u64,
        dst_place: u64,
    ) {
        let f16_to_f32 = self
            .std_gpu_f16_helper("f16_to_f32")
            .expect("std.gpu.f16_to_f32");
        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(count));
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
        let s_stride = out.int(form::Bits::B64, 2);
        let s_off = out.binary(form::Binary::Mul, idx, s_stride);
        let s_addr = out.binary(form::Binary::Add, src_ptr, s_off);
        let bits = out.emit(
            form::Op::Load {
                ty: form::Type::Int(form::Bits::B16),
                address: s_addr,
            },
            vec![form::Type::Int(form::Bits::B16)],
        )[0];
        let unpacked = out.emit(
            form::Op::Call {
                function: f16_to_f32,
                args: vec![bits],
            },
            vec![form::Type::Float(form::FloatBits::F32)],
        )[0];
        let d_stride = out.int(form::Bits::B64, i128::from(dst_stride));
        let d_off = out.binary(form::Binary::Mul, idx, d_stride);
        let d_base = out.binary(form::Binary::Add, dst_ptr, d_off);
        let d_addr = out.moved(d_base, dst_place);
        out.emit(
            form::Op::Store {
                ty: form::Type::Float(form::FloatBits::F32),
                address: d_addr,
                value: unpacked,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });

        out.current = exit;
    }

    /// Resolves a dotted input path (e.g. `"layer.weight"`) from `out`'s active frame,
    /// returning `(field_ty, field_values, field_home)`.
    fn resolve_gpu_input_binding(
        &mut self,
        out: &mut Out<'a>,
        name: &str,
    ) -> Result<(Ty, Vec<form::Value>, Option<Home>), String> {
        let mut parts = name.split('.');
        let root_name = parts.next().unwrap_or(name);
        let bound = out.frames[out.at]
            .iter()
            .rev()
            .find(|b| b.name == root_name)
            .cloned()
            .ok_or_else(|| format!("captured GPU variable `{root_name}` not found in scope"))?;
        let fields: Vec<&str> = parts.collect();
        if fields.is_empty() {
            return Ok((bound.ty, bound.values, bound.home));
        }
        let mut cur_ty = bound.ty.clone();
        let mut cur_vals = self.open(out, &cur_ty, &bound.values);
        for fname in fields {
            match &cur_ty {
                Ty::Struct(s, args) => {
                    let mut start = 0usize;
                    let mut found = None;
                    for (fdef, fty_raw) in self.typed.defs.file.structs[*s]
                        .fields
                        .iter()
                        .zip(&self.typed.defs.fields[*s])
                    {
                        let fty = fty_raw.subst(args);
                        let sz = self.size(&fty);
                        if fdef.name == fname {
                            found = Some((fty, start, sz));
                            break;
                        }
                        start += sz;
                    }
                    let (fty, start, sz) = found.ok_or_else(|| {
                        format!("field `{fname}` not found while binding GPU input `{name}`")
                    })?;
                    cur_vals = cur_vals[start..start + sz].to_vec();
                    cur_ty = fty;
                }
                Ty::Tuple(items) => {
                    let idx: usize = fname.parse().map_err(|_| {
                        format!("invalid tuple field `{fname}` while binding GPU input `{name}`")
                    })?;
                    let mut start = 0usize;
                    for item in &items[..idx] {
                        start += self.size(item);
                    }
                    let fty = items[idx].clone();
                    let sz = self.size(&fty);
                    cur_vals = cur_vals[start..start + sz].to_vec();
                    cur_ty = fty;
                }
                _ => {
                    return Err(format!(
                        "cannot navigate field `{fname}` while binding GPU input `{name}`"
                    ));
                }
            }
        }
        Ok((cur_ty, cur_vals, None))
    }

    /// Builds the on-stack bindings table for `Runtime::GpuDispatch`.
    /// Each 24-byte entry is `[kind: u32, pad: u32, ptr_or_id: Address/u64, byte_len: u64]`.
    fn build_gpu_bindings(
        &mut self,
        out: &mut Out<'a>,
        spec: &KernelSpec,
    ) -> Result<(form::Value, u64), String> {
        let count = spec.inputs.len();
        let table = out.emit(
            form::Op::Frame {
                bytes: (count.max(1) as u64) * 24,
            },
            vec![form::Type::Address],
        )[0];
        for (idx, inp) in spec.inputs.iter().enumerate() {
            let (bound_ty, bound_values, bound_home) =
                self.resolve_gpu_input_binding(out, &inp.name)?;
            let elem_stride = u64::from(inp.element.byte_stride());
            let byte_len = u64::from(inp.len) * elem_stride;
            let host_ptr = if let Some(ref home) = bound_home {
                if inp.element == ElementType::F16 && home.stride == 4 {
                    let bytes = out.int(form::Bits::B64, i128::from(byte_len.max(8)));
                    let dst_ptr = out.emit(
                        form::Op::System {
                            call: form::System::Allocate,
                            args: vec![bytes],
                        },
                        vec![form::Type::Address],
                    )[0];
                    self.copy_f32_to_f16_loop(
                        out,
                        home.frame,
                        dst_ptr,
                        u64::from(inp.len),
                        home.stride,
                    );
                    dst_ptr
                } else if home.stride == elem_stride {
                    home.frame
                } else {
                    let vals = out.load_array(home);
                    if vals.len() != inp.len as usize {
                        return Err(format!(
                            "GPU input `{}` element count mismatch (expected {}, got {})",
                            inp.name,
                            inp.len,
                            vals.len()
                        ));
                    }
                    Self::store_gpu_values_to_frame(out, &vals, inp.element).0
                }
            } else if self.is_boxed_array(&bound_ty) && bound_values.len() == 1 {
                let (in_elem, _) = bound_ty.elements().expect("boxed array");
                let elem_scalars = self.scalars(in_elem);
                let (_, native_stride) = form::element(&elem_scalars);
                if inp.element == ElementType::F16
                    && elem_scalars[0] == form::Type::Float(form::FloatBits::F32)
                {
                    let bytes = out.int(form::Bits::B64, i128::from(byte_len.max(8)));
                    let dst_ptr = out.emit(
                        form::Op::System {
                            call: form::System::Allocate,
                            args: vec![bytes],
                        },
                        vec![form::Type::Address],
                    )[0];
                    self.copy_f32_to_f16_loop(
                        out,
                        bound_values[0],
                        dst_ptr,
                        u64::from(inp.len),
                        native_stride,
                    );
                    dst_ptr
                } else if native_stride == elem_stride {
                    bound_values[0]
                } else {
                    Self::copy_boxed_to_gpu_buf(
                        out,
                        bound_values[0],
                        u64::from(inp.len),
                        elem_scalars[0],
                        native_stride,
                        inp.element,
                    )
                }
            } else {
                if bound_values.len() != inp.len as usize {
                    return Err(format!(
                        "GPU input `{}` scalar count mismatch (expected {}, got {})",
                        inp.name,
                        inp.len,
                        bound_values.len()
                    ));
                }
                if inp.element == ElementType::F16 {
                    let src_frame =
                        Self::store_gpu_values_to_frame(out, &bound_values, ElementType::F32).0;
                    let dst_frame = out.emit(
                        form::Op::Frame {
                            bytes: byte_len.max(8),
                        },
                        vec![form::Type::Address],
                    )[0];
                    self.copy_f32_to_f16_loop(out, src_frame, dst_frame, u64::from(inp.len), 4);
                    dst_frame
                } else {
                    Self::store_gpu_values_to_frame(out, &bound_values, inp.element).0
                }
            };
            let entry = out.moved(table, (idx as u64) * 24);
            let off8 = out.moved(entry, 8);
            let off16 = out.moved(entry, 16);
            let len_val = out.int(form::Bits::B64, i128::from(byte_len));
            out.emit(
                form::Op::Store {
                    ty: form::Type::Int(form::Bits::B64),
                    address: off16,
                    value: len_val,
                },
                Vec::new(),
            );
            let handle_matches =
                out.gpu_f16_handles.contains(&inp.name) == (inp.element == ElementType::F16);
            if handle_matches && let Some(&handle) = out.gpu_handles.get(&inp.name) {
                let zero64 = out.int(form::Bits::B64, 0);
                let is_zero = out.compare(form::Compare::Equal, handle, zero64);
                let res_blk = out.new_block();
                let inl_blk = out.new_block();
                let next_blk = out.new_block();
                out.switch_to(is_zero, vec![res_blk, inl_blk]);

                out.current = res_blk;
                let k_res = out.int(form::Bits::B32, i128::from(BINDING_RESIDENT));
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B32),
                        address: entry,
                        value: k_res,
                    },
                    Vec::new(),
                );
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B64),
                        address: off8,
                        value: handle,
                    },
                    Vec::new(),
                );
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: next_blk,
                    args: Vec::new(),
                });

                out.current = inl_blk;
                let k_inl = out.int(form::Bits::B32, i128::from(BINDING_INLINE));
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B32),
                        address: entry,
                        value: k_inl,
                    },
                    Vec::new(),
                );
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Address,
                        address: off8,
                        value: host_ptr,
                    },
                    Vec::new(),
                );
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: next_blk,
                    args: Vec::new(),
                });

                out.current = next_blk;
            } else {
                let k_inl = out.int(form::Bits::B32, i128::from(BINDING_INLINE));
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B32),
                        address: entry,
                        value: k_inl,
                    },
                    Vec::new(),
                );
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Address,
                        address: off8,
                        value: host_ptr,
                    },
                    Vec::new(),
                );
            }
        }
        Ok((table, count as u64))
    }

    /// Lowers `std.gpu.upload(value)` so fixed-size GPU arrays/matrices are
    /// uploaded into persistent device memory (returning `handle = 0` on CPU
    /// fallback).
    pub(super) fn gpu_upload_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        _instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 1 {
            return None;
        }
        let (val_ty, val_scalars) = self.expr(out, &call.args[0].value, env);
        let handle = if let Some((elem_ty, total)) = val_ty.elements()
            && total > 0
            && let Some(et) = element_type_of(elem_ty)
        {
            let stride = u64::from(et.byte_stride());
            let byte_len = total * stride;
            let frame_opt = if self.is_boxed_array(&val_ty) && val_scalars.len() == 1 {
                let elem_scalars = self.scalars(elem_ty);
                let (_, native_stride) = form::element(&elem_scalars);
                let ptr = if native_stride == stride {
                    val_scalars[0]
                } else {
                    Self::copy_boxed_to_gpu_buf(
                        out,
                        val_scalars[0],
                        total,
                        elem_scalars[0],
                        native_stride,
                        et,
                    )
                };
                Some(ptr)
            } else if val_scalars.len() == total as usize {
                Some(Self::store_gpu_values_to_frame(out, &val_scalars, et).0)
            } else {
                None
            };
            if let Some(frame) = frame_opt {
                let blen = out.int(form::Bits::B64, i128::from(byte_len));
                self.call_runtime(
                    out,
                    Runtime::GpuUpload,
                    vec![frame, blen],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0]
            } else {
                out.int(form::Bits::B64, 0)
            }
        } else {
            out.int(form::Bits::B64, 0)
        };
        let mut out_vals = Vec::with_capacity(1 + val_scalars.len());
        out_vals.push(handle);
        out_vals.extend(val_scalars);
        let closed = self.close(out, gives, out_vals);
        Some((gives.clone(), closed))
    }

    /// Downloads `ty`'s elements from persistent GPU buffer `handle`, falling
    /// back cleanly to `host_vals` when `handle == 0` or IPC fails. When
    /// `free_after` is true, destroys the GPU buffer (`OP_DOWNLOAD`); otherwise
    /// peeks without freeing (`OP_DOWNLOAD_PEEK`).
    pub(super) fn download_gpu_values(
        &mut self,
        out: &mut Out<'a>,
        handle: form::Value,
        ty: &Ty,
        host_vals: &[form::Value],
        free_after: bool,
        is_f16: bool,
    ) -> Vec<form::Value> {
        if let Some((elem_ty, total)) = ty.elements()
            && total > 0
            && let Some(et) = element_type_of(elem_ty)
        {
            let f16_packed = is_f16 && matches!(elem_ty, Ty::Float(Float::F32));
            let stride = if f16_packed {
                2
            } else {
                u64::from(et.byte_stride())
            };
            let byte_len = total * stride;
            if self.is_boxed_array(ty) && host_vals.len() == 1 {
                let bytes = out.int(form::Bits::B64, i128::from(byte_len.max(8)));
                let dst_ptr = out.emit(
                    form::Op::System {
                        call: form::System::Allocate,
                        args: vec![bytes],
                    },
                    vec![form::Type::Address],
                )[0];
                let blen = out.int(form::Bits::B64, i128::from(byte_len));
                let free_flag = out.int(form::Bits::B8, i128::from(u8::from(free_after)));
                let ok = self.call_runtime(
                    out,
                    Runtime::GpuDownload,
                    vec![handle, dst_ptr, blen, free_flag],
                    vec![form::Type::Int(form::Bits::B8)],
                )[0];

                let gpu_blk = out.new_block();
                let cpu_blk = out.new_block();
                let done_blk = out.new_block();
                let done_param = out.fresh(form::Type::Address);
                out.blocks[done_blk].params = vec![done_param];
                out.switch_to(ok, vec![cpu_blk, gpu_blk]);

                out.current = gpu_blk;
                let gpu_out_ptr = if f16_packed {
                    self.unpack_f16_ptr_to_f32_array(out, dst_ptr, ty, total)
                        .and_then(|v| v.into_iter().next())
                        .unwrap_or(host_vals[0])
                } else {
                    let elem_scalars = self.scalars(elem_ty);
                    let (_, native_stride) = form::element(&elem_scalars);
                    if native_stride == stride {
                        dst_ptr
                    } else {
                        let (narrow_ptr, _, _) = self.alloc_boxed_array(out, elem_ty, total);
                        Self::copy_gpu_narrow_loop(
                            out,
                            dst_ptr,
                            narrow_ptr,
                            total,
                            stride,
                            et.scalar_type(),
                            elem_scalars[0],
                            native_stride,
                            0,
                        );
                        narrow_ptr
                    }
                };
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: vec![gpu_out_ptr],
                });

                out.current = cpu_blk;
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: vec![host_vals[0]],
                });

                out.current = done_blk;
                return vec![done_param];
            }
            if host_vals.len() == total as usize {
                let dst_frame = out.emit(
                    form::Op::Frame {
                        bytes: byte_len.max(8),
                    },
                    vec![form::Type::Address],
                )[0];
                let blen = out.int(form::Bits::B64, i128::from(byte_len));
                let free_flag = out.int(form::Bits::B8, i128::from(u8::from(free_after)));
                let ok = self.call_runtime(
                    out,
                    Runtime::GpuDownload,
                    vec![handle, dst_frame, blen, free_flag],
                    vec![form::Type::Int(form::Bits::B8)],
                )[0];

                let gpu_blk = out.new_block();
                let cpu_blk = out.new_block();
                let done_blk = out.new_block();
                let done_params: Vec<form::Value> = host_vals
                    .iter()
                    .map(|&v| out.fresh(out.types[v.0]))
                    .collect();
                out.blocks[done_blk].params = done_params.clone();
                out.switch_to(ok, vec![cpu_blk, gpu_blk]);

                out.current = gpu_blk;
                let gpu_vals = if f16_packed {
                    self.unpack_f16_ptr_to_f32_array(out, dst_frame, ty, total)
                        .unwrap_or_else(|| host_vals.to_vec())
                } else {
                    let want_ty = et.scalar_type();
                    let mut vals = Vec::with_capacity(host_vals.len());
                    for (i, &hv) in host_vals.iter().enumerate() {
                        let addr = out.moved(dst_frame, (i as u64) * stride);
                        let mut loaded = out.emit(
                            form::Op::Load {
                                ty: want_ty,
                                address: addr,
                            },
                            vec![want_ty],
                        )[0];
                        if let form::Type::Int(want_b) = out.types[hv.0]
                            && want_b.count() < 32
                        {
                            loaded = out
                                .emit(form::Op::Narrow(loaded), vec![form::Type::Int(want_b)])[0];
                        }
                        vals.push(loaded);
                    }
                    vals
                };
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: gpu_vals,
                });

                out.current = cpu_blk;
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: host_vals.to_vec(),
                });

                out.current = done_blk;
                return done_params;
            }
        }
        host_vals.to_vec()
    }

    /// Lowers `std.gpu.download(take buf)` so persistent device buffers read
    /// back from GPU memory and free their device handle (falling back cleanly
    /// to host values when `handle == 0`).
    pub(super) fn gpu_download_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        _instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 1 {
            return None;
        }
        let (buf_ty, raw_buf_scalars) = self.expr(out, &call.args[0].value, env);
        let buf_scalars = self.open(out, &buf_ty, &raw_buf_scalars);
        if buf_scalars.is_empty() {
            return None;
        }
        let handle = buf_scalars[0];
        let host_vals = &buf_scalars[1..];
        let vals = self.download_gpu_values(out, handle, gives, host_vals, true, false);
        Some((gives.clone(), vals))
    }

    /// Lowers `std.gpu.run(mut buf) { w -> (next, result) }` keeping `buf`
    /// resident in device memory across iterations of host loops.
    pub(super) fn gpu_run_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        _instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 2 {
            return None;
        }
        let Expr::Name { name: buf_name, .. } = &call.args[0].value else {
            return None;
        };
        let Expr::Lambda(lambda) = &call.args[1].value else {
            return None;
        };
        if lambda.params.len() != 1 {
            return None;
        }
        let buf_at = out.find(buf_name)?;
        let buf_ty = out.names()[buf_at].ty.clone();
        let Ty::Struct(_, ref t_args) = buf_ty else {
            return None;
        };
        let inner_ty = t_args.first()?.clone();
        let raw_buf_vals = out.read(buf_at);
        let buf_vals = self.open(out, &buf_ty, &raw_buf_vals);
        if buf_vals.is_empty() {
            return None;
        }
        let old_handle = buf_vals[0];
        let old_host_vals = buf_vals[1..].to_vec();
        let inner_scalar_count = old_host_vals.len();

        let saved_names_len = out.names().len();
        let saved_gpu_handles = std::mem::take(&mut out.gpu_handles);
        let saved_gpu_f16_handles = std::mem::take(&mut out.gpu_f16_handles);
        let prev_resident = self.resident_for_addr;
        let saved_temps = std::mem::take(&mut self.gpu_run_temp_handles);

        let w_name = &lambda.params[0].0;
        out.define(w_name, inner_ty.clone(), old_host_vals);
        out.gpu_handles.insert(w_name.clone(), old_handle);

        let given_back = call.args[0].given_back;
        let r_ty = if given_back {
            match gives {
                Ty::Tuple(items) if items.len() == 2 => items[1].clone(),
                _ => Ty::Nothing,
            }
        } else {
            gives.clone()
        };

        self.in_device += 1;
        self.last_gpu_handle = None;

        let (next_vals, result_vals, kept_handle) = if let Some((last, init)) =
            lambda.body.split_last()
            && let Stmt::Expr(Expr::Tuple { items, .. }) = last
            && items.len() == 2
        {
            // Lower statements preceding the returned `(next, result)` tuple.
            // Only a top-level `x = for ...` binding may keep its output
            // resident on the GPU; any host read of `x` will materialize it
            // via `OP_DOWNLOAD_PEEK`.
            for stmt in init {
                self.resident_for_addr = match stmt {
                    Stmt::Define {
                        value: rhs @ Expr::For(_),
                        ..
                    } => Some(addr(rhs)),
                    _ => None,
                };
                let _ = self.block(out, std::slice::from_ref(stmt), env);
                self.resident_for_addr = None;
            }

            // Lower `items[0]` (the updated buffer value), preserving its GPU
            // handle without downloading it to the host.
            let (next_vals, item0_handle) = match &items[0] {
                Expr::Name { name, .. } if out.find(name).is_some() => {
                    let at = out.find(name).expect("checked");
                    let nty = out.names()[at].ty.clone();
                    let nraw = out.read(at);
                    let nvals = self.held_as(out, &nty, &inner_ty, nraw);
                    (nvals, out.gpu_handles.get(name).copied())
                }
                Expr::For(_) => {
                    self.resident_for_addr = Some(addr(&items[0]));
                    self.last_gpu_handle = None;
                    let (nty, nraw) = self.expr(out, &items[0], env);
                    self.resident_for_addr = None;
                    let h = self.last_gpu_handle.take();
                    (self.held_as(out, &nty, &inner_ty, nraw), h)
                }
                _ => {
                    self.resident_for_addr = None;
                    let (nty, nraw) = self.expr(out, &items[0], env);
                    (self.held_as(out, &nty, &inner_ty, nraw), None)
                }
            };

            // Lower `items[1]` (the host return value) with `OUT_INLINE` so it
            // always produces real host values and never clobbers `item0_handle`.
            self.resident_for_addr = None;
            let (res_ty, res_raw) = self.expr(out, &items[1], env);
            let res_vals = self.held_as(out, &res_ty, &r_ty, res_raw);
            (next_vals, res_vals, item0_handle)
        } else {
            self.resident_for_addr = None;
            let raw_pair_vals = self.block(out, &lambda.body, env);
            let pair_ty = Ty::Tuple(vec![inner_ty.clone(), r_ty]);
            let pair_vals = self.open(out, &pair_ty, &raw_pair_vals);
            if pair_vals.len() < inner_scalar_count {
                self.in_device -= 1;
                self.resident_for_addr = prev_resident;
                self.last_gpu_handle = None;
                out.names_mut().truncate(saved_names_len);
                out.gpu_handles = saved_gpu_handles;
                out.gpu_f16_handles = saved_gpu_f16_handles;
                self.gpu_run_temp_handles = saved_temps;
                return None;
            }
            (
                pair_vals[..inner_scalar_count].to_vec(),
                pair_vals[inner_scalar_count..].to_vec(),
                None,
            )
        };

        self.in_device -= 1;
        self.resident_for_addr = prev_resident;
        self.last_gpu_handle = None;

        // Free any intermediate resident GPU buffers created during this step,
        // and free `old_handle` if replaced by a new buffer.
        let temps = std::mem::replace(&mut self.gpu_run_temp_handles, saved_temps);
        for h in temps {
            if Some(h) != kept_handle {
                let _ = self.call_runtime(out, Runtime::GpuFree, vec![h], Vec::new());
            }
        }
        if Some(old_handle) != kept_handle {
            let _ = self.call_runtime(out, Runtime::GpuFree, vec![old_handle], Vec::new());
        }

        let new_handle = if let Some(h) = kept_handle {
            h
        } else if let Some((elem_ty, total)) = inner_ty.elements()
            && total > 0
            && let Some(et) = element_type_of(elem_ty)
        {
            let stride = u64::from(et.byte_stride());
            let byte_len = total * stride;
            let frame_opt = if self.is_boxed_array(&inner_ty) && next_vals.len() == 1 {
                let elem_scalars = self.scalars(elem_ty);
                let (_, native_stride) = form::element(&elem_scalars);
                let ptr = if native_stride == stride {
                    next_vals[0]
                } else {
                    Self::copy_boxed_to_gpu_buf(
                        out,
                        next_vals[0],
                        total,
                        elem_scalars[0],
                        native_stride,
                        et,
                    )
                };
                Some(ptr)
            } else if next_vals.len() == total as usize {
                Some(Self::store_gpu_values_to_frame(out, &next_vals, et).0)
            } else {
                None
            };
            if let Some(frame) = frame_opt {
                let blen = out.int(form::Bits::B64, i128::from(byte_len));
                self.call_runtime(
                    out,
                    Runtime::GpuUpload,
                    vec![frame, blen],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0]
            } else {
                out.int(form::Bits::B64, 0)
            }
        } else {
            out.int(form::Bits::B64, 0)
        };

        out.names_mut().truncate(saved_names_len);
        out.gpu_handles = saved_gpu_handles;
        out.gpu_f16_handles = saved_gpu_f16_handles;

        let mut new_buf_vals = Vec::with_capacity(1 + next_vals.len());
        new_buf_vals.push(new_handle);
        new_buf_vals.extend(next_vals);
        let closed_buf = self.close(out, &buf_ty, new_buf_vals);

        if given_back {
            let mut combined = closed_buf;
            combined.extend(result_vals);
            Some((gives.clone(), combined))
        } else {
            out.assign(buf_at, closed_buf);
            Some((gives.clone(), result_vals))
        }
    }

    /// Packs `[n]f32` values (boxed or unboxed) into `[n]u16` half-precision values
    /// and returns `(packed_ptr, packed_vals)` where `packed_ptr` points to `n * 2`
    /// contiguous bytes of IEEE 754 binary16 bit patterns.
    fn pack_f32_array_to_f16(
        &mut self,
        out: &mut Out<'a>,
        f32_ty: &Ty,
        f32_vals: &[form::Value],
        packed_ty: &Ty,
        total: u64,
    ) -> Option<(form::Value, Vec<form::Value>)> {
        let src_ptr = if self.is_boxed_array(f32_ty) && f32_vals.len() == 1 {
            f32_vals[0]
        } else if f32_vals.len() == total as usize {
            Self::store_gpu_values_to_frame(out, f32_vals, ElementType::F32).0
        } else {
            return None;
        };
        let byte_len = total * 2;
        if self.is_boxed_array(packed_ty) {
            let (packed_elem, _) = packed_ty.elements()?;
            let (dst_ptr, _, _) = self.alloc_boxed_array(out, packed_elem, total);
            self.copy_f32_to_f16_loop(out, src_ptr, dst_ptr, total, 4);
            Some((dst_ptr, vec![dst_ptr]))
        } else {
            let dst_frame = out.emit(
                form::Op::Frame {
                    bytes: byte_len.max(8),
                },
                vec![form::Type::Address],
            )[0];
            self.copy_f32_to_f16_loop(out, src_ptr, dst_frame, total, 4);
            let mut vals = Vec::with_capacity(total as usize);
            for i in 0..total {
                let a = out.moved(dst_frame, i * 2);
                vals.push(
                    out.emit(
                        form::Op::Load {
                            ty: form::Type::Int(form::Bits::B16),
                            address: a,
                        },
                        vec![form::Type::Int(form::Bits::B16)],
                    )[0],
                );
            }
            Some((dst_frame, vals))
        }
    }

    /// Unpacks `[n]u16` half-precision values (from a contiguous `u16` buffer `src_ptr`)
    /// into `[n]f32` values matching `f32_ty` (boxed or unboxed).
    fn unpack_f16_ptr_to_f32_array(
        &mut self,
        out: &mut Out<'a>,
        src_ptr: form::Value,
        f32_ty: &Ty,
        total: u64,
    ) -> Option<Vec<form::Value>> {
        let (f32_elem, _) = f32_ty.elements()?;
        if self.is_boxed_array(f32_ty) {
            let (dst_ptr, _, stride) = self.alloc_boxed_array(out, f32_elem, total);
            self.copy_f16_to_f32_loop(out, src_ptr, dst_ptr, total, stride, 0);
            Some(vec![dst_ptr])
        } else {
            let dst_frame = out.emit(
                form::Op::Frame {
                    bytes: (total * 4).max(8),
                },
                vec![form::Type::Address],
            )[0];
            self.copy_f16_to_f32_loop(out, src_ptr, dst_frame, total, 4, 0);
            let mut vals = Vec::with_capacity(total as usize);
            for i in 0..total {
                let a = out.moved(dst_frame, i * 4);
                vals.push(
                    out.emit(
                        form::Op::Load {
                            ty: form::Type::Float(form::FloatBits::F32),
                            address: a,
                        },
                        vec![form::Type::Float(form::FloatBits::F32)],
                    )[0],
                );
            }
            Some(vals)
        }
    }

    /// Lowers `std.gpu.upload_f16(values: [n]f32) -> HalfBuffer[[n]u16]`, packing
    /// into 2-byte `f16` storage and uploading to persistent GPU memory.
    pub(super) fn gpu_upload_f16_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        _instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 1 {
            return None;
        }
        let Ty::Struct(_, ref t_args) = *gives else {
            return None;
        };
        let packed_ty = t_args.first()?.clone();
        let (_, total) = packed_ty.elements()?;
        if total == 0 {
            return None;
        }
        let (val_ty, val_scalars) = self.expr(out, &call.args[0].value, env);
        let (packed_ptr, packed_vals) =
            self.pack_f32_array_to_f16(out, &val_ty, &val_scalars, &packed_ty, total)?;
        let blen = out.int(form::Bits::B64, i128::from(total * 2));
        let handle = self.call_runtime(
            out,
            Runtime::GpuUpload,
            vec![packed_ptr, blen],
            vec![form::Type::Int(form::Bits::B64)],
        )[0];
        let mut out_vals = Vec::with_capacity(1 + packed_vals.len());
        out_vals.push(handle);
        out_vals.extend(packed_vals);
        let closed = self.close(out, gives, out_vals);
        Some((gives.clone(), closed))
    }

    /// Lowers `std.gpu.download_f16(take buf: HalfBuffer[[n]u16]) -> [n]f32`,
    /// reading back half-precision bytes from GPU memory (or host fallback) and
    /// unpacking to `f32`.
    pub(super) fn gpu_download_f16_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        _instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 1 {
            return None;
        }
        let (buf_ty, raw_buf_scalars) = self.expr(out, &call.args[0].value, env);
        let Ty::Struct(_, ref t_args) = buf_ty else {
            return None;
        };
        let packed_ty = t_args.first()?.clone();
        let (_, total) = packed_ty.elements()?;
        if total == 0 {
            return None;
        }
        let buf_scalars = self.open(out, &buf_ty, &raw_buf_scalars);
        if buf_scalars.is_empty() {
            return None;
        }
        let handle = buf_scalars[0];
        let host_packed = &buf_scalars[1..];
        let byte_len = total * 2;
        let dst_ptr = if self.is_boxed_array(&packed_ty) {
            let bytes = out.int(form::Bits::B64, i128::from(byte_len.max(8)));
            out.emit(
                form::Op::System {
                    call: form::System::Allocate,
                    args: vec![bytes],
                },
                vec![form::Type::Address],
            )[0]
        } else {
            out.emit(
                form::Op::Frame {
                    bytes: byte_len.max(8),
                },
                vec![form::Type::Address],
            )[0]
        };
        let blen = out.int(form::Bits::B64, i128::from(byte_len));
        let free_flag = out.int(form::Bits::B8, 1);
        let ok = self.call_runtime(
            out,
            Runtime::GpuDownload,
            vec![handle, dst_ptr, blen, free_flag],
            vec![form::Type::Int(form::Bits::B8)],
        )[0];

        let gpu_blk = out.new_block();
        let cpu_blk = out.new_block();
        let done_blk = out.new_block();
        let done_ptr = out.fresh(form::Type::Address);
        out.blocks[done_blk].params = vec![done_ptr];
        out.switch_to(ok, vec![cpu_blk, gpu_blk]);

        out.current = gpu_blk;
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: done_blk,
            args: vec![dst_ptr],
        });

        out.current = cpu_blk;
        let host_ptr = if self.is_boxed_array(&packed_ty) && host_packed.len() == 1 {
            host_packed[0]
        } else {
            let frame = out.emit(
                form::Op::Frame {
                    bytes: byte_len.max(8),
                },
                vec![form::Type::Address],
            )[0];
            for (i, &v) in host_packed.iter().enumerate() {
                let a = out.moved(frame, (i as u64) * 2);
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B16),
                        address: a,
                        value: v,
                    },
                    Vec::new(),
                );
            }
            frame
        };
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: done_blk,
            args: vec![host_ptr],
        });

        out.current = done_blk;
        let unpacked = self.unpack_f16_ptr_to_f32_array(out, done_ptr, gives, total)?;
        Some((gives.clone(), unpacked))
    }

    /// Lowers `std.gpu.run_f16(mut buf) { w -> (next, result) }`, executing the
    /// body in `f16` GPU device mode (`in_f16_device > 0`) so tiled GEMM kernels
    /// dispatch native `half`/`f16` storage with `f32` accumulation.
    pub(super) fn gpu_run_f16_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        _instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 2 {
            return None;
        }
        let Expr::Name { name: buf_name, .. } = &call.args[0].value else {
            return None;
        };
        let Expr::Lambda(lambda) = &call.args[1].value else {
            return None;
        };
        if lambda.params.len() != 1 {
            return None;
        }
        let buf_at = out.find(buf_name)?;
        let buf_ty = out.names()[buf_at].ty.clone();
        let Ty::Struct(_, ref t_args) = buf_ty else {
            return None;
        };
        let packed_ty = t_args.first()?.clone();
        let (_, total) = packed_ty.elements()?;
        if total == 0 {
            return None;
        }
        let f32_ty = Ty::Array(vec![Ty::Float(Float::F32)], total);
        let raw_buf_vals = out.read(buf_at);
        let buf_vals = self.open(out, &buf_ty, &raw_buf_vals);
        if buf_vals.is_empty() {
            return None;
        }
        let old_handle = buf_vals[0];
        let old_packed = &buf_vals[1..];
        let byte_len = total * 2;
        let old_packed_ptr = if self.is_boxed_array(&packed_ty) && old_packed.len() == 1 {
            old_packed[0]
        } else {
            let frame = out.emit(
                form::Op::Frame {
                    bytes: byte_len.max(8),
                },
                vec![form::Type::Address],
            )[0];
            for (i, &v) in old_packed.iter().enumerate() {
                let a = out.moved(frame, (i as u64) * 2);
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B16),
                        address: a,
                        value: v,
                    },
                    Vec::new(),
                );
            }
            frame
        };
        let old_host_f32 = self.unpack_f16_ptr_to_f32_array(out, old_packed_ptr, &f32_ty, total)?;
        let f32_scalar_count = old_host_f32.len();

        let saved_names_len = out.names().len();
        let saved_gpu_handles = std::mem::take(&mut out.gpu_handles);
        let saved_gpu_f16_handles = std::mem::take(&mut out.gpu_f16_handles);
        let prev_resident = self.resident_for_addr;
        let saved_temps = std::mem::take(&mut self.gpu_run_temp_handles);

        let w_name = &lambda.params[0].0;
        out.define(w_name, f32_ty.clone(), old_host_f32);
        out.gpu_handles.insert(w_name.clone(), old_handle);
        out.gpu_f16_handles.insert(w_name.clone());

        let given_back = call.args[0].given_back;
        let r_ty = if given_back {
            match gives {
                Ty::Tuple(items) if items.len() == 2 => items[1].clone(),
                _ => Ty::Nothing,
            }
        } else {
            gives.clone()
        };

        self.in_device += 1;
        self.in_f16_device += 1;
        self.last_gpu_handle = None;

        let (next_f32_vals, result_vals) = if let Some((last, init)) = lambda.body.split_last()
            && let Stmt::Expr(Expr::Tuple { items, .. }) = last
            && items.len() == 2
        {
            for stmt in init {
                self.resident_for_addr = None;
                let _ = self.block(out, std::slice::from_ref(stmt), env);
            }
            self.resident_for_addr = None;
            let (nty, nraw) = self.expr(out, &items[0], env);
            let next_vals = self.held_as(out, &nty, &f32_ty, nraw);
            let (res_ty, res_raw) = self.expr(out, &items[1], env);
            let res_vals = self.held_as(out, &res_ty, &r_ty, res_raw);
            (next_vals, res_vals)
        } else {
            self.resident_for_addr = None;
            let raw_pair_vals = self.block(out, &lambda.body, env);
            let pair_ty = Ty::Tuple(vec![f32_ty.clone(), r_ty]);
            let pair_vals = self.open(out, &pair_ty, &raw_pair_vals);
            if pair_vals.len() < f32_scalar_count {
                self.in_f16_device -= 1;
                self.in_device -= 1;
                self.resident_for_addr = prev_resident;
                self.last_gpu_handle = None;
                out.names_mut().truncate(saved_names_len);
                out.gpu_handles = saved_gpu_handles;
                out.gpu_f16_handles = saved_gpu_f16_handles;
                self.gpu_run_temp_handles = saved_temps;
                return None;
            }
            (
                pair_vals[..f32_scalar_count].to_vec(),
                pair_vals[f32_scalar_count..].to_vec(),
            )
        };

        self.in_f16_device -= 1;
        self.in_device -= 1;
        self.resident_for_addr = prev_resident;
        self.last_gpu_handle = None;

        let temps = std::mem::replace(&mut self.gpu_run_temp_handles, saved_temps);
        for h in temps {
            let _ = self.call_runtime(out, Runtime::GpuFree, vec![h], Vec::new());
        }
        let _ = self.call_runtime(out, Runtime::GpuFree, vec![old_handle], Vec::new());

        let (next_packed_ptr, next_packed_vals) =
            self.pack_f32_array_to_f16(out, &f32_ty, &next_f32_vals, &packed_ty, total)?;
        let blen = out.int(form::Bits::B64, i128::from(byte_len));
        let new_handle = self.call_runtime(
            out,
            Runtime::GpuUpload,
            vec![next_packed_ptr, blen],
            vec![form::Type::Int(form::Bits::B64)],
        )[0];

        out.names_mut().truncate(saved_names_len);
        out.gpu_handles = saved_gpu_handles;
        out.gpu_f16_handles = saved_gpu_f16_handles;

        let mut new_buf_vals = Vec::with_capacity(1 + next_packed_vals.len());
        new_buf_vals.push(new_handle);
        new_buf_vals.extend(next_packed_vals);
        let closed_buf = self.close(out, &buf_ty, new_buf_vals);

        if given_back {
            let mut combined = closed_buf;
            combined.extend(result_vals);
            Some((gives.clone(), combined))
        } else {
            out.assign(buf_at, closed_buf);
            Some((gives.clone(), result_vals))
        }
    }

    /// Maps a fixed-size scalar Smith type (float, integer, or fieldless enum such as `bool`)
    /// to its GPU storage buffer [`ElementType`].
    fn gpu_element_type(&self, ty: &Ty) -> Option<ElementType> {
        if let Some(et) = element_type_of(ty) {
            return Some(et);
        }
        if matches!(ty, Ty::Enum(..)) {
            let scalars = self.scalars(ty);
            if scalars.len() == 1
                && let form::Type::Int(bits) = scalars[0]
                && bits.count() <= 32
            {
                return Some(ElementType::U32);
            }
        }
        None
    }

    /// Narrows a 32-bit loaded GPU storage scalar to its native narrower integer/enum
    /// width when `ty` lowers to an integer narrower than 32 bits (e.g. `u8`, `u16`, `bool`).
    fn narrow_gpu_loaded_scalar(
        &self,
        kout: &mut Out<'a>,
        ty: &Ty,
        loaded: form::Value,
    ) -> form::Value {
        let scalars = self.scalars(ty);
        if scalars.len() == 1
            && let form::Type::Int(bits) = scalars[0]
            && bits.count() < 32
        {
            return kout.emit(form::Op::Narrow(loaded), vec![form::Type::Int(bits)])[0];
        }
        loaded
    }

    /// Lowers element-wise array arithmetic (`a + b`, `a - b`, `-a`, `a * k`,
    /// `k * a`, `a / k`) on CPU and inside `with device(gpu)` (MSL & SPIR-V).
    pub(super) fn array_operation(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        (op, left, right, op_pos): (ArithOp, &'a Expr, &'a Expr, Pos),
        ty: Ty,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let unary = crate::check::numbers_and_operators::is_negation(op, left, op_pos);
        let float_bin = match op {
            ArithOp::Add => form::FloatBinary::Add,
            ArithOp::Sub => form::FloatBinary::Sub,
            ArithOp::Mul => form::FloatBinary::Mul,
            ArithOp::Div => form::FloatBinary::Div,
            _ => unreachable!("checked"),
        };

        // Evaluate operands once on the host/device so nested expressions like
        // `a + 0.5 * b` never double-evaluate in GPU/CPU fallback paths.
        let (lhs_op, rhs_op) = if unary {
            let r = self.eval_ew_operand(out, right, env);
            (None, r)
        } else {
            let l = self.eval_ew_operand(out, left, env);
            let r = self.eval_ew_operand(out, right, env);
            (Some(l), r)
        };

        let vals =
            self.lower_ew_array_op(out, expr, &ty, unary, float_bin, lhs_op.as_ref(), &rhs_op);
        (ty, vals)
    }

    /// Lowers fieldwise arithmetic on a struct with `derive Vector` (`a + b`,
    /// `a - b`, `-a`, `k * a`, `a * k`, `a / k`), recursing across nested
    /// `Vector` structs, float arrays/matrices (on CPU and GPU), and float scalars.
    pub(super) fn vector_operation(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        (op, left, right, op_pos): (ArithOp, &'a Expr, &'a Expr, Pos),
        ty: Ty,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let unary = crate::check::numbers_and_operators::is_negation(op, left, op_pos);
        let float_bin = match op {
            ArithOp::Add => form::FloatBinary::Add,
            ArithOp::Sub => form::FloatBinary::Sub,
            ArithOp::Mul => form::FloatBinary::Mul,
            ArithOp::Div => form::FloatBinary::Div,
            _ => unreachable!("checked"),
        };
        let (lhs, rhs) = if unary {
            let (r_ty, r_vals) = self.expr(out, right, env);
            (None, (r_ty, r_vals))
        } else {
            let l = self.expr(out, left, env);
            let r = self.expr(out, right, env);
            (Some(l), r)
        };
        let vals = self.lower_vector_field_op(
            out,
            expr,
            &ty,
            unary,
            float_bin,
            lhs.as_ref().map(|(t, v)| (t, v.as_slice())),
            (&rhs.0, rhs.1.as_slice()),
        );
        (ty, vals)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_vector_field_op(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        ty: &Ty,
        unary: bool,
        float_bin: form::FloatBinary,
        lhs: Option<(&Ty, &[form::Value])>,
        rhs: (&Ty, &[form::Value]),
    ) -> Vec<form::Value> {
        match ty {
            Ty::Float(_) => {
                if unary {
                    vec![out.float_negate(rhs.1[0])]
                } else {
                    let (_, lv) = lhs.expect("binary op has lhs");
                    vec![out.float_binary(float_bin, lv[0], rhs.1[0])]
                }
            }
            Ty::Array(..) | Ty::Matrix(..) => {
                let lhs_op = lhs.map(|(t, v)| EwOperand {
                    name: None,
                    ty: t.clone(),
                    values: v.to_vec(),
                    home: None,
                });
                let rhs_op = EwOperand {
                    name: None,
                    ty: rhs.0.clone(),
                    values: rhs.1.to_vec(),
                    home: None,
                };
                self.lower_ew_array_op(out, expr, ty, unary, float_bin, lhs_op.as_ref(), &rhs_op)
            }
            Ty::Struct(s, args) => {
                let fields: Vec<Ty> = self.typed.defs.fields[*s]
                    .iter()
                    .map(|f| f.subst(args))
                    .collect();
                let mut result = Vec::new();
                let mut l_off = 0usize;
                let mut r_off = 0usize;
                for ft in &fields {
                    let n = self.scalars(ft).len();
                    let l_slice = lhs.map(|(lt, lv)| {
                        if matches!(lt, Ty::Float(_)) {
                            (lt, lv)
                        } else {
                            let s = &lv[l_off..l_off + n];
                            l_off += n;
                            (ft, s)
                        }
                    });
                    let r_slice = if matches!(rhs.0, Ty::Float(_)) {
                        rhs
                    } else {
                        let s = &rhs.1[r_off..r_off + n];
                        r_off += n;
                        (ft, s)
                    };
                    result.extend(
                        self.lower_vector_field_op(
                            out, expr, ft, unary, float_bin, l_slice, r_slice,
                        ),
                    );
                }
                result
            }
            _ => unreachable!("checked Vector field"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_ew_array_op(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        ty: &Ty,
        unary: bool,
        float_bin: form::FloatBinary,
        lhs_op: Option<&EwOperand>,
        rhs_op: &EwOperand,
    ) -> Vec<form::Value> {
        let (_, size) = ty.elements().expect("checked");
        if size == 0 {
            return Vec::new();
        }
        let saved_names_len = out.names().len();
        let extracted_spec = if self.in_device > 0
            && !self.in_comptime
            && !self.in_gpu_kernel
            && self.skip_for_addr != Some(addr(expr))
        {
            match self.extract_ew_arith_kernel(out, ty, unary, float_bin, lhs_op, rhs_op) {
                Ok(spec) => Some(spec),
                Err(reason) => {
                    self.errors.push(Error::new(
                        expr.pos(),
                        format!(
                            "cannot compile element-wise array operation to GPU kernel: {reason}"
                        ),
                    ));
                    None
                }
            }
        } else {
            None
        };

        if let Some(ref spec) = extracted_spec {
            if let Some(kernels) = self.gpu_kernels.as_mut() {
                kernels.push((spec.clone(), expr.pos()));
            }
            let (_, vals) = self.dispatch_ew_gpu_or_cpu(out, expr, ty, spec, |this, out, home| {
                this.lower_ew_arith_cpu(out, ty, Some(home), unary, float_bin, lhs_op, rhs_op);
            });
            out.names_mut().truncate(saved_names_len);
            return vals;
        }
        out.names_mut().truncate(saved_names_len);

        self.lower_ew_arith_cpu(out, ty, None, unary, float_bin, lhs_op, rhs_op)
    }

    /// Lowers `map(f, v)` on CPU and inside `with device(gpu)` (MSL & SPIR-V).
    pub(super) fn map_call(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a crate::parser::Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let (_, size) = ty.elements().expect("checked");
        if size == 0 {
            return (ty.clone(), Vec::new());
        }
        let fn_arg = &call.args[0].value;
        let arr_arg = &call.args[1].value;
        let callee = self.resolve_map_callee(out, call, fn_arg, env);
        let arr_op = self.eval_ew_operand(out, arr_arg, env);

        let saved_names_len = out.names().len();
        let extracted_spec = if self.in_device > 0
            && !self.in_comptime
            && !self.in_gpu_kernel
            && self.skip_for_addr != Some(addr(expr))
        {
            match self.extract_ew_map_kernel(out, &ty, &callee, &arr_op) {
                Ok(spec) => Some(spec),
                Err(reason) => {
                    self.errors.push(Error::new(
                        expr.pos(),
                        format!("cannot compile `map` to GPU kernel: {reason}"),
                    ));
                    None
                }
            }
        } else {
            None
        };

        if let Some(ref spec) = extracted_spec {
            if let Some(kernels) = self.gpu_kernels.as_mut() {
                kernels.push((spec.clone(), expr.pos()));
            }
            let result = self.dispatch_ew_gpu_or_cpu(out, expr, &ty, spec, |this, out, home| {
                this.lower_ew_map_cpu(out, &ty, Some(home), &callee, &arr_op);
            });
            out.names_mut().truncate(saved_names_len);
            return result;
        }
        out.names_mut().truncate(saved_names_len);

        let vals = self.lower_ew_map_cpu(out, &ty, None, &callee, &arr_op);
        (ty, vals)
    }

    fn resolve_map_callee(
        &mut self,
        out: &mut Out<'a>,
        call: &'a crate::parser::Call,
        fn_arg: &'a Expr,
        env: &[Ty],
    ) -> Func<'a> {
        if let Some(&f_idx) = self.typed.fn_values.get(&addr(fn_arg)) {
            let args: Vec<Ty> = self
                .typed
                .type_args
                .get(&addr(call))
                .map(|a| a.iter().map(|t| t.subst(env)).collect())
                .unwrap_or_default();
            return Func::Named(Instance {
                template: Template::Free(f_idx),
                args,
            });
        }
        match fn_arg {
            Expr::Lambda(l) => Func::Lambda(l, out.at, env.to_vec()),
            Expr::Name { name, .. } => {
                if let Some(at) = out.find(name) {
                    if let Some(func) = out.names()[at].func.clone() {
                        return func;
                    }
                    if let Ty::Named(g) = out.names()[at].ty {
                        return Func::Named(Instance {
                            template: Template::Free(g),
                            args: Vec::new(),
                        });
                    }
                }
                unreachable!("checked map callee")
            }
            _ => {
                if let Ty::Named(g) = self.typed.type_of(fn_arg, env) {
                    self.expr(out, fn_arg, env);
                    return Func::Named(Instance {
                        template: Template::Free(g),
                        args: Vec::new(),
                    });
                }
                unreachable!("checked map callee")
            }
        }
    }

    fn eval_ew_operand(&mut self, out: &mut Out<'a>, expr: &'a Expr, env: &[Ty]) -> EwOperand {
        if let Expr::Name { name, .. } = expr
            && let Some(at) = out.find(name)
        {
            let b = &out.names()[at];
            let ty = b.ty.clone();
            let home = b.home.clone();
            let values = out.read(at);
            return EwOperand {
                name: Some(name.clone()),
                ty,
                values,
                home,
            };
        }
        let (ty, values) = self.expr(out, expr, env);
        EwOperand {
            name: None,
            ty,
            values,
            home: None,
        }
    }

    fn bind_ew_gpu_input(
        &self,
        out: &mut Out<'a>,
        kout: &mut Out<'a>,
        inputs: &mut Vec<BufferBinding>,
        gid: form::Value,
        op: &EwOperand,
        temp_name: &str,
    ) -> Result<form::Value, String> {
        let binding_name = match &op.name {
            Some(n) => n.clone(),
            None => {
                out.define(temp_name, op.ty.clone(), op.values.clone());
                temp_name.to_string()
            }
        };
        if let Some((in_elem, in_size)) = op.ty.elements() {
            let Some(in_et) = self.gpu_element_type(in_elem) else {
                let desc = self.typed.defs.describe(in_elem, &Scope::default());
                return Err(format!("unsupported GPU array element type `{desc}`"));
            };
            let in_shape = match &op.ty {
                Ty::Matrix(_, s) => s.iter().map(|&n| n as u32).collect(),
                _ => vec![in_size as u32],
            };
            let binding = inputs.len() as u32;
            inputs.push(BufferBinding {
                binding,
                name: binding_name,
                element: in_et,
                len: in_size as u32,
                shape: in_shape,
                writable: false,
            });
            let buf_addr = add_kernel_param(kout, form::Type::Address);
            let place = kout.resize(false, gid, form::Bits::B64);
            let stride = kout.int(form::Bits::B64, i128::from(in_et.byte_stride()));
            let offset = kout.binary(form::Binary::Mul, place, stride);
            let elem_addr = kout.binary(form::Binary::Add, buf_addr, offset);
            let loaded = kout.emit(
                form::Op::Load {
                    ty: in_et.scalar_type(),
                    address: elem_addr,
                },
                vec![in_et.scalar_type()],
            )[0];
            Ok(self.narrow_gpu_loaded_scalar(kout, in_elem, loaded))
        } else {
            let Some(in_et) = self.gpu_element_type(&op.ty) else {
                let desc = self.typed.defs.describe(&op.ty, &Scope::default());
                return Err(format!("unsupported GPU scalar type `{desc}`"));
            };
            let binding = inputs.len() as u32;
            inputs.push(BufferBinding {
                binding,
                name: binding_name,
                element: in_et,
                len: 1,
                shape: vec![1],
                writable: false,
            });
            let buf_addr = add_kernel_param(kout, form::Type::Address);
            let loaded = kout.emit(
                form::Op::Load {
                    ty: in_et.scalar_type(),
                    address: buf_addr,
                },
                vec![in_et.scalar_type()],
            )[0];
            Ok(self.narrow_gpu_loaded_scalar(kout, &op.ty, loaded))
        }
    }

    fn extract_ew_arith_kernel(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        unary: bool,
        float_bin: form::FloatBinary,
        lhs: Option<&EwOperand>,
        rhs: &EwOperand,
    ) -> Result<KernelSpec, String> {
        let (element, total) = ty.elements().expect("checked");
        let Some(out_et) = self.gpu_element_type(element) else {
            let desc = self.typed.defs.describe(element, &Scope::default());
            return Err(format!("unsupported GPU element type `{desc}`"));
        };
        let shape: Vec<u32> = match ty {
            Ty::Matrix(_, s) => s.iter().map(|&n| n as u32).collect(),
            _ => vec![total as u32],
        };

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;
        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));
        let mut inputs = Vec::new();

        let res = if unary {
            let r_val =
                self.bind_ew_gpu_input(out, &mut kout, &mut inputs, gid, rhs, "__ew_rhs")?;
            kout.float_negate(r_val)
        } else {
            let l_op = lhs.expect("binary op has lhs");
            let l_val =
                self.bind_ew_gpu_input(out, &mut kout, &mut inputs, gid, l_op, "__ew_lhs")?;
            let r_val =
                self.bind_ew_gpu_input(out, &mut kout, &mut inputs, gid, rhs, "__ew_rhs")?;
            kout.float_binary(float_bin, l_val, r_val)
        };
        kout.blocks[kout.current].end = form::End::Return(vec![res]);

        let out_binding = inputs.len() as u32;
        let output = BufferBinding {
            binding: out_binding,
            name: "out".to_string(),
            element: out_et,
            len: total as u32,
            shape: shape.clone(),
            writable: true,
        };
        let kernel_index = self.gpu_kernels.as_ref().map_or(0, Vec::len);
        let name = format!("gpu_ew_{kernel_index}");
        let body_fn = form::Function {
            types: kout.types,
            results: vec![out_et.scalar_type()],
            blocks: kout.blocks,
            cold: false,
            name: name.clone(),
        };
        Ok(KernelSpec {
            name,
            shape,
            total_elements: total as u32,
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs,
            output,
            reduction: ReductionKind::None,
            gemm: None,
            body: body_fn,
        })
    }

    fn extract_ew_map_kernel(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        callee: &Func<'a>,
        arr: &EwOperand,
    ) -> Result<KernelSpec, String> {
        let (out_elem, total) = ty.elements().expect("checked");
        let (in_elem, _) = arr.ty.elements().expect("checked");
        let Some(out_et) = self.gpu_element_type(out_elem) else {
            let desc = self.typed.defs.describe(out_elem, &Scope::default());
            return Err(format!("unsupported GPU element type `{desc}`"));
        };
        let shape: Vec<u32> = match ty {
            Ty::Matrix(_, s) => s.iter().map(|&n| n as u32).collect(),
            _ => vec![total as u32],
        };

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;
        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));
        let mut inputs = Vec::new();
        let elem_val =
            self.bind_ew_gpu_input(out, &mut kout, &mut inputs, gid, arr, "__ew_map_in")?;

        let saved_kernels = self.gpu_kernels.take();
        let prev_in_gpu_kernel = self.in_gpu_kernel;
        self.in_gpu_kernel = true;
        let res_vals = match callee {
            Func::Named(instance) => {
                let prepared = self.copy_for(&mut kout, instance);
                self.finish_call(&mut kout, prepared, vec![elem_val], out_elem)
            }
            Func::Lambda(lambda, _, lenv) => {
                let param_name = &lambda.params[0].0;
                // Bind any free variables captured by the lambda from `out`.
                let mut referenced: HashSet<String> = used_names(&lambda.body)
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                referenced.remove(param_name);
                let mut seen = HashSet::new();
                let mut captured: Vec<Bound<'a>> = Vec::new();
                for b in out.frames[out.at].iter().rev() {
                    if referenced.contains(&b.name) && seen.insert(b.name.clone()) {
                        captured.push(b.clone());
                    }
                }
                captured.reverse();
                for b in captured {
                    if let Some(in_et) = self.gpu_element_type(&b.ty) {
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
                        let loaded = kout.emit(
                            form::Op::Load {
                                ty: in_et.scalar_type(),
                                address: buf_addr,
                            },
                            vec![in_et.scalar_type()],
                        )[0];
                        let val = self.narrow_gpu_loaded_scalar(&mut kout, &b.ty, loaded);
                        kout.define(&b.name, b.ty.clone(), vec![val]);
                    } else {
                        self.in_gpu_kernel = prev_in_gpu_kernel;
                        self.gpu_kernels = saved_kernels;
                        let desc = self.typed.defs.describe(&b.ty, &Scope::default());
                        return Err(format!(
                            "captured variable `{}` has unsupported GPU type `{desc}`",
                            b.name
                        ));
                    }
                }
                kout.define(param_name, in_elem.clone(), vec![elem_val]);
                let gives = self.block(&mut kout, &lambda.body, lenv);
                if let Some(Stmt::Expr(last_expr)) = lambda.body.last() {
                    let given = self.typed.type_of(last_expr, lenv);
                    self.held_as(&mut kout, &given, out_elem, gives)
                } else {
                    gives
                }
            }
            Func::Each(..) => unreachable!("checked map callee"),
        };
        self.in_gpu_kernel = prev_in_gpu_kernel;
        self.gpu_kernels = saved_kernels;

        if res_vals.len() != 1 {
            return Err(format!(
                "GPU `map` kernel must produce a single scalar value, got {}",
                res_vals.len()
            ));
        }
        let mut res_val = res_vals[0];
        let want_ty = out_et.scalar_type();
        if kout.types[res_val.0] != want_ty
            && let (form::Type::Int(src_bits), form::Type::Int(dst_bits)) =
                (kout.types[res_val.0], want_ty)
            && src_bits.count() < dst_bits.count()
        {
            let signed = matches!(out_et, ElementType::I32 | ElementType::I64);
            res_val = kout.emit(
                form::Op::Widen {
                    signed,
                    value: res_val,
                },
                vec![want_ty],
            )[0];
        }
        kout.blocks[kout.current].end = form::End::Return(vec![res_val]);

        let out_binding = inputs.len() as u32;
        let output = BufferBinding {
            binding: out_binding,
            name: "out".to_string(),
            element: out_et,
            len: total as u32,
            shape: shape.clone(),
            writable: true,
        };
        let kernel_index = self.gpu_kernels.as_ref().map_or(0, Vec::len);
        let name = format!("gpu_map_{kernel_index}");
        let body_fn = form::Function {
            types: kout.types,
            results: vec![out_et.scalar_type()],
            blocks: kout.blocks,
            cold: false,
            name: name.clone(),
        };
        Ok(KernelSpec {
            name,
            shape,
            total_elements: total as u32,
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs,
            output,
            reduction: ReductionKind::None,
            gemm: None,
            body: body_fn,
        })
    }

    fn dispatch_ew_gpu_or_cpu<F>(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        ty: &Ty,
        spec: &KernelSpec,
        lower_cpu: F,
    ) -> (Ty, Vec<form::Value>)
    where
        F: FnOnce(&mut Self, &mut Out<'a>, &Home),
    {
        let (element, size) = ty.elements().expect("checked");
        let boxed = self.is_boxed_array(ty);
        let home = if boxed {
            let (frame, scalars, stride) = self.alloc_boxed_array(out, element, size);
            Home {
                frame,
                scalars,
                stride,
                size,
            }
        } else {
            let kinds = self.scalars(element);
            let (places, stride) = form::element(&kinds);
            let frame = out.emit(
                form::Op::Frame {
                    bytes: size * stride,
                },
                vec![form::Type::Address],
            )[0];
            Home {
                frame,
                scalars: kinds.into_iter().zip(places).collect(),
                stride,
                size,
            }
        };

        let bindings_res = self.build_gpu_bindings(out, spec);
        let (bindings_ptr, binding_count) = match bindings_res {
            Ok(b) => b,
            Err(reason) => {
                self.errors.push(Error::new(
                    expr.pos(),
                    format!("cannot bind GPU kernel inputs: {reason}"),
                ));
                lower_cpu(self, out, &home);
                return (
                    ty.clone(),
                    if boxed {
                        vec![home.frame]
                    } else {
                        out.load_array(&home)
                    },
                );
            }
        };
        let (kernel_id, datum_idx) = self.embed_gpu_kernel_blob(spec, expr.pos());
        let elem_stride = u64::from(spec.output.element.byte_stride());
        let out_bytes = u64::from(spec.output.len) * elem_stride;
        let needs_narrow = home.stride != elem_stride;
        let recv_frame = if needs_narrow {
            if boxed {
                let bytes = out.int(form::Bits::B64, i128::from(out_bytes.max(8)));
                out.emit(
                    form::Op::System {
                        call: form::System::Allocate,
                        args: vec![bytes],
                    },
                    vec![form::Type::Address],
                )[0]
            } else {
                out.emit(
                    form::Op::Frame {
                        bytes: out_bytes.max(8),
                    },
                    vec![form::Type::Address],
                )[0]
            }
        } else {
            home.frame
        };
        let kid = out.int(form::Bits::B32, i128::from(kernel_id));
        let blob_addr = out.constant(form::Constant::Data(datum_idx), form::Type::Address);
        let bcount = out.int(form::Bits::B64, i128::from(binding_count));
        let omode = out.int(form::Bits::B32, i128::from(OUT_INLINE));
        let obytes = out.int(form::Bits::B64, i128::from(out_bytes));
        let res = self.call_runtime(
            out,
            Runtime::GpuDispatch,
            vec![
                kid,
                blob_addr,
                bindings_ptr,
                bcount,
                omode,
                recv_frame,
                obytes,
            ],
            vec![
                form::Type::Int(form::Bits::B8),
                form::Type::Int(form::Bits::B64),
            ],
        );
        let ok = res[0];
        let cpu_blk = out.new_block();
        let done_blk = out.new_block();

        if needs_narrow {
            let gpu_blk = out.new_block();
            out.switch_to(ok, vec![cpu_blk, gpu_blk]);

            out.current = gpu_blk;
            let want_ty = spec.output.element.scalar_type();
            if let Some(&(dst_ty, dst_place)) = home.scalars.first() {
                if spec.output.element == ElementType::F16
                    && dst_ty == form::Type::Float(form::FloatBits::F32)
                {
                    self.copy_f16_to_f32_loop(
                        out,
                        recv_frame,
                        home.frame,
                        size,
                        home.stride,
                        dst_place,
                    );
                } else if boxed {
                    Self::copy_gpu_narrow_loop(
                        out,
                        recv_frame,
                        home.frame,
                        size,
                        elem_stride,
                        want_ty,
                        dst_ty,
                        home.stride,
                        dst_place,
                    );
                } else {
                    for k in 0..size {
                        let src_addr = out.moved(recv_frame, k * elem_stride);
                        let mut loaded = out.emit(
                            form::Op::Load {
                                ty: want_ty,
                                address: src_addr,
                            },
                            vec![want_ty],
                        )[0];
                        if dst_ty != want_ty {
                            loaded = out.emit(form::Op::Narrow(loaded), vec![dst_ty])[0];
                        }
                        let dst_addr = out.moved(home.frame, k * home.stride + dst_place);
                        out.emit(
                            form::Op::Store {
                                ty: dst_ty,
                                address: dst_addr,
                                value: loaded,
                            },
                            Vec::new(),
                        );
                    }
                }
            }
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: Vec::new(),
            });
        } else {
            out.switch_to(ok, vec![cpu_blk, done_blk]);
        }

        out.current = cpu_blk;
        let saved_in_device = self.in_device;
        let saved_in_f16 = self.in_f16_device;
        let saved_kernels = self.gpu_kernels.take();
        self.in_device = 0;
        self.in_f16_device = 0;
        lower_cpu(self, out, &home);
        self.in_device = saved_in_device;
        self.in_f16_device = saved_in_f16;
        self.gpu_kernels = saved_kernels;
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: done_blk,
            args: Vec::new(),
        });
        out.current = done_blk;
        (
            ty.clone(),
            if boxed {
                vec![home.frame]
            } else {
                out.load_array(&home)
            },
        )
    }

    fn operand_frame_ptr(
        &mut self,
        out: &mut Out<'a>,
        op: &EwOperand,
    ) -> (form::Value, Vec<(form::Type, u64)>, u64) {
        let (elem, size) = op.ty.elements().expect("array operand");
        if let Some(ref home) = op.home {
            return (home.frame, home.scalars.clone(), home.stride);
        }
        let kinds = self.scalars(elem);
        let (places, stride) = form::element(&kinds);
        let scalars: Vec<(form::Type, u64)> = kinds.into_iter().zip(places).collect();
        if self.is_boxed_array(&op.ty) {
            return (op.values[0], scalars, stride);
        }
        let (frame, _, _) = self.written_to_frame(out, elem, size, &op.values);
        (frame, scalars, stride)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_ew_arith_cpu(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        target_home: Option<&Home>,
        unary: bool,
        float_bin: form::FloatBinary,
        lhs: Option<&EwOperand>,
        rhs: &EwOperand,
    ) -> Vec<form::Value> {
        let (element, size) = ty.elements().expect("checked");
        let boxed = self.is_boxed_array(ty);

        // Fast path for unboxed small arrays when not writing into a GPU fallback frame.
        if !boxed && target_home.is_none() {
            let mut results = Vec::with_capacity(size as usize);
            if unary {
                for i in 0..size as usize {
                    results.push(out.float_negate(rhs.values[i]));
                }
            } else {
                let l = lhs.expect("binary op has lhs");
                let l_is_arr = l.ty.elements().is_some();
                let r_is_arr = rhs.ty.elements().is_some();
                for i in 0..size as usize {
                    let lv = if l_is_arr { l.values[i] } else { l.values[0] };
                    let rv = if r_is_arr {
                        rhs.values[i]
                    } else {
                        rhs.values[0]
                    };
                    results.push(out.float_binary(float_bin, lv, rv));
                }
            }
            return results;
        }

        let owned_home;
        let home = match target_home {
            Some(h) => h,
            None => {
                let (frame, scalars, stride) = self.alloc_boxed_array(out, element, size);
                owned_home = Home {
                    frame,
                    scalars,
                    stride,
                    size,
                };
                &owned_home
            }
        };

        let l_src = lhs.map(|l| {
            if l.ty.elements().is_some() {
                Ok(self.operand_frame_ptr(out, l))
            } else {
                Err(l.values[0])
            }
        });
        let r_src = if rhs.ty.elements().is_some() {
            Ok(self.operand_frame_ptr(out, rhs))
        } else {
            Err(rhs.values[0])
        };

        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(size));
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, limit);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        out.blocks[head].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit_blk,
                    args: Vec::new(),
                },
                form::Jump {
                    block: body_blk,
                    args: Vec::new(),
                },
            ],
        };

        out.current = body_blk;
        let load_elem =
            |out: &mut Out<'a>,
             (ptr, scalars, stride): &(form::Value, Vec<(form::Type, u64)>, u64)| {
                let stride_v = out.int(form::Bits::B64, i128::from(*stride));
                let off = out.binary(form::Binary::Mul, idx, stride_v);
                let addr = out.binary(form::Binary::Add, *ptr, off);
                let (sty, place) = scalars[0];
                let at = out.moved(addr, place);
                out.emit(
                    form::Op::Load {
                        ty: sty,
                        address: at,
                    },
                    vec![sty],
                )[0]
            };
        let rv = match &r_src {
            Ok(src) => load_elem(out, src),
            Err(v) => *v,
        };
        let val = if unary {
            out.float_negate(rv)
        } else {
            let lv = match l_src.as_ref().expect("binary op has lhs") {
                Ok(src) => load_elem(out, src),
                Err(v) => *v,
            };
            out.float_binary(float_bin, lv, rv)
        };
        let dst_stride = out.int(form::Bits::B64, i128::from(home.stride));
        let dst_off = out.binary(form::Binary::Mul, idx, dst_stride);
        let dst_addr = out.binary(form::Binary::Add, home.frame, dst_off);
        let (dst_ty, dst_place) = home.scalars[0];
        let to = out.moved(dst_addr, dst_place);
        out.emit(
            form::Op::Store {
                ty: dst_ty,
                address: to,
                value: val,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next],
        });

        out.current = exit_blk;
        if boxed {
            vec![home.frame]
        } else {
            out.load_array(home)
        }
    }

    fn lower_ew_map_cpu(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        target_home: Option<&Home>,
        callee: &Func<'a>,
        arr: &EwOperand,
    ) -> Vec<form::Value> {
        let (out_elem, size) = ty.elements().expect("checked");
        let (in_elem, _) = arr.ty.elements().expect("checked");
        let boxed = self.is_boxed_array(ty);

        let owned_home;
        let home = match target_home {
            Some(h) => h,
            None => {
                if boxed {
                    let (frame, scalars, stride) = self.alloc_boxed_array(out, out_elem, size);
                    owned_home = Home {
                        frame,
                        scalars,
                        stride,
                        size,
                    };
                } else {
                    let kinds = self.scalars(out_elem);
                    let (places, stride) = form::element(&kinds);
                    let frame = out.emit(
                        form::Op::Frame {
                            bytes: size * stride,
                        },
                        vec![form::Type::Address],
                    )[0];
                    owned_home = Home {
                        frame,
                        scalars: kinds.into_iter().zip(places).collect(),
                        stride,
                        size,
                    };
                }
                &owned_home
            }
        };

        let (src_ptr, src_scalars, src_stride) = self.operand_frame_ptr(out, arr);

        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(size));
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, limit);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        out.blocks[head].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit_blk,
                    args: Vec::new(),
                },
                form::Jump {
                    block: body_blk,
                    args: Vec::new(),
                },
            ],
        };

        out.current = body_blk;
        let s_stride = out.int(form::Bits::B64, i128::from(src_stride));
        let s_off = out.binary(form::Binary::Mul, idx, s_stride);
        let s_addr = out.binary(form::Binary::Add, src_ptr, s_off);
        let elem_vals = self.load(out, s_addr, &src_scalars);

        let res_vals = match callee {
            Func::Named(instance) => {
                let prepared = self.copy_for(out, instance);
                self.finish_call(out, prepared, elem_vals, out_elem)
            }
            Func::Lambda(lambda, _, lenv) => {
                let saved_len = out.names().len();
                out.define(&lambda.params[0].0, in_elem.clone(), elem_vals);
                let gives = self.block(out, &lambda.body, lenv);
                out.names_mut().truncate(saved_len);
                if let Some(Stmt::Expr(last_expr)) = lambda.body.last() {
                    let given = self.typed.type_of(last_expr, lenv);
                    self.held_as(out, &given, out_elem, gives)
                } else {
                    gives
                }
            }
            Func::Each(..) => unreachable!("checked map callee"),
        };

        let dst_stride = out.int(form::Bits::B64, i128::from(home.stride));
        let dst_off = out.binary(form::Binary::Mul, idx, dst_stride);
        let dst_addr = out.binary(form::Binary::Add, home.frame, dst_off);
        for (&v, &(sty, place)) in res_vals.iter().zip(&home.scalars) {
            let to = out.moved(dst_addr, place);
            out.emit(
                form::Op::Store {
                    ty: sty,
                    address: to,
                    value: v,
                },
                Vec::new(),
            );
        }
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next],
        });

        out.current = exit_blk;
        if boxed {
            vec![home.frame]
        } else {
            out.load_array(home)
        }
    }

    /// Lowers `zeros()` to either constant zero scalars (unboxed) or a boxed
    /// region buffer zero-initialized by a counted loop.
    pub(super) fn zeros_call(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let (elem, size) = ty.elements().expect("checked");
        if size == 0 {
            return (ty, Vec::new());
        }
        let kinds = self.scalars(elem);
        let zero_elem: Vec<form::Value> = kinds
            .iter()
            .map(|&t| out.constant(top_values::zero(t), t))
            .collect();
        if !self.is_boxed_array(&ty) {
            let mut vals = Vec::with_capacity(size as usize * zero_elem.len());
            for _ in 0..size {
                vals.extend_from_slice(&zero_elem);
            }
            return (ty, vals);
        }
        let (ptr, scalars, stride) = self.alloc_boxed_array(out, elem, size);
        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(size));
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, limit);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        out.blocks[head].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit_blk,
                    args: Vec::new(),
                },
                form::Jump {
                    block: body_blk,
                    args: Vec::new(),
                },
            ],
        };

        out.current = body_blk;
        let stride_val = out.int(form::Bits::B64, i128::from(stride));
        let byte_off = out.binary(form::Binary::Mul, idx, stride_val);
        let dst_addr = out.binary(form::Binary::Add, ptr, byte_off);
        for (&v, &(sty, place)) in zero_elem.iter().zip(&scalars) {
            let to = out.moved(dst_addr, place);
            out.emit(
                form::Op::Store {
                    ty: sty,
                    address: to,
                    value: v,
                },
                Vec::new(),
            );
        }
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next],
        });

        out.current = exit_blk;
        (ty, vec![ptr])
    }

    /// Lowers `concat(a, b)` by sequentially joining both arrays' elements.
    pub(super) fn concat_call(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a crate::parser::Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let parts = [&call.args[0].value, &call.args[1].value];
        self.join_arrays(out, ty, &parts, env)
    }

    /// Lowers `stack(a, b, ...)` or `stack([a, b, ...])` by sequentially
    /// joining all stacked arrays' elements in row-major order.
    pub(super) fn stack_call(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a crate::parser::Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let parts: Vec<&'a Expr> = match call.args.as_slice() {
            [only] if let Expr::List { items, .. } = &only.value => items.iter().collect(),
            args => args.iter().map(|a| &a.value).collect(),
        };
        self.join_arrays(out, ty, &parts, env)
    }

    fn join_arrays(
        &mut self,
        out: &mut Out<'a>,
        ty: Ty,
        parts: &[&'a Expr],
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let evals: Vec<(Ty, Vec<form::Value>)> =
            parts.iter().map(|p| self.expr(out, p, env)).collect();
        let (elem, total) = ty.elements().expect("checked");
        if total == 0 {
            return (ty, Vec::new());
        }
        if !self.is_boxed_array(&ty) {
            let mut out_vals = Vec::new();
            for (_, vals) in evals {
                out_vals.extend(vals);
            }
            return (ty, out_vals);
        }
        let (ptr, scalars, stride) = self.alloc_boxed_array(out, elem, total);
        let mut offset_elems: u64 = 0;
        for (part_ty, part_vals) in evals {
            let (_, part_n) = part_ty.elements().expect("checked");
            if part_n == 0 {
                continue;
            }
            let dst = out.moved(ptr, offset_elems * stride);
            self.store_subarray(out, dst, (&scalars, stride), part_n, (&part_ty, &part_vals));
            offset_elems += part_n;
        }
        (ty, vec![ptr])
    }
}

struct EwOperand {
    name: Option<String>,
    ty: Ty,
    values: Vec<form::Value>,
    home: Option<Home>,
}

/// Extracts a field-access chain rooted at a local variable name, e.g.
/// `layer.weight` -> `Some(("layer", ["weight"]))`,
/// `blk.norm1.scale` -> `Some(("blk", ["norm1", "scale"]))`.
pub(super) fn field_access_path(expr: &Expr) -> Option<(String, Vec<String>)> {
    let mut fields = Vec::new();
    let mut cur = expr;
    while let Expr::Field { of, name, .. } = cur {
        fields.push(name.clone());
        cur = of.as_ref();
    }
    if fields.is_empty() {
        return None;
    }
    if let Expr::Name { name, .. } = cur {
        fields.reverse();
        Some((name.clone(), fields))
    } else {
        None
    }
}

/// Collects field-access paths (`used_paths`) and bare variable uses (`bare_names`)
/// inside `stmts` so captured structs only bind the fields actually referenced.
fn collect_field_uses(
    stmts: &[Stmt],
    used_paths: &mut HashSet<(String, Vec<String>)>,
    bare_names: &mut HashSet<String>,
) {
    let mut in_field_chain: HashSet<usize> = HashSet::new();
    let all_exprs = exprs(values(stmts));
    for &e in &all_exprs {
        if let Some(path) = field_access_path(e) {
            used_paths.insert(path);
            let mut cur = e;
            while let Expr::Field { of, .. } = cur {
                in_field_chain.insert(addr(of.as_ref()));
                cur = of.as_ref();
            }
        }
    }
    for &e in &all_exprs {
        if let Expr::Name { name, .. } = e
            && !in_field_chain.contains(&addr(e))
        {
            bare_names.insert(name.clone());
        }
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
        Ty::Int(int_ty) => {
            let bits = bits_of(*int_ty).count();
            if bits <= 32 {
                if int_ty.signed() {
                    Some(ElementType::I32)
                } else {
                    Some(ElementType::U32)
                }
            } else if bits == 64 {
                if int_ty.signed() {
                    Some(ElementType::I64)
                } else {
                    Some(ElementType::U64)
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

impl<'a> Lowering<'a> {
    pub(super) fn random_fill_kind(&self, call: &Call) -> Option<RandomFillKind> {
        if call.qualifier.is_some() || call.through.is_some() {
            return None;
        }
        let f = self.typed.defs.function(call.name_pos, &call.callee)?;
        self.typed.defs.random_fill_kind(f)
    }

    /// Lowers `normal(take key)` / `uniform(take key)` where an array or matrix
    /// of floats is expected: loops over flat element indices `0..size`, derives
    /// each element's child key via `split_at(key, idx)`, draws one float, and
    /// stores it into the inline frame or boxed array buffer.
    pub(super) fn random_array_fill(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a Call,
        kind: RandomFillKind,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        let (element, size) = ty.elements().expect("checked");
        let (_, key_vals) = self.expr(out, &call.args[0].value, env);
        if size == 0 {
            return (ty.clone(), Vec::new());
        }
        let Ty::Float(fl) = *element else {
            unreachable!("checked float array element");
        };
        let boxed = self.is_boxed_array(&ty);
        let home = if boxed {
            let (frame, scalars, stride) = self.alloc_boxed_array(out, element, size);
            Home {
                frame,
                scalars,
                stride,
                size,
            }
        } else {
            let kinds = self.scalars(element);
            let (places, stride) = form::element(&kinds);
            let frame = out.emit(
                form::Op::Frame {
                    bytes: size * stride,
                },
                vec![form::Type::Address],
            )[0];
            Home {
                frame,
                scalars: kinds.into_iter().zip(places).collect(),
                stride,
                size,
            }
        };

        let draw_fn = match (kind, fl) {
            (RandomFillKind::Uniform, Float::F32) => "uniform",
            (RandomFillKind::Uniform, Float::F64) => "uniform_f64",
            (RandomFillKind::Normal, Float::F32) => "standard_normal",
            (RandomFillKind::Normal, Float::F64) => "normal_f64",
        };
        let key_ty = self.key_ty();

        let start = out.int(form::Bits::B64, 0);
        let limit = out.int(form::Bits::B64, i128::from(size));
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });
        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, limit);
        let body = out.new_block();
        let done = out.new_block();
        out.blocks[head].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: done,
                    args: Vec::new(),
                },
                form::Jump {
                    block: body,
                    args: Vec::new(),
                },
            ],
        };
        out.current = body;
        let mut split_args = key_vals;
        split_args.push(idx);
        let child = self.call_random(out, "split_at", split_args, &key_ty);
        let drawn = self.call_random(out, draw_fn, child, element);
        let stride_v = out.int(form::Bits::B64, i128::from(home.stride));
        let off = out.binary(form::Binary::Mul, idx, stride_v);
        let base = out.binary(form::Binary::Add, home.frame, off);
        for (&val, &(sty, place)) in drawn.iter().zip(&home.scalars) {
            let to = out.moved(base, place);
            out.emit(
                form::Op::Store {
                    ty: sty,
                    address: to,
                    value: val,
                },
                Vec::new(),
            );
        }
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next],
        });
        out.current = done;
        let values = if boxed {
            vec![home.frame]
        } else {
            out.load_array(&home)
        };
        (ty, values)
    }

    /// Lowers `keys[i]` (or `keys[i, j]`) where `keys` is a `SplitKeys` from
    /// `split_n`: computes the flat `u64` index from the loop index(es) and
    /// derives the per-iteration `Key` via `split_at(parent, flat)` without
    /// materializing an array of keys.
    pub(super) fn split_key_element(
        &mut self,
        out: &mut Out<'a>,
        of: &'a Expr,
        index: &'a Expr,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let (_, parent_vals) = self.expr(out, of, env);
        let at: Vec<&Expr> = match index {
            Expr::Tuple { items, .. } => items.iter().collect(),
            one => vec![one],
        };
        let mut flat: Option<form::Value> = None;
        for e in at {
            let (Ty::Int(int_ty), vals) = self.expr(out, e, env) else {
                unreachable!("checked `for` index");
            };
            let v = if bits_of(int_ty) == form::Bits::B64 {
                vals[0]
            } else {
                out.widen(false, vals[0])
            };
            flat = Some(match flat {
                None => v,
                Some(acc) => {
                    let dim = out.int(form::Bits::B64, int_ty.max() + 1);
                    let scaled = out.binary(form::Binary::Mul, acc, dim);
                    out.binary(form::Binary::Add, scaled, v)
                }
            });
        }
        let flat = flat.expect("at least one index");
        let mut args = parent_vals;
        args.push(flat);
        let key_ty = self.key_ty();
        let child = self.call_random(out, "split_at", args, &key_ty);
        (key_ty, child)
    }
}
