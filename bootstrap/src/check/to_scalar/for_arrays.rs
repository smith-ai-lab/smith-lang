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
use crate::scalar::workspace::{GPU_WORKSPACE_ALIGN, WorkspaceAlloc, plan_workspace};
use crate::target::gpu_runtime::{
    BINDING_INLINE, BINDING_RESIDENT, BINDING_RESIDENT_OFFSET, OUT_INLINE, OUT_RESIDENT,
    OUT_WORKSPACE,
};
use crate::target::spirv::{
    BufferBinding, DEFAULT_LOCAL_SIZE, ElementType, GEMM_TILE, GemmSpec, KernelSpec, ReductionKind,
};

/// Upper bound on worker threads passed to `System::ParallelFor`.
const MAX_PARALLEL_THREADS: u64 = 64;
/// Minimum multiply-accumulate operations per worker thread before dispatching
/// to the persistent worker pool for CPU GEMM (`2M` MACs ≈ `4.2M` FLOPs). Keeps
/// small matrices such as `64×64×64` and `128×128×128` single-threaded, lets
/// `256×256×256` scale up to 8 threads, and scales `512×512` / `1024×1024` /
/// `2048×2048` across all cores.
const MIN_GEMM_MACS_PER_THREAD: u64 = 2_097_152;
/// Minimum output rows per worker thread for 2D CPU GEMM row partitioning.
const MIN_GEMM_ROWS_PER_THREAD: u64 = 32;
/// Minimum `f32` elements per worker thread for parallel elementwise CPU loops.
const MIN_ELEM_F32_PER_THREAD: u64 = 65_536;

/// Detected multi-output GPU reduction inside an outer `for` comprehension:
/// `for outer... { [prelude...] sum/mean(for inner... { ... }) }`.
struct MultiOutputReduction<'a> {
    kind: ReductionKind,
    prelude: &'a [Stmt],
    inner_for: &'a For,
    inner_sizes: Vec<u64>,
    inner_total: u64,
    inner_last_expr: &'a Expr,
}

impl<'a> Lowering<'a> {
    pub(super) fn for_expr(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        f: &'a For,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let ty = self.typed.type_of(expr, env);
        if let Ty::DynArray(of, dims) = &ty {
            return self.lower_dyn_for(out, expr, f, &ty, &of[0], dims, env);
        }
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
        let is_const_fill = matches!(
            f.round.body.as_slice(),
            [Stmt::Expr(Expr::Float { .. } | Expr::Number { .. })]
        );
        let is_resident = self.resident_for_addr == Some(addr(expr));
        if let Some(ref spec) = extracted_spec
            && (is_resident || !spec.inputs.is_empty() || !is_const_fill)
        {
            let bindings_res = self.build_gpu_bindings(out, spec, None);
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
            let elem_stride = u64::from(spec.output.element.byte_stride());
            let out_bytes = u64::from(spec.output.len) * elem_stride;
            let ws_target = if is_resident {
                self.gpu_workspace_target
                    .filter(|&(_, _, planned)| out_bytes <= planned)
            } else {
                None
            };
            let out_mode = if ws_target.is_some() {
                OUT_WORKSPACE
            } else if is_resident {
                OUT_RESIDENT
            } else {
                OUT_INLINE
            };
            let needs_narrow = !is_resident && home.stride != elem_stride;
            let recv_frame = if let Some((ws_h, ws_off, _)) = ws_target {
                let ws_slot = out.emit(form::Op::Frame { bytes: 16 }, vec![form::Type::Address])[0];
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B64),
                        address: ws_slot,
                        value: ws_h,
                    },
                    Vec::new(),
                );
                let off_addr = out.moved(ws_slot, 8);
                let ws_off_val = out.int(form::Bits::B64, i128::from(ws_off));
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B64),
                        address: off_addr,
                        value: ws_off_val,
                    },
                    Vec::new(),
                );
                ws_slot
            } else if needs_narrow {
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
            let static_gx = out.int(form::Bits::B32, 0);
            let res = self.call_runtime(
                out,
                Runtime::GpuDispatch,
                vec![
                    kid,
                    blob_addr,
                    bindings_ptr,
                    bcount,
                    static_gx,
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
                let saved_gpu_handles = std::mem::take(&mut out.gpu_handles);
                let saved_gpu_offsets = std::mem::take(&mut out.gpu_offsets);
                let saved_gpu_f16 = std::mem::take(&mut out.gpu_f16_handles);
                let saved_gpu_downloaded = std::mem::take(&mut out.gpu_downloaded);
                let mut restored_bindings: Vec<(usize, Vec<form::Value>)> = Vec::new();
                if self.in_gpu_run > 0 {
                    for inp in &spec.inputs {
                        if let Some(&handle) = saved_gpu_handles.get(&inp.name)
                            && let Some(at) = out.find(&inp.name)
                        {
                            let b_ty = out.names()[at].ty.clone();
                            let old_vals = out.read(at);
                            let is_f16 = saved_gpu_f16.contains(&inp.name);
                            let byte_offset =
                                saved_gpu_offsets.get(&inp.name).copied().unwrap_or(0);
                            let mat = self.download_gpu_values_at_offset(
                                out,
                                handle,
                                byte_offset,
                                &b_ty,
                                &old_vals,
                                false,
                                is_f16,
                            );
                            restored_bindings.push((at, old_vals));
                            out.assign(at, mat);
                        }
                    }
                }
                self.in_device = 0;
                self.in_f16_device = 0;
                self.lower_for_cpu(out, f, &home, element, &indices, boxed, env);
                for (at, old_vals) in restored_bindings {
                    out.assign(at, old_vals);
                }
                out.gpu_handles = saved_gpu_handles;
                out.gpu_offsets = saved_gpu_offsets;
                out.gpu_f16_handles = saved_gpu_f16;
                out.gpu_downloaded = saved_gpu_downloaded;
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
                self.last_gpu_offset = ws_target.map_or(0, |(_, off, _)| off);
                self.last_gpu_handle_is_f16 = spec.output.element == ElementType::F16;
                if self.in_gpu_run > 0 && ws_target.is_none() {
                    self.gpu_run_temp_handles.push(out_handle);
                }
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
            let saved_gpu_handles = std::mem::take(&mut out.gpu_handles);
            let saved_gpu_offsets = std::mem::take(&mut out.gpu_offsets);
            let saved_gpu_f16 = std::mem::take(&mut out.gpu_f16_handles);
            let saved_gpu_downloaded = std::mem::take(&mut out.gpu_downloaded);
            let mut restored_bindings: Vec<(usize, Vec<form::Value>)> = Vec::new();
            if self.in_gpu_run > 0 {
                for inp in &spec.inputs {
                    if let Some(&handle) = saved_gpu_handles.get(&inp.name)
                        && let Some(at) = out.find(&inp.name)
                    {
                        let b_ty = out.names()[at].ty.clone();
                        let old_vals = out.read(at);
                        let is_f16 = saved_gpu_f16.contains(&inp.name);
                        let byte_offset = saved_gpu_offsets.get(&inp.name).copied().unwrap_or(0);
                        let mat = self.download_gpu_values_at_offset(
                            out,
                            handle,
                            byte_offset,
                            &b_ty,
                            &old_vals,
                            false,
                            is_f16,
                        );
                        restored_bindings.push((at, old_vals));
                        out.assign(at, mat);
                    }
                }
            }
            self.in_device = 0;
            self.in_f16_device = 0;
            self.lower_for_cpu(out, f, &home, element, &indices, boxed, env);
            for (at, old_vals) in restored_bindings {
                out.assign(at, old_vals);
            }
            out.gpu_handles = saved_gpu_handles;
            out.gpu_offsets = saved_gpu_offsets;
            out.gpu_f16_handles = saved_gpu_f16;
            out.gpu_downloaded = saved_gpu_downloaded;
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
        let uses_fused = !out.fused_producers.is_empty()
            && used_names(&f.round.body)
                .into_iter()
                .any(|n| out.fused_producers.contains_key(n));
        if !uses_fused {
            if self.try_lower_cpu_gemm(out, f, home, element, indices, boxed, env) {
                return;
            }
            if self.try_lower_cpu_elementwise_f32(out, f, home, element, indices, env) {
                return;
            }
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
            let max_threads = (slice_work / MIN_GEMM_MACS_PER_THREAD)
                .min(m / MIN_GEMM_ROWS_PER_THREAD)
                .min(MAX_PARALLEL_THREADS);
            if self.allow_boxed_arrays && !self.in_comptime && max_threads >= 2 {
                let runner = self.place(Body::Runtime(Runtime::ParallelFor));
                let max_threads_val = out.int(form::Bits::B64, i128::from(max_threads));
                out.emit(
                    form::Op::System {
                        call: form::System::ParallelFor {
                            worker: gemm_fn,
                            runner,
                        },
                        args: vec![m_val, ctx, max_threads_val],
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
        let max_threads = (total_work / MIN_GEMM_MACS_PER_THREAD)
            .min(batch)
            .min(MAX_PARALLEL_THREADS);
        if self.allow_boxed_arrays && !self.in_comptime && max_threads >= 2 {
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
            let max_threads_val = out.int(form::Bits::B64, i128::from(max_threads));
            out.emit(
                form::Op::System {
                    call: form::System::ParallelFor { worker, runner },
                    args: vec![batch_val, bctx, max_threads_val],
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
    /// to 4-wide SIMD). For large tensors (`total >= 2 * MIN_ELEM_F32_PER_THREAD`),
    /// dispatches the flat loop across work-proportional worker threads via
    /// `System::ParallelFor`.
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

        // Parallel dispatch for large elementwise tensors (`max_threads >= 2`).
        let max_threads = (home.size / MIN_ELEM_F32_PER_THREAD).min(MAX_PARALLEL_THREADS);
        if self.allow_boxed_arrays && !self.in_comptime && max_threads >= 2 {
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
            let max_threads_val = out.int(form::Bits::B64, i128::from(max_threads));
            out.emit(
                form::Op::System {
                    call: form::System::ParallelFor { worker, runner },
                    args: vec![total_v, ctx, max_threads_val],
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
        expr: &'a Expr,
        call: &'a Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let kind = if call.callee == "mean" {
            ReductionKind::Mean
        } else {
            ReductionKind::Sum
        };
        if matches!(
            self.typed.type_of(&call.args[0].value, env),
            Ty::DynArray(..)
        ) {
            return self.lower_dyn_reduction(out, call, &call.args[0].value, kind, env);
        }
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
            } else if let Expr::Name { name, .. } = arg_expr
                && let Some(prod) = out.fused_producers.get(name).cloned()
            {
                let res = match prod.kind {
                    FusedProducerKind::For(prod_for) => {
                        self.extract_for_kernel(out, &prod.ty, prod_for, kind, &prod.env)
                    }
                    FusedProducerKind::Map {
                        call: map_c,
                        fn_arg,
                        arr_arg,
                    } => self.extract_fused_map_kernel(
                        out, &prod.ty, map_c, fn_arg, arr_arg, kind, &prod.env,
                    ),
                };
                match res {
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
            } else if let Expr::Call(map_c) = arg_expr
                && crate::check::for_arrays::is_map_call(self.typed.defs, map_c)
                && self.is_pure_map_producer(out, map_c, env)
            {
                match self.extract_fused_map_kernel(
                    out,
                    &arg_ty,
                    map_c,
                    &map_c.args[0].value,
                    &map_c.args[1].value,
                    kind,
                    env,
                ) {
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
            let bindings_res = self.build_gpu_bindings(out, spec, None);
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
            let is_resident = self.resident_for_addr == Some(addr(expr));
            let out_mode = if is_resident {
                OUT_RESIDENT
            } else {
                OUT_INLINE
            };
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
            let omode = out.int(form::Bits::B32, i128::from(out_mode));
            let obytes = out.int(form::Bits::B64, i128::from(out_bytes));
            let static_gx = out.int(form::Bits::B32, 0);
            let res = self.call_runtime(
                out,
                Runtime::GpuDispatch,
                vec![
                    kid,
                    blob_addr,
                    bindings_ptr,
                    bcount,
                    static_gx,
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
            let out_handle = res[1];
            let cpu_blk = out.new_block();
            let gpu_blk = out.new_block();
            let done_blk = out.new_block();
            let done_param = out.fresh(fty);
            out.blocks[done_blk].params = vec![done_param];
            out.switch_to(ok, vec![cpu_blk, gpu_blk]);

            out.current = gpu_blk;
            let gpu_val = if is_resident {
                self.last_gpu_handle = Some(out_handle);
                self.last_gpu_handle_is_f16 = false;
                match fty {
                    form::Type::Float(bits) => out.float(bits, 0),
                    form::Type::Int(bits) => out.int(bits, 0),
                    form::Type::Address => out.constant(form::Constant::Null, fty),
                    form::Type::Vector(_) => unreachable!("scalar reduction"),
                }
            } else {
                out.emit(
                    form::Op::Load {
                        ty: fty,
                        address: out_slot,
                    },
                    vec![fty],
                )[0]
            };
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: vec![gpu_val],
            });

            out.current = cpu_blk;
            let saved_in_device = self.in_device;
            let saved_in_f16 = self.in_f16_device;
            let saved_kernels = self.gpu_kernels.take();
            let saved_gpu_handles = if self.in_gpu_run == 0 {
                Some((
                    std::mem::take(&mut out.gpu_handles),
                    std::mem::take(&mut out.gpu_f16_handles),
                ))
            } else {
                None
            };
            let saved_gpu_downloaded = std::mem::take(&mut out.gpu_downloaded);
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
            if let Some((h, f16)) = saved_gpu_handles {
                out.gpu_handles = h;
                out.gpu_f16_handles = f16;
            }
            out.gpu_downloaded = saved_gpu_downloaded;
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

        // Determine the source: a `for` comprehension, a fused producer name,
        // a pure `map(...)` call, a homed name, or a boxed array pointer.
        let fused_prod: Option<FusedProducer<'a>> = if let Expr::Name { name, .. } = arg_expr {
            out.fused_producers.get(name).cloned()
        } else {
            None
        };
        let inline_map: Option<&'a Call> = if fused_prod.is_none()
            && let Expr::Call(map_c) = arg_expr
            && crate::check::for_arrays::is_map_call(self.typed.defs, map_c)
            && self.is_pure_map_producer(out, map_c, env)
        {
            Some(map_c)
        } else {
            None
        };
        let direct_ptr_and_stride: Option<(form::Value, u64)> =
            if matches!(arg_expr, Expr::For(_)) || fused_prod.is_some() || inline_map.is_some() {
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
            let saved_fused_scalars = if !out.fused_producers.is_empty() {
                Some(out.fused_scalars.clone())
            } else {
                None
            };
            self.define_indices(out, &indices, (k_param, idx_int));
            if saved_fused_scalars.is_some() {
                self.eval_fused_producers_at_indices(out, &inner_f.round.body, &indices);
            }
            let gives = self.block(out, &inner_f.round.body, env);
            if let Some(prev) = saved_fused_scalars {
                out.fused_scalars = prev;
            }
            out.names_mut().truncate(saved_len);
            let Stmt::Expr(last_expr) = inner_f.round.body.last()? else {
                return None;
            };
            let given = self.typed.type_of(last_expr, env);
            let held = self.held_as(out, &given, elem_ty, gives);
            *held.first()?
        } else if let Some(ref prod) = fused_prod {
            let vals = self.eval_single_fused_producer_at_linear(out, prod, (k_param, idx_int))?;
            *vals.first()?
        } else if let Some(map_c) = inline_map {
            let prod = FusedProducer {
                kind: FusedProducerKind::Map {
                    call: map_c,
                    fn_arg: &map_c.args[0].value,
                    arr_arg: &map_c.args[1].value,
                },
                ty: arg_ty.clone(),
                env: env.to_vec(),
            };
            let vals = self.eval_single_fused_producer_at_linear(out, &prod, (k_param, idx_int))?;
            *vals.first()?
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

    /// Detects a multi-output reduction pattern inside an outer `for`
    /// comprehension: `for outer... { [prelude...] sum/mean(for inner... { ... }) }`.
    fn detect_multi_output_reduction(
        &self,
        f: &'a For,
        outer_total: u64,
        out_et: ElementType,
        env: &[Ty],
    ) -> Option<MultiOutputReduction<'a>> {
        // One workgroup per output element must fit within Vulkan's guaranteed
        // `maxComputeWorkGroupCount.x` minimum (65535).
        if outer_total == 0 || outer_total > 65535 {
            return None;
        }
        let (last_stmt, prelude) = f.round.body.split_last()?;
        let Stmt::Expr(Expr::Call(call)) = last_stmt else {
            return None;
        };
        if call.qualifier.is_some()
            || call.through.is_some()
            || call.args.len() != 1
            || !matches!(self.typed.callee(call, env), Callee::Reduction)
        {
            return None;
        }
        let kind = match call.callee.as_str() {
            "sum" => ReductionKind::Sum,
            "mean" => ReductionKind::Mean,
            _ => return None,
        };
        let arg_expr = &call.args[0].value;
        let Expr::For(inner_for) = arg_expr else {
            return None;
        };
        let inner_ty = self.typed.type_of(arg_expr, env);
        let (inner_elem, inner_total) = inner_ty.elements()?;
        if inner_total == 0 || self.gpu_element_type(inner_elem) != Some(out_et) {
            return None;
        }
        let Some(Stmt::Expr(inner_last_expr)) = inner_for.round.body.last() else {
            return None;
        };
        let inner_sizes = match &inner_ty {
            Ty::Matrix(_, s) => s.clone(),
            _ => vec![inner_total],
        };
        Some(MultiOutputReduction {
            kind,
            prelude,
            inner_for,
            inner_sizes,
            inner_total,
            inner_last_expr,
        })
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

        let multi_red_candidate = if reduction == ReductionKind::None {
            self.detect_multi_output_reduction(f, total, out_et, env)
        } else {
            None
        };

        // Collect any fused elementwise `for` producers referenced by this
        // kernel (transitively, in topological order).
        let fused_order = Self::collect_fused_producers_order(out, &f.round.body);
        let fused_names: HashSet<&str> = fused_order.iter().map(|(n, _)| n.as_str()).collect();

        // Find all free variable names referenced in the `for` body and in all
        // fused producers.
        let mut referenced: HashSet<String> = used_names(&f.round.body)
            .into_iter()
            .map(str::to_string)
            .collect();
        for &(idx_name, _) in &indices {
            referenced.remove(idx_name);
        }
        if let Some(mr) = &multi_red_candidate {
            let prelude_refs: HashSet<&str> = if mr.prelude.is_empty() {
                HashSet::new()
            } else {
                used_names(mr.prelude).into_iter().collect()
            };
            for (inner_idx, _) in &mr.inner_for.indices {
                if !prelude_refs.contains(inner_idx.as_str()) {
                    referenced.remove(inner_idx.as_str());
                }
            }
        }
        let mut used_paths: HashSet<(String, Vec<String>)> = HashSet::new();
        let mut bare_names: HashSet<String> = HashSet::new();
        collect_field_uses(&f.round.body, &mut used_paths, &mut bare_names);

        for (_, prod) in &fused_order {
            Self::collect_producer_refs(
                out,
                prod,
                &mut referenced,
                &mut used_paths,
                &mut bare_names,
            );
        }
        for &fn_name in &fused_names {
            referenced.remove(fn_name);
        }

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;

        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));

        // Include runtime dimension roots referenced by any captured DynArray types.
        let mut extra_dim_roots = Vec::new();
        for b in out.frames[out.at].iter().rev() {
            if referenced.contains(&b.name) {
                Self::collect_ty_dyn_dim_roots(&b.ty, &mut extra_dim_roots);
            }
        }
        for root in extra_dim_roots {
            referenced.insert(root);
        }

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
            if let Ty::DynArray(of, _) = &b.ty
                && let Some(in_et) = self.gpu_element_type(&of[0])
            {
                let binding = inputs.len() as u32;
                inputs.push(BufferBinding {
                    binding,
                    name: b.name.clone(),
                    element: in_et,
                    len: 0,
                    shape: Vec::new(),
                    writable: false,
                });
                let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
                kout.names_mut().push(Bound {
                    name: b.name.clone(),
                    ty: b.ty.clone(),
                    values: vec![buf_addr],
                    func: None,
                    home: None,
                    comptime: None,
                });
            } else if let Some((in_elem, in_size)) = b.ty.elements()
                && in_size > 0
                && let Some(mut in_et) = self.gpu_element_type(in_elem)
            {
                if in_et == ElementType::F32 && out.gpu_f16_handles.contains(&b.name) {
                    in_et = ElementType::F16;
                }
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
        let gemm = if reduction == ReductionKind::None {
            self.detect_gemm_spec(f, &indices, &inputs, &output, env)
        } else {
            None
        };
        let multi_red = if gemm.is_none() {
            multi_red_candidate
        } else {
            None
        };

        // Temporarily pause nested kernel recording while lowering this kernel's body.
        let saved_kernels = self.gpu_kernels.take();
        let prev_in_gpu_kernel = self.in_gpu_kernel;
        let held = if let Some(ref mr) = multi_red {
            let red_idx = kout.fresh(form::Type::Int(form::Bits::B32));
            kout.blocks[0].params.insert(1, red_idx);
            self.define_indices(&mut kout, &indices, (gid, Int::U32));
            let inner_indices: Vec<(&str, u64)> = mr
                .inner_for
                .indices
                .iter()
                .zip(&mr.inner_sizes)
                .map(|((name, _), &n)| (name.as_str(), n))
                .collect();
            let (outer_fused, inner_fused): (Vec<_>, Vec<_>) =
                fused_order.into_iter().partition(|(_, prod)| {
                    let p_sizes = match &prod.ty {
                        Ty::Matrix(_, s) => s.clone(),
                        _ => prod.ty.elements().map(|(_, n)| vec![n]).unwrap_or_default(),
                    };
                    p_sizes == sizes
                });
            self.in_gpu_kernel = true;
            if !outer_fused.is_empty()
                && let Err(reason) =
                    self.eval_fused_producers_into_kernel(out, &mut kout, &outer_fused, &indices)
            {
                self.in_gpu_kernel = prev_in_gpu_kernel;
                self.gpu_kernels = saved_kernels;
                return Err(reason);
            }
            if !mr.prelude.is_empty() {
                let _ = self.block(&mut kout, mr.prelude, env);
            }
            self.define_indices(&mut kout, &inner_indices, (red_idx, Int::U32));
            if !inner_fused.is_empty()
                && let Err(reason) = self.eval_fused_producers_into_kernel(
                    out,
                    &mut kout,
                    &inner_fused,
                    &inner_indices,
                )
            {
                self.in_gpu_kernel = prev_in_gpu_kernel;
                self.gpu_kernels = saved_kernels;
                return Err(reason);
            }
            let gives = self.block(&mut kout, &mr.inner_for.round.body, env);
            let given = self.typed.type_of(mr.inner_last_expr, env);
            let held = self.held_as(&mut kout, &given, element, gives);
            self.in_gpu_kernel = prev_in_gpu_kernel;
            self.gpu_kernels = saved_kernels;
            held
        } else {
            // Define the `for` loop indices from the linear invocation ID.
            self.define_indices(&mut kout, &indices, (gid, Int::U32));
            let Some(Stmt::Expr(last_expr)) = f.round.body.last() else {
                self.gpu_kernels = saved_kernels;
                return Err("`for` comprehension body must end with a value expression".to_string());
            };
            self.in_gpu_kernel = true;
            if !fused_order.is_empty()
                && let Err(reason) =
                    self.eval_fused_producers_into_kernel(out, &mut kout, &fused_order, &indices)
            {
                self.in_gpu_kernel = prev_in_gpu_kernel;
                self.gpu_kernels = saved_kernels;
                return Err(reason);
            }
            let gives = self.block(&mut kout, &f.round.body, env);
            let given = self.typed.type_of(last_expr, env);
            let held = self.held_as(&mut kout, &given, element, gives);
            self.in_gpu_kernel = prev_in_gpu_kernel;
            self.gpu_kernels = saved_kernels;
            held
        };

        if held.len() != 1 {
            return Err(format!(
                "GPU kernel body must produce a single scalar value, got {}",
                held.len()
            ));
        }
        kout.blocks[kout.current].end = form::End::Return(held);

        let (effective_reduction, spec_shape, spec_total_elements) = if let Some(ref mr) = multi_red
        {
            (
                mr.kind,
                mr.inner_sizes.iter().map(|&n| n as u32).collect(),
                mr.inner_total as u32,
            )
        } else {
            (reduction, shape, total as u32)
        };

        let kind_tag = match effective_reduction {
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

        // Inside `std.gpu.run_f16`, upgrade tiled f32 GEMM contractions (and
        // non-reduction f32 array kernels) to half-precision (`f16`) storage
        // buffers with `f32` accumulation so intermediates and updated
        // `HalfBuffer` values stay GPU-resident as `half*`.
        if self.in_f16_device > 0
            && let Some(ref g) = gemm
            && output.element == ElementType::F32
            && matches!(
                inputs[g.a_input].element,
                ElementType::F32 | ElementType::F16
            )
            && matches!(
                inputs[g.b_input].element,
                ElementType::F32 | ElementType::F16
            )
        {
            inputs[g.a_input].element = ElementType::F16;
            inputs[g.b_input].element = ElementType::F16;
            if let Some(bi) = g.bias_input
                && inputs[bi].element == ElementType::F32
            {
                inputs[bi].element = ElementType::F16;
            }
            output.element = ElementType::F16;
        } else if self.in_f16_device > 0
            && reduction == ReductionKind::None
            && output.element == ElementType::F32
        {
            output.element = ElementType::F16;
        }
        let local_size = if gemm.is_some() {
            [GEMM_TILE, GEMM_TILE, 1]
        } else {
            [DEFAULT_LOCAL_SIZE, 1, 1]
        };

        Ok(KernelSpec {
            name,
            shape: spec_shape,
            total_elements: spec_total_elements,
            dynamic_total_binding: None,
            local_size,
            inputs,
            output,
            reduction: effective_reduction,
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

        if let Ty::DynArray(of, _) = ty
            && let Some(in_et) = self.gpu_element_type(&of[0])
        {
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
                len: 0,
                shape: Vec::new(),
                writable: false,
            });
            let buf_addr = add_kernel_param(kout, form::Type::Address);
            return Ok(vec![buf_addr]);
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
            if let Some((buf_name, idx_names)) = Self::extract_indexed_names(expr) {
                let buf_idx = inputs.iter().position(|b| b.name == buf_name)?;
                let buf = &inputs[buf_idx];
                if !buf.element.is_float() {
                    return None;
                }
                return match (batch_idx_name, idx_names.as_slice()) {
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
                };
            }
            if batch_idx_name.is_none()
                && let Some((buf_name, row, stride, col)) = Self::extract_flat_2d_index(expr)
            {
                let buf_idx = inputs.iter().position(|b| b.name == buf_name)?;
                let buf = &inputs[buf_idx];
                if !buf.element.is_float() || buf.shape != [m * k] {
                    return None;
                }
                if row == i_name && stride == k && col == k_name {
                    return Some((buf_idx, false, 0));
                }
                if row == k_name && stride == m && col == i_name {
                    return Some((buf_idx, true, 0));
                }
            }
            None
        };

        let match_operand_b = |expr: &Expr| -> Option<(usize, bool, u32)> {
            if let Some((buf_name, idx_names)) = Self::extract_indexed_names(expr) {
                let buf_idx = inputs.iter().position(|b| b.name == buf_name)?;
                let buf = &inputs[buf_idx];
                if !buf.element.is_float() {
                    return None;
                }
                return match (batch_idx_name, idx_names.as_slice()) {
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
                };
            }
            if batch_idx_name.is_none()
                && let Some((buf_name, row, stride, col)) = Self::extract_flat_2d_index(expr)
            {
                let buf_idx = inputs.iter().position(|b| b.name == buf_name)?;
                let buf = &inputs[buf_idx];
                if !buf.element.is_float() || buf.shape != [k * n] {
                    return None;
                }
                if row == k_name && stride == n && col == j_name {
                    return Some((buf_idx, false, 0));
                }
                if row == j_name && stride == k && col == k_name {
                    return Some((buf_idx, true, 0));
                }
            }
            None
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

    fn extract_flat_2d_index(expr: &Expr) -> Option<(String, &str, u32, &str)> {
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
        let Expr::Arith {
            op: ArithOp::Add,
            left,
            right,
            ..
        } = index.as_ref()
        else {
            return None;
        };
        fn match_mul(e: &Expr) -> Option<(&str, u32)> {
            let Expr::Arith {
                op: ArithOp::Mul,
                left: ml,
                right: mr,
                ..
            } = e
            else {
                return None;
            };
            match (ml.as_ref(), mr.as_ref()) {
                (
                    Expr::Name { name, .. },
                    Expr::Number {
                        negative: false,
                        magnitude,
                        ..
                    },
                )
                | (
                    Expr::Number {
                        negative: false,
                        magnitude,
                        ..
                    },
                    Expr::Name { name, .. },
                ) => u32::try_from(*magnitude).ok().map(|s| (name.as_str(), s)),
                _ => None,
            }
        }
        if let (Some((row, stride)), Expr::Name { name: col, .. }) =
            (match_mul(left), right.as_ref())
        {
            return Some((buf_name, row, stride, col.as_str()));
        }
        if let (Expr::Name { name: col, .. }, Some((row, stride))) =
            (left.as_ref(), match_mul(right))
        {
            return Some((buf_name, row, stride, col.as_str()));
        }
        None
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
            dynamic_total_binding: None,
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
        let mut cur_vals = bound.values;
        for fname in fields {
            match &cur_ty {
                Ty::Struct(s, args) => {
                    let opened = self.open(out, &cur_ty, &cur_vals);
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
                    cur_vals = opened[start..start + sz].to_vec();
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

    fn materialize_gpu_input_host_ptr(
        &mut self,
        out: &mut Out<'a>,
        inp: &BufferBinding,
        bound_ty: &Ty,
        bound_values: &[form::Value],
        bound_home: &Option<Home>,
    ) -> Result<form::Value, String> {
        let elem_stride = u64::from(inp.element.byte_stride());
        let byte_len = u64::from(inp.len) * elem_stride;
        if let Some(home) = bound_home {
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
                Ok(dst_ptr)
            } else if home.stride == elem_stride {
                Ok(home.frame)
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
                Ok(Self::store_gpu_values_to_frame(out, &vals, inp.element).0)
            }
        } else if let Ty::DynArray(of, dims) = bound_ty
            && bound_values.len() == 1
        {
            let elem_scalars = self.scalars(&of[0]);
            let (_, native_stride) = form::element(&elem_scalars);
            if native_stride == elem_stride {
                Ok(bound_values[0])
            } else {
                let total = self.dyn_total_elems(out, dims);
                Ok(Self::copy_dyn_to_gpu_buf(
                    out,
                    bound_values[0],
                    total,
                    elem_scalars[0],
                    native_stride,
                    inp.element,
                ))
            }
        } else if self.is_boxed_array(bound_ty) && bound_values.len() == 1 {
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
                Ok(dst_ptr)
            } else if native_stride == elem_stride {
                Ok(bound_values[0])
            } else {
                Ok(Self::copy_boxed_to_gpu_buf(
                    out,
                    bound_values[0],
                    u64::from(inp.len),
                    elem_scalars[0],
                    native_stride,
                    inp.element,
                ))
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
                    Self::store_gpu_values_to_frame(out, bound_values, ElementType::F32).0;
                let dst_frame = out.emit(
                    form::Op::Frame {
                        bytes: byte_len.max(8),
                    },
                    vec![form::Type::Address],
                )[0];
                self.copy_f32_to_f16_loop(out, src_frame, dst_frame, u64::from(inp.len), 4);
                Ok(dst_frame)
            } else {
                Ok(Self::store_gpu_values_to_frame(out, bound_values, inp.element).0)
            }
        }
    }

    /// Builds the on-stack bindings table for `Runtime::GpuDispatch`.
    /// Each 24-byte entry is `[kind: u32, pad: u32, ptr_or_id: Address/u64, byte_len: u64]`.
    fn build_gpu_bindings(
        &mut self,
        out: &mut Out<'a>,
        spec: &KernelSpec,
        dyn_total: Option<form::Value>,
    ) -> Result<(form::Value, u64), String> {
        let count = spec.inputs.len();
        let table = out.emit(
            form::Op::Frame {
                bytes: (count.max(1) as u64) * 24,
            },
            vec![form::Type::Address],
        )[0];
        for (idx, inp) in spec.inputs.iter().enumerate() {
            let entry = out.moved(table, (idx as u64) * 24);
            let off8 = out.moved(entry, 8);
            let off16 = out.moved(entry, 16);
            if spec.dynamic_total_binding == Some(idx as u32) {
                let total_u32 = dyn_total.ok_or_else(|| {
                    "missing runtime total_elements for dynamic GPU kernel".to_string()
                })?;
                let slot = out.emit(form::Op::Frame { bytes: 8 }, vec![form::Type::Address])[0];
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B32),
                        address: slot,
                        value: total_u32,
                    },
                    Vec::new(),
                );
                let k_inl = out.int(form::Bits::B32, i128::from(BINDING_INLINE));
                let len4 = out.int(form::Bits::B64, 4);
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
                        value: slot,
                    },
                    Vec::new(),
                );
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B64),
                        address: off16,
                        value: len4,
                    },
                    Vec::new(),
                );
                continue;
            }
            let (bound_ty, bound_values, bound_home) =
                self.resolve_gpu_input_binding(out, &inp.name)?;
            let elem_stride = u64::from(inp.element.byte_stride());
            let len_val = if let Ty::DynArray(_, dims) = &bound_ty {
                let total = self.dyn_total_elems(out, dims);
                let sv = out.int(form::Bits::B64, i128::from(elem_stride));
                let raw = out.binary(form::Binary::Mul, total, sv);
                let zero64 = out.int(form::Bits::B64, 0);
                let is_zero = out.compare(form::Compare::Equal, raw, zero64);
                out.emit(
                    form::Op::Choose {
                        on: is_zero,
                        then: sv,
                        otherwise: raw,
                        secret: false,
                    },
                    vec![form::Type::Int(form::Bits::B64)],
                )[0]
            } else {
                let byte_len = u64::from(inp.len) * elem_stride;
                out.int(form::Bits::B64, i128::from(byte_len))
            };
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
                let ws_off = out.gpu_offsets.get(&inp.name).copied().unwrap_or(0);
                let k_res = out.int(
                    form::Bits::B32,
                    i128::from(if ws_off > 0 {
                        BINDING_RESIDENT_OFFSET
                    } else {
                        BINDING_RESIDENT
                    }),
                );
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
                if ws_off > 0 {
                    let ws_off_v = out.int(form::Bits::B64, i128::from(ws_off));
                    out.emit(
                        form::Op::Store {
                            ty: form::Type::Int(form::Bits::B64),
                            address: off16,
                            value: ws_off_v,
                        },
                        Vec::new(),
                    );
                }
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: next_blk,
                    args: Vec::new(),
                });

                out.current = inl_blk;
                let host_ptr = self.materialize_gpu_input_host_ptr(
                    out,
                    inp,
                    &bound_ty,
                    &bound_values,
                    &bound_home,
                )?;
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
                let host_ptr = self.materialize_gpu_input_host_ptr(
                    out,
                    inp,
                    &bound_ty,
                    &bound_values,
                    &bound_home,
                )?;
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

    /// Uploads `ty`'s host values into a persistent GPU buffer via
    /// `Runtime::GpuUpload`, returning a `u64` handle (or `0` if unsupported).
    pub(super) fn upload_gpu_values(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        vals: &[form::Value],
    ) -> form::Value {
        if let Some((elem_ty, total)) = ty.elements()
            && total > 0
            && let Some(et) = element_type_of(elem_ty)
        {
            let stride = u64::from(et.byte_stride());
            let byte_len = total * stride;
            let frame_opt = if self.is_boxed_array(ty) && vals.len() == 1 {
                let elem_scalars = self.scalars(elem_ty);
                let (_, native_stride) = form::element(&elem_scalars);
                let ptr = if native_stride == stride {
                    vals[0]
                } else {
                    Self::copy_boxed_to_gpu_buf(
                        out,
                        vals[0],
                        total,
                        elem_scalars[0],
                        native_stride,
                        et,
                    )
                };
                Some(ptr)
            } else if vals.len() == total as usize {
                Some(Self::store_gpu_values_to_frame(out, vals, et).0)
            } else {
                None
            };
            if let Some(frame) = frame_opt {
                let blen = out.int(form::Bits::B64, i128::from(byte_len));
                return self.call_runtime(
                    out,
                    Runtime::GpuUpload,
                    vec![frame, blen],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0];
            }
        }
        out.int(form::Bits::B64, 0)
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
        self.download_gpu_values_at_offset(out, handle, 0, ty, host_vals, free_after, is_f16)
    }

    /// Like [`Self::download_gpu_values`], reading from `byte_offset` inside a
    /// workspace-backed GPU buffer when `byte_offset > 0`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn download_gpu_values_at_offset(
        &mut self,
        out: &mut Out<'a>,
        handle: form::Value,
        byte_offset: u64,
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
            let dl_len = byte_offset.saturating_add(byte_len);
            if self.is_boxed_array(ty) && host_vals.len() == 1 {
                let zero64 = out.int(form::Bits::B64, 0);
                let is_zero = out.compare(form::Compare::Equal, handle, zero64);
                let try_dl_blk = out.new_block();
                let gpu_blk = out.new_block();
                let cpu_blk = out.new_block();
                let done_blk = out.new_block();
                let done_param = out.fresh(form::Type::Address);
                out.blocks[done_blk].params = vec![done_param];
                out.switch_to(is_zero, vec![try_dl_blk, cpu_blk]);

                out.current = try_dl_blk;
                let bytes = out.int(form::Bits::B64, i128::from(dl_len.max(8)));
                let raw_ptr = out.emit(
                    form::Op::System {
                        call: form::System::Allocate,
                        args: vec![bytes],
                    },
                    vec![form::Type::Address],
                )[0];
                let blen = out.int(form::Bits::B64, i128::from(dl_len));
                let free_flag = out.int(form::Bits::B8, i128::from(u8::from(free_after)));
                let ok = self.call_runtime(
                    out,
                    Runtime::GpuDownload,
                    vec![handle, raw_ptr, blen, free_flag],
                    vec![form::Type::Int(form::Bits::B8)],
                )[0];
                out.switch_to(ok, vec![cpu_blk, gpu_blk]);

                out.current = gpu_blk;
                let dst_ptr = if byte_offset > 0 {
                    out.moved(raw_ptr, byte_offset)
                } else {
                    raw_ptr
                };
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
                let raw_frame = out.emit(
                    form::Op::Frame {
                        bytes: dl_len.max(8),
                    },
                    vec![form::Type::Address],
                )[0];
                let blen = out.int(form::Bits::B64, i128::from(dl_len));
                let free_flag = out.int(form::Bits::B8, i128::from(u8::from(free_after)));
                let ok = self.call_runtime(
                    out,
                    Runtime::GpuDownload,
                    vec![handle, raw_frame, blen, free_flag],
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
                let dst_frame = if byte_offset > 0 {
                    out.moved(raw_frame, byte_offset)
                } else {
                    raw_frame
                };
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
        if host_vals.len() == 1
            && let Some(et) = element_type_of(ty)
        {
            let byte_len = u64::from(et.byte_stride());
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
            let done_param = out.fresh(out.types[host_vals[0].0]);
            out.blocks[done_blk].params = vec![done_param];
            out.switch_to(ok, vec![cpu_blk, gpu_blk]);

            out.current = gpu_blk;
            let want_ty = et.scalar_type();
            let mut loaded = out.emit(
                form::Op::Load {
                    ty: want_ty,
                    address: dst_frame,
                },
                vec![want_ty],
            )[0];
            if let form::Type::Int(want_b) = out.types[host_vals[0].0]
                && want_b.count() < 32
            {
                loaded = out.emit(form::Op::Narrow(loaded), vec![form::Type::Int(want_b)])[0];
            }
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: vec![loaded],
            });

            out.current = cpu_blk;
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: vec![host_vals[0]],
            });

            out.current = done_blk;
            return vec![done_param];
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

    /// Lowers `std.gpu.read(buf)`:
    /// - Inside `gpu.run` or `with device(gpu)` when directly bound to an
    ///   immutable `Stmt::Define` RHS, binds the buffer's persistent device
    ///   handle as a borrowed resident GPU handle (zero host->GPU upload and
    ///   zero GPU->host download).
    /// - Otherwise, peeks the device buffer without freeing it, falling back
    ///   to host values when `handle == 0`.
    pub(super) fn gpu_read_call(
        &mut self,
        out: &mut Out<'a>,
        expr_addr: usize,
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
        if self.in_device > 0 && self.gpu_read_bind_addr == Some(expr_addr) {
            self.last_gpu_handle = Some(handle);
            self.last_gpu_handle_is_f16 = false;
            self.last_gpu_handle_borrowed = true;
            Some((gives.clone(), host_vals.to_vec()))
        } else {
            let vals = self.download_gpu_values(out, handle, gives, host_vals, false, false);
            Some((gives.clone(), vals))
        }
    }

    /// Returns the static GPU buffer byte length for a fixed-shape array or
    /// matrix type (`Ty::Array` / `Ty::Matrix`) if all dimensions are known at
    /// compile time and the leaf element type is GPU-supported.
    fn static_gpu_array_byte_len(ty: &Ty, is_f16: bool) -> Option<u64> {
        match ty {
            Ty::Array(of, n) if of.len() == 1 => {
                let elem_bytes = Self::static_gpu_array_byte_len(&of[0], is_f16)?;
                n.checked_mul(elem_bytes)
            }
            Ty::Matrix(of, shape) if of.len() == 1 => {
                let elem_bytes = Self::static_gpu_array_byte_len(&of[0], is_f16)?;
                let mut total = 1u64;
                for &d in shape {
                    total = total.checked_mul(d)?;
                }
                total.checked_mul(elem_bytes)
            }
            Ty::Float(Float::F32) => Some(if is_f16 { 2 } else { 4 }),
            Ty::Float(Float::F64) => Some(8),
            Ty::Int(int) => {
                let bits = int.bits();
                Some(if bits <= 32 { 4 } else { 8 })
            }
            _ => None,
        }
    }

    fn stmt_contains_loop(stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Define { value, .. }
            | Stmt::Assign { value, .. }
            | Stmt::Destructure { value, .. }
            | Stmt::Expr(value) => Self::expr_contains_loop(value),
        }
    }

    fn expr_contains_loop(expr: &Expr) -> bool {
        match expr {
            Expr::Loop(_) => true,
            Expr::Match(m) => {
                Self::expr_contains_loop(&m.of)
                    || m.arms
                        .iter()
                        .any(|arm| arm.body.iter().any(Self::stmt_contains_loop))
            }
            Expr::Lambda(l) => l.body.iter().any(Self::stmt_contains_loop),
            Expr::Call(c) => c.args.iter().any(|a| Self::expr_contains_loop(&a.value)),
            Expr::Tuple { items, .. } | Expr::List { items, .. } => {
                items.iter().any(Self::expr_contains_loop)
            }
            _ => false,
        }
    }

    /// Plans a single static GPU workspace buffer for pure intermediate `for`
    /// bindings inside `std.gpu.run` / `std.gpu.run_f16` using the unified
    /// interval liveness & offset-coloring planner (`scalar::workspace::plan_workspace`).
    ///
    /// Returns `Some((peak_bytes, stmt_idx -> (static_byte_offset, byte_len)))`
    /// when at least two pure intermediate buffers can share one workspace
    /// buffer.
    #[allow(clippy::type_complexity)]
    fn plan_gpu_run_workspace(
        &self,
        init: &'a [Stmt],
        item0: &'a Expr,
        item1: &'a Expr,
        is_f16: bool,
        env: &[Ty],
    ) -> Option<(u64, HashMap<usize, (u64, u64)>)> {
        let mut allocs: Vec<WorkspaceAlloc> = Vec::new();
        let mut stmt_indices: Vec<(usize, u64)> = Vec::new();

        for (idx, stmt) in init.iter().enumerate() {
            let Stmt::Define {
                name,
                var,
                value: rhs @ Expr::For(_),
                ..
            } = stmt
            else {
                continue;
            };
            if *var {
                continue;
            }
            // If `name` is returned directly as `items[0]`, it becomes the
            // persistent owned handle of `buf` and must not live in scratch.
            if matches!(item0, Expr::Name { name: n, .. } if n == name) {
                continue;
            }
            // Skip if shadowed or redefined later in `init`.
            let shadowed = init[(idx + 1)..]
                .iter()
                .any(|s| matches!(s, Stmt::Define { name: d, .. } if d == name));
            if shadowed {
                continue;
            }
            // Reject if any later statement aliases `name` (e.g. `alias = h2`)
            // or if a later statement / `item0` contains a `loop` (so an
            // aliased handle cannot escape through `items[0]`/`items[1]` or
            // overlap with a reused workspace slice, and loop materialization
            // never reads a workspace-backed binding).
            let aliased_or_loop = init[(idx + 1)..].iter().any(|s| match s {
                Stmt::Define {
                    value: Expr::Name { name: src, .. },
                    ..
                }
                | Stmt::Assign {
                    value: Expr::Name { name: src, .. },
                    ..
                }
                | Stmt::Destructure {
                    value: Expr::Name { name: src, .. },
                    ..
                } if src == name => true,
                _ => Self::stmt_contains_loop(s),
            }) || Self::expr_contains_loop(item0);
            if aliased_or_loop {
                continue;
            }
            // Must not be referenced in `items[1]` (the host return value)
            // because `items[1]` may download or read on CPU.
            let mut g_item1 = 0usize;
            let mut c_item1 = 0usize;
            self.count_gpu_vs_cpu_uses_in_expr(name, item1, env, false, &mut g_item1, &mut c_item1);
            if g_item1 > 0 || c_item1 > 0 {
                continue;
            }
            // Must have zero CPU uses across remaining statements and `items[0]`.
            let mut cpu_uses = 0usize;
            let mut last_use = idx;
            for (j, later) in init.iter().enumerate().skip(idx + 1) {
                let mut g = 0usize;
                let mut c = 0usize;
                self.count_gpu_vs_cpu_uses_in_stmts(
                    name,
                    std::slice::from_ref(later),
                    env,
                    false,
                    &mut g,
                    &mut c,
                );
                if c > 0 {
                    cpu_uses += c;
                    break;
                }
                if g > 0 {
                    last_use = j;
                }
            }
            if cpu_uses > 0 {
                continue;
            }
            let mut g0 = 0usize;
            let mut c0 = 0usize;
            self.count_gpu_vs_cpu_uses_in_expr(name, item0, env, false, &mut g0, &mut c0);
            if c0 > 0 {
                continue;
            }
            if g0 > 0 {
                last_use = init.len();
            }
            let ty = self.typed.type_of(rhs, env);
            let Some(byte_len) = Self::static_gpu_array_byte_len(&ty, is_f16) else {
                continue;
            };
            if byte_len == 0 {
                continue;
            }
            let alloc_id = allocs.len();
            allocs.push(WorkspaceAlloc {
                id: alloc_id,
                size: byte_len,
                align: GPU_WORKSPACE_ALIGN,
                start: idx,
                end: last_use,
            });
            stmt_indices.push((idx, byte_len));
        }

        if allocs.len() < 2 {
            return None;
        }
        let plan = plan_workspace(&allocs);
        if plan.peak_bytes == 0 {
            return None;
        }
        let mut by_stmt = HashMap::with_capacity(stmt_indices.len());
        for (k, &(stmt_idx, byte_len)) in stmt_indices.iter().enumerate() {
            by_stmt.insert(stmt_idx, (plan.offsets[k], byte_len));
        }
        Some((plan.peak_bytes, by_stmt))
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
        let saved_gpu_offsets = std::mem::take(&mut out.gpu_offsets);
        let saved_gpu_f16_handles = std::mem::take(&mut out.gpu_f16_handles);
        let saved_gpu_downloaded = std::mem::take(&mut out.gpu_downloaded);
        let prev_resident = self.resident_for_addr;
        let prev_ws_target = self.gpu_workspace_target;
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
        self.in_gpu_run += 1;
        self.last_gpu_handle = None;
        self.last_gpu_offset = 0;

        let (next_vals, result_vals, kept_handle, ws_handle) = if let Some((last, init)) =
            lambda.body.split_last()
            && let Stmt::Expr(Expr::Tuple { items, .. }) = last
            && items.len() == 2
        {
            // Plan a single static GPU workspace buffer for all pure
            // intermediate `for` bindings in `init` so non-overlapping stages
            // share one pre-allocated MTLBuffer/VkBuffer at static byte offsets.
            let ws_plan = self.plan_gpu_run_workspace(init, &items[0], &items[1], false, env);
            let (ws_handle, ws_offsets) = if let Some((peak_bytes, offsets)) = ws_plan {
                let null_ptr = out.constant(form::Constant::Null, form::Type::Address);
                let sz_val = out.int(form::Bits::B64, i128::from(peak_bytes));
                let h = self.call_runtime(
                    out,
                    Runtime::GpuUpload,
                    vec![null_ptr, sz_val],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0];
                (Some(h), offsets)
            } else {
                (None, HashMap::new())
            };

            // Lower statements preceding the returned `(next, result)` tuple.
            // Only a top-level `x = for ...` binding may keep its output
            // resident on the GPU; any host read of `x` will materialize it
            // via `OP_DOWNLOAD_PEEK`.
            for (stmt_idx, stmt) in init.iter().enumerate() {
                self.resident_for_addr = match stmt {
                    Stmt::Define {
                        value: rhs @ Expr::For(_),
                        ..
                    } => Some(addr(rhs)),
                    _ => None,
                };
                self.gpu_workspace_target = ws_handle
                    .and_then(|h| ws_offsets.get(&stmt_idx).map(|&(off, sz)| (h, off, sz)));
                let _ = self.block(out, std::slice::from_ref(stmt), env);
                self.gpu_workspace_target = None;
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
            (next_vals, res_vals, item0_handle, ws_handle)
        } else {
            self.resident_for_addr = None;
            let raw_pair_vals = self.block(out, &lambda.body, env);
            let pair_ty = Ty::Tuple(vec![inner_ty.clone(), r_ty]);
            let pair_vals = self.open(out, &pair_ty, &raw_pair_vals);
            if pair_vals.len() < inner_scalar_count {
                self.in_gpu_run -= 1;
                self.in_device -= 1;
                self.resident_for_addr = prev_resident;
                self.gpu_workspace_target = prev_ws_target;
                self.last_gpu_handle = None;
                self.last_gpu_offset = 0;
                out.names_mut().truncate(saved_names_len);
                out.gpu_handles = saved_gpu_handles;
                out.gpu_offsets = saved_gpu_offsets;
                out.gpu_f16_handles = saved_gpu_f16_handles;
                out.gpu_downloaded = saved_gpu_downloaded;
                self.gpu_run_temp_handles = saved_temps;
                return None;
            }
            (
                pair_vals[..inner_scalar_count].to_vec(),
                pair_vals[inner_scalar_count..].to_vec(),
                None,
                None,
            )
        };

        self.in_gpu_run -= 1;
        self.in_device -= 1;
        self.resident_for_addr = prev_resident;
        self.gpu_workspace_target = prev_ws_target;
        self.last_gpu_handle = None;
        self.last_gpu_offset = 0;
        self.last_gpu_handle_borrowed = false;

        // Free any intermediate resident GPU buffers created during this step,
        // release the single static workspace buffer back to the GPU pool,
        // and free `old_handle` if replaced by a new buffer. Only `old_handle`
        // or a freshly created handle in `temps` may be adopted as the new
        // owned handle of `buf`; a borrowed handle from `std.gpu.read` must not
        // be aliased or freed.
        let temps = std::mem::replace(&mut self.gpu_run_temp_handles, saved_temps);
        let (next_vals, kept_handle) = match kept_handle {
            Some(h) if h == old_handle || temps.contains(&h) => (next_vals, Some(h)),
            Some(borrowed_h) => {
                let materialized =
                    self.download_gpu_values(out, borrowed_h, &inner_ty, &next_vals, false, false);
                (materialized, None)
            }
            None => (next_vals, None),
        };
        for h in temps {
            if Some(h) != kept_handle {
                let _ = self.call_runtime(out, Runtime::GpuFree, vec![h], Vec::new());
            }
        }
        if let Some(ws_h) = ws_handle {
            let _ = self.call_runtime(out, Runtime::GpuFree, vec![ws_h], Vec::new());
        }
        if Some(old_handle) != kept_handle {
            let _ = self.call_runtime(out, Runtime::GpuFree, vec![old_handle], Vec::new());
        }

        let new_handle = if let Some(h) = kept_handle {
            h
        } else {
            self.upload_gpu_values(out, &inner_ty, &next_vals)
        };

        out.names_mut().truncate(saved_names_len);
        out.gpu_handles = saved_gpu_handles;
        out.gpu_offsets = saved_gpu_offsets;
        out.gpu_f16_handles = saved_gpu_f16_handles;
        out.gpu_downloaded = saved_gpu_downloaded;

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
        let old_packed = buf_vals[1..].to_vec();
        let byte_len = total * 2;
        let old_host_f32 = {
            let zero64 = out.int(form::Bits::B64, 0);
            let is_zero = out.compare(form::Compare::Equal, old_handle, zero64);
            let gpu_blk = out.new_block();
            let cpu_blk = out.new_block();
            let done_blk = out.new_block();
            let f32_types: Vec<form::Type> = if self.is_boxed_array(&f32_ty) {
                vec![form::Type::Address]
            } else {
                vec![form::Type::Float(form::FloatBits::F32); total as usize]
            };
            let done_params: Vec<form::Value> = f32_types.iter().map(|&t| out.fresh(t)).collect();
            out.blocks[done_blk].params = done_params.clone();
            out.switch_to(is_zero, vec![gpu_blk, cpu_blk]);

            out.current = gpu_blk;
            let dummy_vals: Vec<form::Value> = f32_types
                .iter()
                .map(|&t| match t {
                    form::Type::Address => out.constant(form::Constant::Null, t),
                    form::Type::Float(bits) => out.float(bits, 0),
                    form::Type::Int(bits) => out.int(bits, 0),
                    form::Type::Vector(_) => unreachable!("scalar element"),
                })
                .collect();
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: dummy_vals,
            });

            out.current = cpu_blk;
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
            let unpacked = self.unpack_f16_ptr_to_f32_array(out, old_packed_ptr, &f32_ty, total)?;
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: unpacked,
            });

            out.current = done_blk;
            done_params
        };
        let f32_scalar_count = old_host_f32.len();

        let saved_names_len = out.names().len();
        let saved_gpu_handles = std::mem::take(&mut out.gpu_handles);
        let saved_gpu_offsets = std::mem::take(&mut out.gpu_offsets);
        let saved_gpu_f16_handles = std::mem::take(&mut out.gpu_f16_handles);
        let saved_gpu_downloaded = std::mem::take(&mut out.gpu_downloaded);
        let prev_resident = self.resident_for_addr;
        let prev_ws_target = self.gpu_workspace_target;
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
        self.in_gpu_run += 1;
        self.in_f16_device += 1;
        self.last_gpu_handle = None;
        self.last_gpu_offset = 0;
        self.last_gpu_handle_is_f16 = false;

        let (next_f32_vals, result_vals, kept_handle, ws_handle) = if let Some((last, init)) =
            lambda.body.split_last()
            && let Stmt::Expr(Expr::Tuple { items, .. }) = last
            && items.len() == 2
        {
            let ws_plan = self.plan_gpu_run_workspace(init, &items[0], &items[1], true, env);
            let (ws_handle, ws_offsets) = if let Some((peak_bytes, offsets)) = ws_plan {
                let null_ptr = out.constant(form::Constant::Null, form::Type::Address);
                let sz_val = out.int(form::Bits::B64, i128::from(peak_bytes));
                let h = self.call_runtime(
                    out,
                    Runtime::GpuUpload,
                    vec![null_ptr, sz_val],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0];
                (Some(h), offsets)
            } else {
                (None, HashMap::new())
            };

            for (stmt_idx, stmt) in init.iter().enumerate() {
                self.resident_for_addr = match stmt {
                    Stmt::Define {
                        value: rhs @ Expr::For(_),
                        ..
                    } => Some(addr(rhs)),
                    _ => None,
                };
                self.gpu_workspace_target = ws_handle
                    .and_then(|h| ws_offsets.get(&stmt_idx).map(|&(off, sz)| (h, off, sz)));
                let _ = self.block(out, std::slice::from_ref(stmt), env);
                self.gpu_workspace_target = None;
                self.resident_for_addr = None;
            }
            let (next_vals, item0_handle) = match &items[0] {
                Expr::Name { name, .. } if out.find(name).is_some() => {
                    let at = out.find(name).expect("checked");
                    let nty = out.names()[at].ty.clone();
                    let nraw = out.read(at);
                    if let Some(&h) = out.gpu_handles.get(name) {
                        let is_f16 = out.gpu_f16_handles.contains(name);
                        if is_f16 && (h == old_handle || self.gpu_run_temp_handles.contains(&h)) {
                            (self.held_as(out, &nty, &f32_ty, nraw), Some(h))
                        } else {
                            let materialized =
                                self.download_gpu_values(out, h, &nty, &nraw, false, is_f16);
                            (self.held_as(out, &nty, &f32_ty, materialized), None)
                        }
                    } else {
                        (self.held_as(out, &nty, &f32_ty, nraw), None)
                    }
                }
                Expr::For(_) => {
                    self.resident_for_addr = Some(addr(&items[0]));
                    self.last_gpu_handle = None;
                    self.last_gpu_handle_is_f16 = false;
                    let (nty, nraw) = self.expr(out, &items[0], env);
                    self.resident_for_addr = None;
                    let h = if self.last_gpu_handle_is_f16 {
                        self.last_gpu_handle.take()
                    } else {
                        self.last_gpu_handle = None;
                        None
                    };
                    self.last_gpu_handle_is_f16 = false;
                    (self.held_as(out, &nty, &f32_ty, nraw), h)
                }
                _ => {
                    self.resident_for_addr = None;
                    let (nty, nraw) = self.expr(out, &items[0], env);
                    (self.held_as(out, &nty, &f32_ty, nraw), None)
                }
            };
            self.resident_for_addr = None;
            let (res_ty, res_raw) = self.expr(out, &items[1], env);
            let res_vals = self.held_as(out, &res_ty, &r_ty, res_raw);
            (next_vals, res_vals, item0_handle, ws_handle)
        } else {
            self.resident_for_addr = None;
            let raw_pair_vals = self.block(out, &lambda.body, env);
            let pair_ty = Ty::Tuple(vec![f32_ty.clone(), r_ty]);
            let pair_vals = self.open(out, &pair_ty, &raw_pair_vals);
            if pair_vals.len() < f32_scalar_count {
                self.in_f16_device -= 1;
                self.in_gpu_run -= 1;
                self.in_device -= 1;
                self.resident_for_addr = prev_resident;
                self.gpu_workspace_target = prev_ws_target;
                self.last_gpu_handle = None;
                self.last_gpu_offset = 0;
                self.last_gpu_handle_is_f16 = false;
                out.names_mut().truncate(saved_names_len);
                out.gpu_handles = saved_gpu_handles;
                out.gpu_offsets = saved_gpu_offsets;
                out.gpu_f16_handles = saved_gpu_f16_handles;
                out.gpu_downloaded = saved_gpu_downloaded;
                self.gpu_run_temp_handles = saved_temps;
                return None;
            }
            (
                pair_vals[..f32_scalar_count].to_vec(),
                pair_vals[f32_scalar_count..].to_vec(),
                None,
                None,
            )
        };

        self.in_f16_device -= 1;
        self.in_gpu_run -= 1;
        self.in_device -= 1;
        self.resident_for_addr = prev_resident;
        self.gpu_workspace_target = prev_ws_target;
        self.last_gpu_handle = None;
        self.last_gpu_offset = 0;
        self.last_gpu_handle_is_f16 = false;

        out.names_mut().truncate(saved_names_len);
        out.gpu_handles = saved_gpu_handles;
        out.gpu_offsets = saved_gpu_offsets;
        out.gpu_f16_handles = saved_gpu_f16_handles;
        out.gpu_downloaded = saved_gpu_downloaded;

        let temps = std::mem::replace(&mut self.gpu_run_temp_handles, saved_temps);
        for h in temps {
            if Some(h) != kept_handle {
                let _ = self.call_runtime(out, Runtime::GpuFree, vec![h], Vec::new());
            }
        }
        if let Some(ws_h) = ws_handle {
            let _ = self.call_runtime(out, Runtime::GpuFree, vec![ws_h], Vec::new());
        }
        if Some(old_handle) != kept_handle {
            let _ = self.call_runtime(out, Runtime::GpuFree, vec![old_handle], Vec::new());
        }

        let (new_handle, next_packed_vals) = if kept_handle == Some(old_handle) {
            (old_handle, old_packed)
        } else if let Some(h) = kept_handle {
            let zero64 = out.int(form::Bits::B64, 0);
            let is_zero = out.compare(form::Compare::Equal, h, zero64);
            let gpu_blk = out.new_block();
            let cpu_blk = out.new_block();
            let done_blk = out.new_block();
            let done_params: Vec<form::Value> = old_packed
                .iter()
                .map(|&v| out.fresh(out.types[v.0]))
                .collect();
            out.blocks[done_blk].params = done_params.clone();
            out.switch_to(is_zero, vec![gpu_blk, cpu_blk]);

            out.current = gpu_blk;
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: old_packed,
            });

            out.current = cpu_blk;
            let (_, packed_vals) =
                self.pack_f32_array_to_f16(out, &f32_ty, &next_f32_vals, &packed_ty, total)?;
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: packed_vals,
            });

            out.current = done_blk;
            (h, done_params)
        } else {
            let (next_packed_ptr, packed_vals) =
                self.pack_f32_array_to_f16(out, &f32_ty, &next_f32_vals, &packed_ty, total)?;
            let blen = out.int(form::Bits::B64, i128::from(byte_len));
            let uploaded = self.call_runtime(
                out,
                Runtime::GpuUpload,
                vec![next_packed_ptr, blen],
                vec![form::Type::Int(form::Bits::B64)],
            )[0];
            (uploaded, packed_vals)
        };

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
    pub(super) fn gpu_element_type(&self, ty: &Ty) -> Option<ElementType> {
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
    pub(super) fn narrow_gpu_loaded_scalar(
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
        if let Ty::DynArray(of, dims) = &ty {
            return self.lower_dyn_array_op(
                out, expr, &ty, &of[0], dims, unary, float_bin, left, right, env,
            );
        }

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
                let lhs_opened = lhs.map(|(lt, lv)| {
                    if matches!(lt, Ty::Float(_)) {
                        (lt, lv.to_vec())
                    } else {
                        (lt, self.open(out, lt, lv))
                    }
                });
                let rhs_opened = if matches!(rhs.0, Ty::Float(_)) {
                    rhs.1.to_vec()
                } else {
                    self.open(out, rhs.0, rhs.1)
                };
                let fields: Vec<Ty> = self.typed.defs.fields[*s]
                    .iter()
                    .map(|f| f.subst(args))
                    .collect();
                let mut result = Vec::new();
                let mut l_off = 0usize;
                let mut r_off = 0usize;
                for ft in &fields {
                    let n = self.scalars(ft).len();
                    let l_slice = lhs_opened.as_ref().map(|(lt, lv)| {
                        if matches!(lt, Ty::Float(_)) {
                            (*lt, lv.as_slice())
                        } else {
                            let s = &lv[l_off..l_off + n];
                            l_off += n;
                            (ft, s)
                        }
                    });
                    let r_slice = if matches!(rhs.0, Ty::Float(_)) {
                        (rhs.0, rhs_opened.as_slice())
                    } else {
                        let s = &rhs_opened[r_off..r_off + n];
                        r_off += n;
                        (ft, s)
                    };
                    result.extend(
                        self.lower_vector_field_op(
                            out, expr, ft, unary, float_bin, l_slice, r_slice,
                        ),
                    );
                }
                self.close(out, ty, result)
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
        if let Ty::DynArray(of, dims) = &ty {
            return self.lower_dyn_map(out, expr, call, &ty, &of[0], dims, env);
        }
        let (_, size) = ty.elements().expect("checked");
        if size == 0 {
            return (ty.clone(), Vec::new());
        }
        let fn_arg = &call.args[0].value;
        let arr_arg = &call.args[1].value;

        let arr_is_fused = match arr_arg {
            Expr::Name { name, .. } => out.fused_producers.contains_key(name),
            Expr::For(f) => {
                !f.indices.is_empty()
                    && self.is_pure_elementwise_for_body(&f.round.body, env)
                    && self
                        .resolve_pure_map_callee(out, call, fn_arg, env)
                        .is_some()
            }
            _ => false,
        };
        if arr_is_fused {
            let saved_names_len = out.names().len();
            let extracted_spec = if self.in_device > 0
                && !self.in_comptime
                && !self.in_gpu_kernel
                && self.skip_for_addr != Some(addr(expr))
            {
                match self.extract_fused_map_kernel(
                    out,
                    &ty,
                    call,
                    fn_arg,
                    arr_arg,
                    ReductionKind::None,
                    env,
                ) {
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
                let result =
                    self.dispatch_ew_gpu_or_cpu(out, expr, &ty, spec, |this, out, home| {
                        this.lower_fused_map_cpu(out, &ty, Some(home), call, fn_arg, arr_arg, env);
                    });
                out.names_mut().truncate(saved_names_len);
                return result;
            }
            out.names_mut().truncate(saved_names_len);
            let vals = self.lower_fused_map_cpu(out, &ty, None, call, fn_arg, arr_arg, env);
            return (ty, vals);
        }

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
            dynamic_total_binding: None,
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
            dynamic_total_binding: None,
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

        let bindings_res = self.build_gpu_bindings(out, spec, None);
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
        let static_gx = out.int(form::Bits::B32, 0);
        let res = self.call_runtime(
            out,
            Runtime::GpuDispatch,
            vec![
                kid,
                blob_addr,
                bindings_ptr,
                bcount,
                static_gx,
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
        if let Ty::DynArray(of, dims) = &ty {
            return self.lower_dyn_zeros(out, &ty, &of[0], dims);
        }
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

    /// Lowers `reshape(...)` / `reshape[d0, d1, ...](...)` by zero-copy
    /// row-major reinterpretation when source and destination share the same
    /// boxing representation, or boxing/unboxing when crossing the threshold.
    pub(super) fn reshape_call(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a crate::parser::Call,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let dst_ty = self.typed.type_of(expr, env);
        let arg = &call.args[0].value;
        let (elem, total) = dst_ty.elements().expect("checked");
        if total == 0 {
            let _ = self.expr(out, arg, env);
            return (dst_ty, Vec::new());
        }
        let dst_boxed = self.is_boxed_array(&dst_ty);
        let home = if let Expr::Name { name, .. } = arg
            && (self.in_gpu_kernel || !out.gpu_handles.contains_key(name))
            && let Some(at) = out.find(name)
        {
            out.names()[at].home.clone()
        } else if self.in_gpu_kernel
            && let Some(path) = field_access_path(arg)
        {
            out.field_homes.get(&path).cloned()
        } else {
            None
        };
        if let Some(home) = home {
            if dst_boxed {
                if self.in_gpu_kernel {
                    return (dst_ty, vec![home.frame]);
                }
                let (ptr, _, stride) = self.alloc_boxed_array(out, elem, total);
                let byte_len = out.int(form::Bits::B64, i128::from(total * stride));
                let _ = self.call_runtime(
                    out,
                    Runtime::Copy,
                    vec![ptr, home.frame, byte_len],
                    Vec::new(),
                );
                return (dst_ty, vec![ptr]);
            }
            let loaded =
                self.load_subarray(out, home.frame, &home.scalars, home.stride, total, &dst_ty);
            return (dst_ty, loaded);
        }
        let (src_ty, src_vals) = self.expr(out, arg, env);
        let src_boxed = self.is_boxed_array(&src_ty);
        if src_boxed == dst_boxed {
            return (dst_ty, src_vals);
        }
        let kinds = self.scalars(elem);
        let (places, stride) = form::element(&kinds);
        let scalars: Vec<(form::Type, u64)> = kinds.into_iter().zip(places).collect();
        if src_boxed {
            let loaded = self.load_subarray(out, src_vals[0], &scalars, stride, total, &dst_ty);
            return (dst_ty, loaded);
        }
        let ptr = if self.in_gpu_kernel {
            out.emit(
                form::Op::Frame {
                    bytes: (total * stride).max(1),
                },
                vec![form::Type::Address],
            )[0]
        } else {
            self.alloc_boxed_array(out, elem, total).0
        };
        self.store_subarray(out, ptr, (&scalars, stride), total, (&src_ty, &src_vals));
        (dst_ty, vec![ptr])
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

    /// Returns whether `expr` is a single GPU kernel operation (a `for`
    /// comprehension, a `sum`/`mean` reduction, or a scalar-scaled reduction
    /// such as `0.5 * sum(for ...)`).
    fn expr_is_single_gpu_op(expr: &Expr) -> bool {
        match expr {
            Expr::For(_) => true,
            Expr::Call(c)
                if c.qualifier.is_none()
                    && matches!(c.callee.as_str(), "sum" | "mean")
                    && c.args.len() == 1 =>
            {
                true
            }
            Expr::Arith { left, right, .. } => {
                (Self::expr_is_single_gpu_op(left) && !matches!(right.as_ref(), Expr::For(_)))
                    || (Self::expr_is_single_gpu_op(right)
                        && !matches!(left.as_ref(), Expr::For(_)))
            }
            _ => false,
        }
    }

    /// Returns whether `instance` at `call` is a tiny pure single-kernel GPU
    /// helper (such as `error`, `affine`, `mat_t_vec`, or `energy`) that can
    /// be lowered in place inside `with device(gpu)` so resident GPU buffer
    /// handles flow across its boundary without CPU downloads.
    pub(super) fn is_inlinable_gpu_helper(&self, instance: &Instance, call: &Call) -> bool {
        let Template::Free(f) = instance.template else {
            return false;
        };
        if self.inlining_gpu_helpers.contains(&f) {
            return false;
        }
        let defs = self.typed.defs;
        if !defs.signatures[f].effects.is_empty() {
            return false;
        }
        if call.args.iter().any(|a| a.given_back) {
            return false;
        }
        let func = &defs.file.functions[f];
        if func.body.len() != 1 {
            return false;
        }
        let Stmt::Expr(body_expr) = &func.body[0] else {
            return false;
        };
        if !Self::expr_is_single_gpu_op(body_expr) {
            return false;
        }
        // Guard against direct self-recursion.
        let fname = written_name(&func.name);
        !exprs(values(&func.body))
            .into_iter()
            .any(|e| matches!(e, Expr::Call(c) if c.qualifier.is_none() && c.callee == fname))
    }

    /// Lowers a single-kernel GPU helper in place, forwarding any resident GPU
    /// buffer handles on its arguments without downloading them to CPU, and
    /// propagating `OUT_RESIDENT` if the caller requested a resident result.
    pub(super) fn in_place_gpu_helper(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a Call,
        instance: Instance,
        gives: Ty,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let Template::Free(helper_id) = instance.template else {
            unreachable!("is_inlinable_gpu_helper only allows Template::Free");
        };
        let typed = self.typed;
        let defs = typed.defs;
        let inner = typed.env_of(&Callee::Run(instance.clone(), gives.clone()));
        let view = defs.view(instance.template);
        let params: Vec<(String, Ty)> = (view.params.iter())
            .map(|(n, t)| (n.clone(), t.subst(&instance.args)))
            .collect();

        let mut args: Vec<Option<Bound<'a>>> = vec![None; params.len()];
        let mut callee_gpu_handles: HashMap<String, form::Value> = HashMap::new();
        let mut callee_gpu_offsets: HashMap<String, u64> = HashMap::new();
        let mut callee_gpu_f16: HashSet<String> = HashSet::new();

        for (arg, at) in call.args.iter().zip(
            params_of(&params, defs.by_position(instance.template), &call.args).expect("checked"),
        ) {
            if let Expr::Name { name, .. } = &arg.value
                && let Some(&handle) = out.gpu_handles.get(name)
                && let Some(bound_at) = out.find(name)
            {
                let b_ty = out.names()[bound_at].ty.clone();
                let b_vals = out.read(bound_at);
                let held = self.held_as(out, &b_ty, &params[at].1, b_vals);
                let param_name = params[at].0.clone();
                callee_gpu_handles.insert(param_name.clone(), handle);
                if let Some(&off) = out.gpu_offsets.get(name)
                    && off > 0
                {
                    callee_gpu_offsets.insert(param_name.clone(), off);
                }
                if out.gpu_f16_handles.contains(name) {
                    callee_gpu_f16.insert(param_name.clone());
                }
                args[at] = Some(Bound {
                    name: param_name,
                    ty: params[at].1.clone(),
                    values: held,
                    func: None,
                    home: None,
                    comptime: None,
                });
            } else {
                args[at] = Some(self.argument(out, &arg.value, &params[at], env));
            }
        }
        for (at, default) in defs.left_out(call) {
            args[at] = Some(self.argument(out, default, &params[at], &inner));
        }

        let want_resident = self.resident_for_addr == Some(addr(expr));
        let prev_resident = self.resident_for_addr;
        self.resident_for_addr = if want_resident
            && let [Stmt::Expr(inner_for @ Expr::For(_))] = view.f.body.as_slice()
        {
            Some(addr(inner_for))
        } else {
            None
        };

        let frame = args.into_iter().map(|a| a.expect("given")).collect();
        let limits = out.frames.iter().map(Vec::len).collect();
        out.frames.push(frame);
        let caller = std::mem::replace(&mut out.at, out.frames.len() - 1);
        let saved_gpu_handles = std::mem::replace(&mut out.gpu_handles, callee_gpu_handles);
        let saved_gpu_offsets = std::mem::replace(&mut out.gpu_offsets, callee_gpu_offsets);
        let saved_gpu_f16 = std::mem::replace(&mut out.gpu_f16_handles, callee_gpu_f16);
        let saved_gpu_owners = std::mem::take(&mut out.gpu_handle_owners);
        let saved_gpu_downloaded = std::mem::take(&mut out.gpu_downloaded);
        let saved_fused = std::mem::take(&mut out.fused_producers);
        let written = out.written;
        if !of_prelude(view.f.pos) {
            out.written = form::names::intern(&self.name_of(&instance));
        }
        self.inlining_gpu_helpers.insert(helper_id);
        let code = Code::Stmts(&view.f.body);
        let mut result = self.leaving(out, code, &instance.args, (&gives, false), limits);
        self.inlining_gpu_helpers.remove(&helper_id);
        out.written = written;
        out.gpu_handles = saved_gpu_handles;
        out.gpu_offsets = saved_gpu_offsets;
        out.gpu_f16_handles = saved_gpu_f16;
        out.gpu_handle_owners = saved_gpu_owners;
        out.gpu_downloaded = saved_gpu_downloaded;
        out.fused_producers = saved_fused;
        out.frames.pop();
        out.at = caller;
        self.resident_for_addr = prev_resident;
        if gives == Ty::Nothing {
            result.clear();
        }
        (gives, result)
    }

    /// Returns whether `expr` can produce a resident GPU buffer handle when
    /// bound to a local variable inside `with device(gpu)`.
    pub(super) fn expr_supports_gpu_resident(&self, expr: &'a Expr, env: &[Ty]) -> bool {
        match expr {
            Expr::For(_) => true,
            Expr::Call(call) => {
                if call.qualifier.is_none()
                    && matches!(call.callee.as_str(), "sum" | "mean")
                    && call.args.len() == 1
                {
                    return true;
                }
                if let Callee::Run(inst, _) = self.typed.callee(call, env)
                    && self.is_inlinable_gpu_helper(&inst, call)
                {
                    let Template::Free(f) = inst.template else {
                        return false;
                    };
                    matches!(
                        self.typed.defs.file.functions[f].body.as_slice(),
                        [Stmt::Expr(Expr::For(_))]
                    )
                } else {
                    false
                }
            }
            Expr::Match(m) => {
                m.arms.len() == 1
                    && matches!(&m.of, Expr::Tuple { items, .. } if items.is_empty())
                    && matches!(&m.arms[0].pattern, Pattern::Bind { name, .. } if name == "_")
                    && match m.arms[0].body.last() {
                        Some(Stmt::Expr(e)) if self.expr_supports_gpu_resident(e, env) => true,
                        Some(Stmt::Expr(Expr::Name { name: ret, .. })) => m.arms[0]
                            .body
                            .iter()
                            .any(|s| matches!(s, Stmt::Define { name, .. } if name == ret)),
                        _ => false,
                    }
            }
            _ => false,
        }
    }

    /// Decides whether an immutable GPU array or scalar reduction binding `name`
    /// defined before `rest` should stay GPU-resident (`OUT_RESIDENT`) so
    /// downstream GPU kernels consume its handle via `BINDING_RESIDENT` or
    /// consecutive GPU kernels batch into one command buffer before the first
    /// cached CPU read of `name`.
    pub(super) fn should_keep_gpu_resident(
        &self,
        name: &str,
        rest: &'a [Stmt],
        env: &[Ty],
    ) -> bool {
        let mut gpu_uses = 0usize;
        let mut cpu_uses = 0usize;
        self.count_gpu_vs_cpu_uses_in_stmts(name, rest, env, false, &mut gpu_uses, &mut cpu_uses);
        if gpu_uses > 0 {
            return true;
        }
        cpu_uses > 0 && self.has_gpu_op_before_cpu_use(name, rest, env)
    }

    /// Returns whether `l` is a counted range loop with no early exit that
    /// updates `name` exclusively via top-level unconditional whole-variable
    /// GPU-resident assignments (e.g. Newton-Schulz iterations in `muon.step`).
    pub(super) fn loop_can_carry_gpu_mut(
        &self,
        name: &str,
        l: &'a crate::parser::Loop,
        env: &[Ty],
    ) -> bool {
        if l.range.is_none() || l.over.is_some() || super::can_stop(&l.body) {
            return false;
        }
        if let Some(r) = &l.range
            && (self.expr_has_unsafe_mut_use(name, &r.from, env, false)
                || self.expr_has_unsafe_mut_use(name, &r.to, env, false)
                || r.name == name)
        {
            return false;
        }
        let mut saw_gpu_assign = false;
        for stmt in &l.body {
            match stmt {
                Stmt::Define {
                    name: d,
                    var,
                    value,
                    ..
                } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, false) {
                        return false;
                    }
                    if d == name {
                        if *var
                            || self.typed.widened.contains_key(&addr(value))
                            || self.typed.wrapped.contains_key(&addr(value))
                            || !self.expr_supports_gpu_resident(value, env)
                        {
                            return false;
                        }
                        saw_gpu_assign = true;
                    }
                }
                Stmt::Assign {
                    name: a,
                    fields,
                    at,
                    value,
                    ..
                } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, false) {
                        return false;
                    }
                    if let Some(boxed_at) = at
                        && (self.expr_has_unsafe_mut_use(name, &boxed_at.0, env, false)
                            || self.expr_has_unsafe_mut_use(name, &boxed_at.1, env, false))
                    {
                        return false;
                    }
                    if a == name {
                        if !fields.is_empty()
                            || at.is_some()
                            || self.typed.widened.contains_key(&addr(value))
                            || self.typed.wrapped.contains_key(&addr(value))
                            || !self.expr_supports_gpu_resident(value, env)
                        {
                            return false;
                        }
                        saw_gpu_assign = true;
                    }
                }
                Stmt::Destructure { pattern, value, .. } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, false)
                        || pattern_names(pattern).iter().any(|(n, _)| *n == name)
                    {
                        return false;
                    }
                }
                Stmt::Expr(e) => {
                    if self.expr_has_unsafe_mut_use(name, e, env, false) {
                        return false;
                    }
                }
            }
        }
        saw_gpu_assign
    }

    /// Decides whether a `mut` GPU array binding `name` (either at its initial
    /// `Stmt::Define` or at a whole-variable `Stmt::Assign`) can safely stay
    /// GPU-resident (`OUT_RESIDENT`) until its next whole-variable overwrite
    /// or block exit (e.g. straight-line gradient accumulators in `autodiff` or
    /// loop-carried Newton-Schulz matrices in `muon.step`).
    /// Rejects variables mutated inside unsafe nested loops/matches, partially
    /// assigned (field/index), or passed as `mut` arguments.
    pub(super) fn should_keep_mut_gpu_resident(
        &self,
        name: &str,
        rest: &'a [Stmt],
        env: &[Ty],
    ) -> bool {
        let mut gpu_uses = 0usize;
        let mut cpu_uses = 0usize;
        let mut saw_gpu_op_before_cpu = false;
        let mut seen_cpu = false;
        for stmt in rest {
            match stmt {
                Stmt::Define {
                    name: def_name,
                    value,
                    ..
                } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, true) {
                        return false;
                    }
                    let prev_c = cpu_uses;
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name,
                        value,
                        env,
                        false,
                        &mut gpu_uses,
                        &mut cpu_uses,
                    );
                    if cpu_uses > prev_c {
                        seen_cpu = true;
                    } else if !seen_cpu && self.expr_has_gpu_dispatch(value, env) {
                        saw_gpu_op_before_cpu = true;
                    }
                    if def_name == name {
                        break;
                    }
                }
                Stmt::Assign {
                    name: assign_name,
                    fields,
                    at,
                    value,
                    ..
                } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, true) {
                        return false;
                    }
                    if let Some(boxed_at) = at
                        && (self.expr_has_unsafe_mut_use(name, &boxed_at.0, env, false)
                            || self.expr_has_unsafe_mut_use(name, &boxed_at.1, env, false))
                    {
                        return false;
                    }
                    if assign_name == name {
                        if !fields.is_empty() || at.is_some() {
                            return false;
                        }
                        // Whole-variable overwrite in this block: count uses in
                        // the RHS (which reads the current version of `name`),
                        // then stop scanning since this version is now dead.
                        self.count_gpu_vs_cpu_uses_in_expr(
                            name,
                            value,
                            env,
                            false,
                            &mut gpu_uses,
                            &mut cpu_uses,
                        );
                        break;
                    }
                    let prev_c = cpu_uses;
                    self.count_gpu_vs_cpu_uses_in_stmts(
                        name,
                        std::slice::from_ref(stmt),
                        env,
                        false,
                        &mut gpu_uses,
                        &mut cpu_uses,
                    );
                    if cpu_uses > prev_c {
                        seen_cpu = true;
                    } else if !seen_cpu && self.stmt_has_gpu_dispatch(stmt, env) {
                        saw_gpu_op_before_cpu = true;
                    }
                }
                Stmt::Destructure { pattern, value, .. } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, true) {
                        return false;
                    }
                    let prev_c = cpu_uses;
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name,
                        value,
                        env,
                        false,
                        &mut gpu_uses,
                        &mut cpu_uses,
                    );
                    if cpu_uses > prev_c {
                        seen_cpu = true;
                    } else if !seen_cpu && self.expr_has_gpu_dispatch(value, env) {
                        saw_gpu_op_before_cpu = true;
                    }
                    if pattern_names(pattern).iter().any(|(n, _)| *n == name) {
                        break;
                    }
                }
                Stmt::Expr(e) => {
                    if self.expr_has_unsafe_mut_use(name, e, env, true) {
                        return false;
                    }
                    let prev_c = cpu_uses;
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name,
                        e,
                        env,
                        false,
                        &mut gpu_uses,
                        &mut cpu_uses,
                    );
                    if cpu_uses > prev_c {
                        seen_cpu = true;
                    } else if !seen_cpu && self.expr_has_gpu_dispatch(e, env) {
                        saw_gpu_op_before_cpu = true;
                    }
                }
            }
        }
        gpu_uses > 0 || (cpu_uses > 0 && saw_gpu_op_before_cpu)
    }

    /// Returns whether `expr` mutates `name` inside a nested control-flow
    /// construct (`loop`, `match`, `lambda`) or passes `name` as a `mut` arg.
    fn expr_has_unsafe_mut_use(
        &self,
        name: &str,
        expr: &'a Expr,
        env: &[Ty],
        allow_carried_loop: bool,
    ) -> bool {
        match expr {
            Expr::Call(c) => c.args.iter().any(|a| {
                (a.given_back && {
                    let mut root = &a.value;
                    while let Expr::Index { of, .. } | Expr::Field { of, .. } = root {
                        root = of;
                    }
                    matches!(root, Expr::Name { name: n, .. } if n == name)
                }) || self.expr_has_unsafe_mut_use(name, &a.value, env, false)
            }),
            Expr::Loop(l) => {
                if allow_carried_loop && self.loop_can_carry_gpu_mut(name, l, env) {
                    return false;
                }
                l.range.as_ref().is_some_and(|r| {
                    self.expr_has_unsafe_mut_use(name, &r.from, env, false)
                        || self.expr_has_unsafe_mut_use(name, &r.to, env, false)
                }) || l
                    .over
                    .as_ref()
                    .is_some_and(|o| self.expr_has_unsafe_mut_use(name, &o.value, env, false))
                    || self.stmts_mutate_var(name, &l.body, env)
            }
            Expr::Match(m) => {
                self.expr_has_unsafe_mut_use(name, &m.of, env, false)
                    || m.arms
                        .iter()
                        .any(|arm| self.stmts_mutate_var(name, &arm.body, env))
            }
            Expr::Lambda(l) => {
                !l.params.iter().any(|(p, _)| p == name)
                    && self.stmts_mutate_var(name, &l.body, env)
            }
            Expr::Arith { left, right, .. } => {
                self.expr_has_unsafe_mut_use(name, left, env, false)
                    || self.expr_has_unsafe_mut_use(name, right, env, false)
            }
            Expr::Field { of, .. } => self.expr_has_unsafe_mut_use(name, of, env, false),
            Expr::Index { of, index, .. } => {
                self.expr_has_unsafe_mut_use(name, of, env, false)
                    || self.expr_has_unsafe_mut_use(name, index, env, false)
            }
            Expr::Slice { of, from, to, .. } => {
                self.expr_has_unsafe_mut_use(name, of, env, false)
                    || from
                        .as_ref()
                        .is_some_and(|f| self.expr_has_unsafe_mut_use(name, f, env, false))
                    || to
                        .as_ref()
                        .is_some_and(|t| self.expr_has_unsafe_mut_use(name, t, env, false))
            }
            Expr::Tuple { items, .. } | Expr::List { items, .. } => items
                .iter()
                .any(|e| self.expr_has_unsafe_mut_use(name, e, env, false)),
            Expr::Case {
                payload: Some(p), ..
            }
            | Expr::Return { value: Some(p), .. } => {
                self.expr_has_unsafe_mut_use(name, p, env, false)
            }
            Expr::Interp { parts, .. } => parts.iter().any(|part| {
                matches!(part, crate::parser::Part::Expr(e) if self.expr_has_unsafe_mut_use(name, e, env, false))
            }),
            _ => false,
        }
    }

    pub(super) fn stmts_mutate_var(&self, name: &str, stmts: &'a [Stmt], env: &[Ty]) -> bool {
        for stmt in stmts {
            match stmt {
                Stmt::Define { name: d, value, .. } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, false) {
                        return true;
                    }
                    if d == name {
                        return true;
                    }
                }
                Stmt::Assign {
                    name: a, at, value, ..
                } => {
                    if a == name || self.expr_has_unsafe_mut_use(name, value, env, false) {
                        return true;
                    }
                    if let Some(boxed_at) = at
                        && (self.expr_has_unsafe_mut_use(name, &boxed_at.0, env, false)
                            || self.expr_has_unsafe_mut_use(name, &boxed_at.1, env, false))
                    {
                        return true;
                    }
                }
                Stmt::Destructure { pattern, value, .. } => {
                    if self.expr_has_unsafe_mut_use(name, value, env, false) {
                        return true;
                    }
                    if pattern_names(pattern).iter().any(|(n, _)| *n == name) {
                        return false;
                    }
                }
                Stmt::Expr(e) => {
                    if self.expr_has_unsafe_mut_use(name, e, env, false) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Returns whether at least one GPU kernel dispatch occurs in `rest`
    /// before the statement that reads `name` on the CPU.
    fn has_gpu_op_before_cpu_use(&self, name: &str, rest: &'a [Stmt], env: &[Ty]) -> bool {
        let mut saw_gpu_op = false;
        self.scan_gpu_op_before_cpu_use(name, rest, env, &mut saw_gpu_op)
    }

    fn scan_gpu_op_before_cpu_use(
        &self,
        name: &str,
        stmts: &'a [Stmt],
        env: &[Ty],
        saw_gpu_op: &mut bool,
    ) -> bool {
        for stmt in stmts {
            // Unwrap single-arm `match` blocks produced by `__code_bind` (used
            // by `std.autodiff` and `std.optim.muon`) so subsequent GPU ops in
            // nested generated blocks are visible before the final CPU read.
            if let Stmt::Expr(Expr::Match(m)) = stmt
                && m.arms.len() == 1
                && !pattern_names(&m.arms[0].pattern)
                    .iter()
                    .any(|(n, _)| *n == name)
            {
                let mut g = 0usize;
                let mut c = 0usize;
                self.count_gpu_vs_cpu_uses_in_expr(name, &m.of, env, false, &mut g, &mut c);
                if c > 0 {
                    return *saw_gpu_op;
                }
                if self.expr_has_gpu_dispatch(&m.of, env) {
                    *saw_gpu_op = true;
                }
                if self.scan_gpu_op_before_cpu_use(name, &m.arms[0].body, env, saw_gpu_op) {
                    return true;
                }
                continue;
            }
            let mut g = 0usize;
            let mut c = 0usize;
            self.count_gpu_vs_cpu_uses_in_stmts(
                name,
                std::slice::from_ref(stmt),
                env,
                false,
                &mut g,
                &mut c,
            );
            if c > 0 {
                return *saw_gpu_op;
            }
            if matches!(stmt, Stmt::Define { name: d, .. } if d == name)
                || matches!(stmt, Stmt::Destructure { pattern, .. } if pattern_names(pattern).iter().any(|(n, _)| *n == name))
            {
                return false;
            }
            if self.stmt_has_gpu_dispatch(stmt, env) {
                *saw_gpu_op = true;
            }
        }
        false
    }

    fn stmt_has_gpu_dispatch(&self, stmt: &'a Stmt, env: &[Ty]) -> bool {
        match stmt {
            Stmt::Define { value, .. }
            | Stmt::Assign { value, .. }
            | Stmt::Destructure { value, .. }
            | Stmt::Expr(value) => self.expr_has_gpu_dispatch(value, env),
        }
    }

    fn expr_has_gpu_dispatch(&self, expr: &'a Expr, env: &[Ty]) -> bool {
        match expr {
            Expr::For(_) => true,
            Expr::Call(call) => {
                if call.qualifier.is_none()
                    && matches!(call.callee.as_str(), "sum" | "mean")
                    && call.args.len() == 1
                {
                    return true;
                }
                if let Callee::Run(inst, _) = self.typed.callee(call, env)
                    && self.is_inlinable_gpu_helper(&inst, call)
                {
                    return true;
                }
                call.args
                    .iter()
                    .any(|a| self.expr_has_gpu_dispatch(&a.value, env))
            }
            Expr::Arith { left, right, .. } => {
                self.expr_has_gpu_dispatch(left, env) || self.expr_has_gpu_dispatch(right, env)
            }
            Expr::Tuple { items, .. } | Expr::List { items, .. } => {
                items.iter().any(|e| self.expr_has_gpu_dispatch(e, env))
            }
            Expr::Loop(l) => l.body.iter().any(|s| self.stmt_has_gpu_dispatch(s, env)),
            Expr::Match(m) => {
                self.expr_has_gpu_dispatch(&m.of, env)
                    || m.arms
                        .iter()
                        .any(|arm| arm.body.iter().any(|s| self.stmt_has_gpu_dispatch(s, env)))
            }
            Expr::Field { of, .. } => self.expr_has_gpu_dispatch(of, env),
            Expr::Case {
                payload: Some(p), ..
            }
            | Expr::Return { value: Some(p), .. } => self.expr_has_gpu_dispatch(p, env),
            _ => false,
        }
    }

    pub(super) fn count_gpu_vs_cpu_uses_in_stmts(
        &self,
        name: &str,
        stmts: &'a [Stmt],
        env: &[Ty],
        in_loop: bool,
        gpu_uses: &mut usize,
        cpu_uses: &mut usize,
    ) {
        for (idx, stmt) in stmts.iter().enumerate() {
            match stmt {
                Stmt::Define {
                    name: def_name,
                    value,
                    ..
                } => {
                    if let Expr::Name { name: src, .. } = value
                        && src == name
                        && def_name != name
                        && !self.typed.widened.contains_key(&addr(value))
                        && !self.typed.wrapped.contains_key(&addr(value))
                    {
                        self.count_gpu_vs_cpu_uses_in_stmts(
                            def_name,
                            &stmts[idx + 1..],
                            env,
                            in_loop,
                            gpu_uses,
                            cpu_uses,
                        );
                    } else {
                        self.count_gpu_vs_cpu_uses_in_expr(
                            name, value, env, in_loop, gpu_uses, cpu_uses,
                        );
                    }
                    if def_name == name {
                        return;
                    }
                }
                Stmt::Assign {
                    name: assign_name,
                    at,
                    value,
                    ..
                } => {
                    if assign_name == name {
                        *cpu_uses += if in_loop { 2 } else { 1 };
                    }
                    if let Some(boxed_at) = at {
                        let (base, idx) = boxed_at.as_ref();
                        self.count_gpu_vs_cpu_uses_in_expr(
                            name, base, env, in_loop, gpu_uses, cpu_uses,
                        );
                        self.count_gpu_vs_cpu_uses_in_expr(
                            name, idx, env, in_loop, gpu_uses, cpu_uses,
                        );
                    }
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name, value, env, in_loop, gpu_uses, cpu_uses,
                    );
                }
                Stmt::Destructure { pattern, value, .. } => {
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name, value, env, in_loop, gpu_uses, cpu_uses,
                    );
                    if pattern_names(pattern).iter().any(|(n, _)| *n == name) {
                        return;
                    }
                }
                Stmt::Expr(e) => {
                    self.count_gpu_vs_cpu_uses_in_expr(name, e, env, in_loop, gpu_uses, cpu_uses);
                }
            }
        }
    }

    fn count_gpu_vs_cpu_uses_in_expr(
        &self,
        name: &str,
        expr: &'a Expr,
        env: &[Ty],
        in_loop: bool,
        gpu_uses: &mut usize,
        cpu_uses: &mut usize,
    ) {
        match expr {
            Expr::Name { name: n, .. } if n == name => {
                *cpu_uses += if in_loop { 2 } else { 1 };
            }
            Expr::For(f) => {
                if !f.indices.iter().any(|(i, _)| i == name)
                    && used_names(&f.round.body).contains(&name)
                {
                    *gpu_uses += 1;
                }
            }
            Expr::Call(call) => {
                if call.qualifier.is_none()
                    && matches!(call.callee.as_str(), "sum" | "mean")
                    && call.args.len() == 1
                {
                    match &call.args[0].value {
                        Expr::Name { name: n, .. } if n == name => {
                            *gpu_uses += 1;
                            return;
                        }
                        Expr::For(f) => {
                            if !f.indices.iter().any(|(i, _)| i == name)
                                && used_names(&f.round.body).contains(&name)
                            {
                                *gpu_uses += 1;
                            }
                            return;
                        }
                        _ => {}
                    }
                }
                if let Callee::Run(inst, _) = self.typed.callee(call, env)
                    && self.is_inlinable_gpu_helper(&inst, call)
                {
                    for arg in &call.args {
                        if let Expr::Name { name: n, .. } = &arg.value
                            && n == name
                        {
                            *gpu_uses += 1;
                        } else {
                            self.count_gpu_vs_cpu_uses_in_expr(
                                name, &arg.value, env, in_loop, gpu_uses, cpu_uses,
                            );
                        }
                    }
                    return;
                }
                for arg in &call.args {
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name, &arg.value, env, in_loop, gpu_uses, cpu_uses,
                    );
                }
            }
            Expr::Loop(l) => {
                if let Some(r) = &l.range {
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name, &r.from, env, in_loop, gpu_uses, cpu_uses,
                    );
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name, &r.to, env, in_loop, gpu_uses, cpu_uses,
                    );
                    if r.name == name {
                        return;
                    }
                }
                if let Some(o) = &l.over {
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name, &o.value, env, in_loop, gpu_uses, cpu_uses,
                    );
                    if o.name == name {
                        return;
                    }
                }
                self.count_gpu_vs_cpu_uses_in_stmts(name, &l.body, env, true, gpu_uses, cpu_uses);
            }
            Expr::Match(m) => {
                self.count_gpu_vs_cpu_uses_in_expr(name, &m.of, env, in_loop, gpu_uses, cpu_uses);
                for arm in &m.arms {
                    if !pattern_names(&arm.pattern).iter().any(|(n, _)| *n == name) {
                        self.count_gpu_vs_cpu_uses_in_stmts(
                            name, &arm.body, env, in_loop, gpu_uses, cpu_uses,
                        );
                    }
                }
            }
            Expr::Lambda(l) => {
                if !l.params.iter().any(|(p, _)| p == name) && used_names(&l.body).contains(&name) {
                    *cpu_uses += 2;
                }
            }
            Expr::Arith { left, right, .. } => {
                self.count_gpu_vs_cpu_uses_in_expr(name, left, env, in_loop, gpu_uses, cpu_uses);
                self.count_gpu_vs_cpu_uses_in_expr(name, right, env, in_loop, gpu_uses, cpu_uses);
            }
            Expr::Field { of, .. } => {
                self.count_gpu_vs_cpu_uses_in_expr(name, of, env, in_loop, gpu_uses, cpu_uses);
            }
            Expr::Index { of, index, .. } => {
                self.count_gpu_vs_cpu_uses_in_expr(name, of, env, in_loop, gpu_uses, cpu_uses);
                self.count_gpu_vs_cpu_uses_in_expr(name, index, env, in_loop, gpu_uses, cpu_uses);
            }
            Expr::Slice { of, from, to, .. } => {
                self.count_gpu_vs_cpu_uses_in_expr(name, of, env, in_loop, gpu_uses, cpu_uses);
                if let Some(f) = from {
                    self.count_gpu_vs_cpu_uses_in_expr(name, f, env, in_loop, gpu_uses, cpu_uses);
                }
                if let Some(t) = to {
                    self.count_gpu_vs_cpu_uses_in_expr(name, t, env, in_loop, gpu_uses, cpu_uses);
                }
            }
            Expr::Tuple { items, .. } | Expr::List { items, .. } => {
                for item in items {
                    self.count_gpu_vs_cpu_uses_in_expr(
                        name, item, env, in_loop, gpu_uses, cpu_uses,
                    );
                }
            }
            Expr::Case {
                payload: Some(p), ..
            } => {
                self.count_gpu_vs_cpu_uses_in_expr(name, p, env, in_loop, gpu_uses, cpu_uses);
            }
            Expr::Return { value: Some(v), .. } => {
                self.count_gpu_vs_cpu_uses_in_expr(name, v, env, in_loop, gpu_uses, cpu_uses);
            }
            Expr::Interp { parts, .. } => {
                for part in parts {
                    if let crate::parser::Part::Expr(e) = part {
                        self.count_gpu_vs_cpu_uses_in_expr(
                            name, e, env, in_loop, gpu_uses, cpu_uses,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn is_fusable_elem(&self, elem: &Ty) -> bool {
        if self.in_device > 0 {
            self.gpu_element_type(elem).is_some()
        } else {
            elem.elements().is_none() && self.size(elem) > 0
        }
    }

    fn resolve_pure_map_callee(
        &self,
        out: &Out<'a>,
        call: &'a Call,
        fn_arg: &'a Expr,
        env: &[Ty],
    ) -> Option<Func<'a>> {
        if let Some(&f_idx) = self.typed.fn_values.get(&addr(fn_arg)) {
            if !self.typed.defs.signatures[f_idx].effects.is_empty() {
                return None;
            }
            let args: Vec<Ty> = self
                .typed
                .type_args
                .get(&addr(call))
                .map(|a| a.iter().map(|t| t.subst(env)).collect())
                .unwrap_or_default();
            return Some(Func::Named(Instance {
                template: Template::Free(f_idx),
                args,
            }));
        }
        match fn_arg {
            Expr::Lambda(l) => {
                if l.params.len() == 1 && self.is_pure_elementwise_for_body(&l.body, env) {
                    Some(Func::Lambda(l, out.at, env.to_vec()))
                } else {
                    None
                }
            }
            Expr::Name { name, .. } => {
                let at = out.find(name)?;
                if let Some(func) = out.names()[at].func.clone() {
                    match &func {
                        Func::Named(inst) => match inst.template {
                            Template::Free(f)
                                if self.typed.defs.signatures[f].effects.is_empty() =>
                            {
                                return Some(func);
                            }
                            _ => return None,
                        },
                        Func::Lambda(l, _, lenv) => {
                            if l.params.len() == 1
                                && self.is_pure_elementwise_for_body(&l.body, lenv)
                            {
                                return Some(func);
                            }
                            return None;
                        }
                        Func::Each(..) => return None,
                    }
                }
                if let Ty::Named(g) = out.names()[at].ty
                    && self.typed.defs.signatures[g].effects.is_empty()
                {
                    return Some(Func::Named(Instance {
                        template: Template::Free(g),
                        args: Vec::new(),
                    }));
                }
                None
            }
            _ => None,
        }
    }

    fn is_pure_map_producer(&self, out: &Out<'a>, call: &'a Call, env: &[Ty]) -> bool {
        if call.args.len() != 2 || call.args[0].given_back || call.args[1].given_back {
            return false;
        }
        let fn_arg = &call.args[0].value;
        let arr_arg = &call.args[1].value;
        if self
            .resolve_pure_map_callee(out, call, fn_arg, env)
            .is_none()
        {
            return false;
        }
        match arr_arg {
            Expr::Name { name, .. } => {
                out.fused_producers.contains_key(name) || out.find(name).is_some()
            }
            Expr::For(f) => {
                !f.indices.is_empty() && self.is_pure_elementwise_for_body(&f.round.body, env)
            }
            _ => false,
        }
    }

    /// Checks whether `name = rhs` (where `rhs` is a pure elementwise `for`
    /// comprehension or `map` call) can be fused directly into a single
    /// downstream consumer (`for`, `map`, `sum`, or `mean`) in `rest` with
    /// zero intermediate buffer allocation on CPU or `device(gpu)`.
    pub(super) fn can_fuse_producer(
        &self,
        out: &Out<'a>,
        name: &str,
        rhs: &'a Expr,
        rest: &'a [Stmt],
        env: &[Ty],
    ) -> Option<FusedProducer<'a>> {
        if name == "_" || rest.is_empty() || out.fused_producers.contains_key(name) {
            return None;
        }
        let kind = match rhs {
            Expr::For(prod_for) => {
                if prod_for.indices.is_empty()
                    || !self.is_pure_elementwise_for_body(&prod_for.round.body, env)
                {
                    return None;
                }
                FusedProducerKind::For(prod_for)
            }
            Expr::Call(prod_call)
                if crate::check::for_arrays::is_map_call(self.typed.defs, prod_call)
                    && self.is_pure_map_producer(out, prod_call, env) =>
            {
                FusedProducerKind::Map {
                    call: prod_call,
                    fn_arg: &prod_call.args[0].value,
                    arr_arg: &prod_call.args[1].value,
                }
            }
            _ => return None,
        };
        let prod_ty = self.typed.type_of(rhs, env);
        let (prod_elem, prod_total) = prod_ty.elements()?;
        if prod_total == 0 || !self.is_fusable_elem(prod_elem) {
            return None;
        }
        let prod_shape: Vec<u64> = match &prod_ty {
            Ty::Matrix(_, s) => s.clone(),
            _ => vec![prod_total],
        };

        // Find all statements in `rest` (before `name` is shadowed) that use `name`.
        let mut consumer_idx: Option<usize> = None;
        for (idx, stmt) in rest.iter().enumerate() {
            let uses = used_names(std::slice::from_ref(stmt)).contains(&name);
            if uses {
                if consumer_idx.is_some() {
                    return None;
                }
                consumer_idx = Some(idx);
            }
            let shadowed = match stmt {
                Stmt::Define { name: d, .. } => d == name,
                Stmt::Destructure { pattern, .. } => {
                    pattern_names(pattern).iter().any(|(n, _)| *n == name)
                }
                _ => false,
            };
            if shadowed {
                break;
            }
        }
        let cons_idx = consumer_idx?;

        // Collect all free variables captured by this producer and its
        // transitive fused dependencies.
        let mut prod_free: HashSet<String> = HashSet::new();
        Self::collect_free_vars_of_kind(out, &kind, &mut prod_free);

        // Extract the consumer (`for`, `sum`/`mean`, or `map`).
        let cons_expr: &'a Expr = match &rest[cons_idx] {
            Stmt::Define { value, .. } => value,
            Stmt::Expr(e) => e,
            Stmt::Assign {
                name: dst,
                at: None,
                value,
                ..
            } if dst != name => value,
            _ => return None,
        };
        let consumer = self.extract_fusion_consumer(cons_expr, name, &prod_free)?;

        match consumer {
            FusionConsumer::For(cons_for, cons_for_expr) => {
                // Shapes and index ranks must match identically.
                let cons_ty = self.typed.type_of(cons_for_expr, env);
                let (cons_elem, cons_total) = cons_ty.elements()?;
                if cons_total == 0 || !self.is_fusable_elem(cons_elem) {
                    return None;
                }
                let cons_shape: Vec<u64> = match &cons_ty {
                    Ty::Matrix(_, s) => s.clone(),
                    _ => vec![cons_total],
                };
                if prod_shape != cons_shape || prod_shape.len() != cons_for.indices.len() {
                    return None;
                }
                // Do not fuse into a contraction/GEMM (`for` containing a nested `for`).
                if exprs(values(&cons_for.round.body))
                    .into_iter()
                    .any(|e| matches!(e, Expr::For(_)))
                {
                    return None;
                }
                // Every use of `name` in `cons_for` must be `name[i0, i1, ...]`
                // with the exact consumer index variables in exact order.
                let cons_idx_names: Vec<&str> =
                    cons_for.indices.iter().map(|(n, _)| n.as_str()).collect();
                if !Self::only_elementwise_indexed_uses(&cons_for.round.body, name, &cons_idx_names)
                {
                    return None;
                }
                if cons_idx_names.iter().any(|idx| prod_free.contains(*idx)) {
                    return None;
                }
            }
            FusionConsumer::Reduction => {
                if !matches!(prod_elem, Ty::Float(_)) {
                    return None;
                }
            }
            FusionConsumer::Map(map_call) => {
                if map_call.args.len() != 2
                    || map_call.args[0].given_back
                    || map_call.args[1].given_back
                    || self
                        .resolve_pure_map_callee(out, map_call, &map_call.args[0].value, env)
                        .is_none()
                {
                    return None;
                }
                let map_ty = self.typed.type_of(cons_expr, env);
                if let Some((cons_elem, cons_total)) = map_ty.elements()
                    && (cons_total == 0 || !self.is_fusable_elem(cons_elem))
                {
                    return None;
                }
            }
        }

        // Ensure no free variable captured by `prod` (or its transitive fused
        // dependencies) is mutated, shadowed, or passed `mut` in `rest[..cons_idx]`.
        for mid_stmt in &rest[..cons_idx] {
            for s in statements(std::slice::from_ref(mid_stmt)) {
                if Self::stmt_mutates_any(s, &prod_free) {
                    return None;
                }
            }
            for e in exprs(values(std::slice::from_ref(mid_stmt))) {
                if Self::expr_mutates_any(e, &prod_free) {
                    return None;
                }
            }
        }

        Some(FusedProducer {
            kind,
            ty: prod_ty,
            env: env.to_vec(),
        })
    }

    fn stmt_mutates_any(stmt: &Stmt, vars: &HashSet<String>) -> bool {
        match stmt {
            Stmt::Assign { name: m, .. } | Stmt::Define { name: m, .. } => vars.contains(m),
            Stmt::Destructure { pattern, .. } => pattern_names(pattern)
                .iter()
                .any(|(n, _)| vars.contains(*n)),
            Stmt::Expr(_) => false,
        }
    }

    fn expr_mutates_any(expr: &Expr, vars: &HashSet<String>) -> bool {
        for e in exprs(std::iter::once(expr)) {
            match e {
                Expr::Call(c) => {
                    for arg in &c.args {
                        if arg.given_back {
                            let mut root = &arg.value;
                            while let Expr::Field { of, .. }
                            | Expr::Index { of, .. }
                            | Expr::Slice { of, .. } = root
                            {
                                root = of;
                            }
                            if let Expr::Name { name: m, .. } = root
                                && vars.contains(m)
                            {
                                return true;
                            }
                        }
                    }
                }
                Expr::Match(m) => {
                    for arm in &m.arms {
                        for s in statements(&arm.body) {
                            if Self::stmt_mutates_any(s, vars) {
                                return true;
                            }
                        }
                    }
                }
                Expr::Loop(l) => {
                    for s in statements(&l.body) {
                        if Self::stmt_mutates_any(s, vars) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn extract_fusion_consumer(
        &self,
        expr: &'a Expr,
        prod_name: &str,
        prod_free: &HashSet<String>,
    ) -> Option<FusionConsumer<'a>> {
        match expr {
            Expr::For(f) => Some(FusionConsumer::For(f, expr)),
            Expr::Call(c) if crate::check::for_arrays::is_reduction_call(self.typed.defs, c) => {
                match &c.args[0].value {
                    Expr::For(f) => Some(FusionConsumer::For(f, &c.args[0].value)),
                    Expr::Name { name, .. } if name == prod_name => Some(FusionConsumer::Reduction),
                    Expr::Call(inner_c)
                        if crate::check::for_arrays::is_map_call(self.typed.defs, inner_c) =>
                    {
                        self.extract_fusion_consumer(&c.args[0].value, prod_name, prod_free)
                    }
                    _ => None,
                }
            }
            Expr::Call(c) if crate::check::for_arrays::is_map_call(self.typed.defs, c) => {
                let fn_uses_prod = exprs(std::iter::once(&c.args[0].value))
                    .into_iter()
                    .any(|e| matches!(e, Expr::Name { name, .. } if name == prod_name));
                if fn_uses_prod || Self::expr_mutates_any(&c.args[0].value, prod_free) {
                    return None;
                }
                match &c.args[1].value {
                    Expr::For(f) => Some(FusionConsumer::For(f, &c.args[1].value)),
                    Expr::Name { name, .. } if name == prod_name => Some(FusionConsumer::Map(c)),
                    _ => None,
                }
            }
            Expr::Arith { left, right, .. } => {
                let left_uses = exprs(std::iter::once(left.as_ref()))
                    .into_iter()
                    .any(|e| matches!(e, Expr::Name { name, .. } if name == prod_name));
                let right_uses = exprs(std::iter::once(right.as_ref()))
                    .into_iter()
                    .any(|e| matches!(e, Expr::Name { name, .. } if name == prod_name));
                match (left_uses, right_uses) {
                    (true, false) if !Self::expr_mutates_any(right, prod_free) => {
                        self.extract_fusion_consumer(left, prod_name, prod_free)
                    }
                    (false, true) if !Self::expr_mutates_any(left, prod_free) => {
                        self.extract_fusion_consumer(right, prod_name, prod_free)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn is_pure_elementwise_for_body(&self, body: &'a [Stmt], env: &[Ty]) -> bool {
        if !matches!(body.last(), Some(Stmt::Expr(_))) {
            return false;
        }
        for s in statements(body) {
            match s {
                Stmt::Assign { .. } => return false,
                Stmt::Define { var: true, .. } => return false,
                _ => {}
            }
        }
        for e in exprs(values(body)) {
            match e {
                Expr::For(_)
                | Expr::Loop(_)
                | Expr::Return { .. }
                | Expr::Break { .. }
                | Expr::Lambda(_) => return false,
                Expr::Call(c) => {
                    if c.args.iter().any(|a| a.given_back) {
                        return false;
                    }
                    if c.qualifier.is_none() && matches!(c.callee.as_str(), "sum" | "mean") {
                        return false;
                    }
                    match self.typed.callee(c, env) {
                        Callee::Run(inst, _) => {
                            if self.typed.defs.is_operation_of(&inst) {
                                return false;
                            }
                            match inst.template {
                                Template::Free(f) => {
                                    if !self.typed.defs.signatures[f].effects.is_empty() {
                                        return false;
                                    }
                                }
                                Template::Impl(i, fi) => {
                                    let Some(info) = &self.typed.defs.impls[i] else {
                                        return false;
                                    };
                                    if !self.typed.defs.trait_sigs[info.of][fi].effects.is_empty()
                                        || !self.typed.defs.view(inst.template).effects.is_empty()
                                    {
                                        return false;
                                    }
                                }
                                Template::Given(..) => {}
                            }
                        }
                        Callee::Construct(_, _)
                        | Callee::Case(_)
                        | Callee::Narrow(_)
                        | Callee::Float
                        | Callee::Intrinsic
                        | Callee::Boundary
                        | Callee::Zeros => {}
                        _ => return false,
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn only_elementwise_indexed_uses(
        stmts: &[Stmt],
        prod_name: &str,
        cons_indices: &[&str],
    ) -> bool {
        fn check_stmts(
            stmts: &[Stmt],
            prod_name: &str,
            cons_indices: &[&str],
            shadowed: &mut HashSet<String>,
        ) -> bool {
            let mut added = Vec::new();
            let mut ok = true;
            for stmt in stmts {
                match stmt {
                    Stmt::Define { name, value, .. } => {
                        if !check_expr(value, prod_name, cons_indices, shadowed) {
                            ok = false;
                            break;
                        }
                        if name == prod_name {
                            ok = false;
                            break;
                        }
                        if shadowed.insert(name.clone()) {
                            added.push(name.clone());
                        }
                    }
                    Stmt::Assign {
                        name, at, value, ..
                    } => {
                        if name == prod_name {
                            ok = false;
                            break;
                        }
                        if let Some(boxed_at) = at {
                            let (base, idx) = boxed_at.as_ref();
                            if !check_expr(base, prod_name, cons_indices, shadowed)
                                || !check_expr(idx, prod_name, cons_indices, shadowed)
                            {
                                ok = false;
                                break;
                            }
                        }
                        if !check_expr(value, prod_name, cons_indices, shadowed) {
                            ok = false;
                            break;
                        }
                    }
                    Stmt::Destructure { pattern, value, .. } => {
                        if !check_expr(value, prod_name, cons_indices, shadowed) {
                            ok = false;
                            break;
                        }
                        for (n, _) in pattern_names(pattern) {
                            if n == prod_name {
                                ok = false;
                                break;
                            }
                            if shadowed.insert(n.to_string()) {
                                added.push(n.to_string());
                            }
                        }
                        if !ok {
                            break;
                        }
                    }
                    Stmt::Expr(e) => {
                        if !check_expr(e, prod_name, cons_indices, shadowed) {
                            ok = false;
                            break;
                        }
                    }
                }
            }
            for n in added {
                shadowed.remove(&n);
            }
            ok
        }

        fn check_expr(
            expr: &Expr,
            prod_name: &str,
            cons_indices: &[&str],
            shadowed: &mut HashSet<String>,
        ) -> bool {
            match expr {
                Expr::Name { name, .. } => name != prod_name,
                Expr::Index { of, index, .. } => {
                    if let Expr::Name { name, .. } = of.as_ref()
                        && name == prod_name
                    {
                        let idxs: Vec<&str> = match index.as_ref() {
                            Expr::Name { name: n, .. } => vec![n.as_str()],
                            Expr::Tuple { items, .. } => {
                                let mut v = Vec::with_capacity(items.len());
                                for item in items {
                                    let Expr::Name { name: n, .. } = item else {
                                        return false;
                                    };
                                    v.push(n.as_str());
                                }
                                v
                            }
                            _ => return false,
                        };
                        return idxs.len() == cons_indices.len()
                            && idxs
                                .iter()
                                .zip(cons_indices)
                                .all(|(a, b)| a == b && !shadowed.contains(*a));
                    }
                    check_expr(of, prod_name, cons_indices, shadowed)
                        && check_expr(index, prod_name, cons_indices, shadowed)
                }
                Expr::Arith { left, right, .. } => {
                    check_expr(left, prod_name, cons_indices, shadowed)
                        && check_expr(right, prod_name, cons_indices, shadowed)
                }
                Expr::Field { of, .. } => check_expr(of, prod_name, cons_indices, shadowed),
                Expr::Slice { of, from, to, .. } => {
                    check_expr(of, prod_name, cons_indices, shadowed)
                        && from
                            .as_ref()
                            .is_none_or(|f| check_expr(f, prod_name, cons_indices, shadowed))
                        && to
                            .as_ref()
                            .is_none_or(|t| check_expr(t, prod_name, cons_indices, shadowed))
                }
                Expr::Call(c) => {
                    if c.qualifier.is_none() && c.callee == prod_name {
                        return false;
                    }
                    c.through
                        .as_ref()
                        .is_none_or(|t| check_expr(t, prod_name, cons_indices, shadowed))
                        && c.args
                            .iter()
                            .all(|a| check_expr(&a.value, prod_name, cons_indices, shadowed))
                }
                Expr::Tuple { items, .. } | Expr::List { items, .. } => items
                    .iter()
                    .all(|i| check_expr(i, prod_name, cons_indices, shadowed)),
                Expr::Match(m) => {
                    if !check_expr(&m.of, prod_name, cons_indices, shadowed) {
                        return false;
                    }
                    for arm in &m.arms {
                        let mut added = Vec::new();
                        for (n, _) in pattern_names(&arm.pattern) {
                            if n == prod_name {
                                for k in added {
                                    shadowed.remove(&k);
                                }
                                return false;
                            }
                            if shadowed.insert(n.to_string()) {
                                added.push(n.to_string());
                            }
                        }
                        let ok = check_stmts(&arm.body, prod_name, cons_indices, shadowed);
                        for n in added {
                            shadowed.remove(&n);
                        }
                        if !ok {
                            return false;
                        }
                    }
                    true
                }
                Expr::Case { payload, .. } => payload
                    .as_ref()
                    .is_none_or(|p| check_expr(p, prod_name, cons_indices, shadowed)),
                Expr::Return { value: Some(v), .. } => {
                    check_expr(v, prod_name, cons_indices, shadowed)
                }
                Expr::Interp { parts, .. } => parts.iter().all(|part| match part {
                    crate::parser::Part::Expr(e) => {
                        check_expr(e, prod_name, cons_indices, shadowed)
                    }
                    _ => true,
                }),
                Expr::Unbuilt { .. }
                | Expr::Hole { .. }
                | Expr::Text { .. }
                | Expr::Number { .. }
                | Expr::Float { .. }
                | Expr::Break { .. }
                | Expr::Return { value: None, .. } => true,
                Expr::Loop(_) | Expr::Lambda(_) | Expr::For(_) => false,
            }
        }

        let mut shadowed = HashSet::new();
        check_stmts(stmts, prod_name, cons_indices, &mut shadowed)
    }

    fn collect_free_vars_of_kind(
        out: &Out<'a>,
        kind: &FusedProducerKind<'a>,
        into: &mut HashSet<String>,
    ) {
        match kind {
            FusedProducerKind::For(f) => {
                let idx_set: HashSet<&str> = f.indices.iter().map(|(n, _)| n.as_str()).collect();
                for name in used_names(&f.round.body) {
                    if idx_set.contains(name) {
                        continue;
                    }
                    into.insert(name.to_string());
                    if let Some(prod) = out.fused_producers.get(name) {
                        Self::collect_free_vars_of_kind(out, &prod.kind, into);
                    }
                }
            }
            FusedProducerKind::Map {
                fn_arg, arr_arg, ..
            } => {
                if let Expr::Lambda(l) = fn_arg {
                    let p_name = l.params[0].0.as_str();
                    for name in used_names(&l.body) {
                        if name != p_name {
                            into.insert(name.to_string());
                        }
                    }
                } else if let Expr::Name { name, .. } = fn_arg {
                    into.insert(name.clone());
                    if let Some(at) = out.find(name)
                        && let Some(Func::Lambda(l, _, _)) = &out.names()[at].func
                    {
                        let p_name = l.params[0].0.as_str();
                        for cap in used_names(&l.body) {
                            if cap != p_name {
                                into.insert(cap.to_string());
                            }
                        }
                    }
                }
                match arr_arg {
                    Expr::Name { name, .. } => {
                        into.insert(name.clone());
                        if let Some(prod) = out.fused_producers.get(name) {
                            Self::collect_free_vars_of_kind(out, &prod.kind, into);
                        }
                    }
                    Expr::For(f) => {
                        Self::collect_free_vars_of_kind(out, &FusedProducerKind::For(f), into);
                    }
                    _ => {}
                }
            }
        }
    }

    fn collect_producer_refs(
        out: &Out<'a>,
        prod: &FusedProducer<'a>,
        referenced: &mut HashSet<String>,
        used_paths: &mut HashSet<(String, Vec<String>)>,
        bare_names: &mut HashSet<String>,
    ) {
        match prod.kind {
            FusedProducerKind::For(f) => {
                let mut prod_refs: HashSet<String> = used_names(&f.round.body)
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                for (idx_name, _) in &f.indices {
                    prod_refs.remove(idx_name);
                }
                referenced.extend(prod_refs);
                collect_field_uses(&f.round.body, used_paths, bare_names);
            }
            FusedProducerKind::Map {
                fn_arg, arr_arg, ..
            } => {
                if let Expr::Lambda(l) = fn_arg {
                    let p_name = l.params[0].0.as_str();
                    for n in used_names(&l.body) {
                        if n != p_name {
                            referenced.insert(n.to_string());
                        }
                    }
                    collect_field_uses(&l.body, used_paths, bare_names);
                } else if let Expr::Name { name, .. } = fn_arg
                    && let Some(at) = out.find(name)
                    && let Some(Func::Lambda(l, _, _)) = &out.names()[at].func
                {
                    let p_name = l.params[0].0.as_str();
                    for n in used_names(&l.body) {
                        if n != p_name {
                            referenced.insert(n.to_string());
                        }
                    }
                    collect_field_uses(&l.body, used_paths, bare_names);
                }
                match arr_arg {
                    Expr::Name { name, .. } => {
                        referenced.insert(name.clone());
                        bare_names.insert(name.clone());
                    }
                    Expr::For(f) => {
                        let mut prod_refs: HashSet<String> = used_names(&f.round.body)
                            .into_iter()
                            .map(str::to_string)
                            .collect();
                        for (idx_name, _) in &f.indices {
                            prod_refs.remove(idx_name);
                        }
                        referenced.extend(prod_refs);
                        collect_field_uses(&f.round.body, used_paths, bare_names);
                    }
                    _ => {}
                }
            }
        }
    }

    fn visit_fused_producer(
        out: &Out<'a>,
        name: &str,
        visited: &mut HashSet<String>,
        order: &mut Vec<(String, FusedProducer<'a>)>,
    ) {
        if visited.contains(name) {
            return;
        }
        let Some(prod) = out.fused_producers.get(name) else {
            return;
        };
        visited.insert(name.to_string());
        match prod.kind {
            FusedProducerKind::For(f) => {
                let idx_set: HashSet<&str> = f.indices.iter().map(|(n, _)| n.as_str()).collect();
                for dep in used_names(&f.round.body) {
                    if !idx_set.contains(dep) {
                        Self::visit_fused_producer(out, dep, visited, order);
                    }
                }
            }
            FusedProducerKind::Map { arr_arg, .. } => match arr_arg {
                Expr::Name { name: dep, .. } => {
                    Self::visit_fused_producer(out, dep, visited, order);
                }
                Expr::For(f) => {
                    let idx_set: HashSet<&str> =
                        f.indices.iter().map(|(n, _)| n.as_str()).collect();
                    for dep in used_names(&f.round.body) {
                        if !idx_set.contains(dep) {
                            Self::visit_fused_producer(out, dep, visited, order);
                        }
                    }
                }
                _ => {}
            },
        }
        order.push((name.to_string(), prod.clone()));
    }

    /// Collects all `out.fused_producers` transitively referenced by `body` in
    /// topological order (producers before consumers).
    fn collect_fused_producers_order(
        out: &Out<'a>,
        body: &'a [Stmt],
    ) -> Vec<(String, FusedProducer<'a>)> {
        if out.fused_producers.is_empty() {
            return Vec::new();
        }
        let mut visited = HashSet::new();
        let mut order = Vec::new();
        for name in used_names(body) {
            Self::visit_fused_producer(out, name, &mut visited, &mut order);
        }
        order
    }

    fn collect_fused_producers_order_for_expr(
        out: &Out<'a>,
        expr: &'a Expr,
    ) -> Vec<(String, FusedProducer<'a>)> {
        if out.fused_producers.is_empty() {
            return Vec::new();
        }
        let mut visited = HashSet::new();
        let mut order = Vec::new();
        match expr {
            Expr::Name { name, .. } => {
                Self::visit_fused_producer(out, name, &mut visited, &mut order);
            }
            Expr::For(f) => {
                let idx_set: HashSet<&str> = f.indices.iter().map(|(n, _)| n.as_str()).collect();
                for name in used_names(&f.round.body) {
                    if !idx_set.contains(name) {
                        Self::visit_fused_producer(out, name, &mut visited, &mut order);
                    }
                }
            }
            _ => {}
        }
        order
    }

    fn linear_index_from_vals(
        out: &mut Out<'a>,
        sizes: &[u64],
        idx_vals: &[(Ty, Vec<form::Value>)],
        bits: form::Bits,
    ) -> form::Value {
        let mut flat = out.resize(false, idx_vals[0].1[0], bits);
        for (&dim, (_, ivals)) in sizes[1..].iter().zip(&idx_vals[1..]) {
            let d = out.int(bits, i128::from(dim));
            let scaled = out.binary(form::Binary::Mul, flat, d);
            let cur = out.resize(false, ivals[0], bits);
            flat = out.binary(form::Binary::Add, scaled, cur);
        }
        flat
    }

    fn load_array_at_linear_cpu(
        &mut self,
        out: &mut Out<'a>,
        name: &str,
        flat: form::Value,
    ) -> Option<(Ty, Vec<form::Value>)> {
        let at = out.find(name)?;
        let bound = out.names()[at].clone();
        let (elem_ty, total) = bound.ty.elements()?;
        let elem_ty = elem_ty.clone();
        if let Some(home) = bound.home {
            let stride = out.int(form::Bits::B64, i128::from(home.stride));
            let off = out.binary(form::Binary::Mul, flat, stride);
            let addr = out.binary(form::Binary::Add, home.frame, off);
            let vals = self.load(out, addr, &home.scalars);
            return Some((elem_ty, vals));
        }
        if self.is_boxed_array(&bound.ty) && bound.values.len() == 1 {
            let kinds = self.scalars(&elem_ty);
            let (places, stride) = form::element(&kinds);
            let scalars: Vec<(form::Type, u64)> = kinds.into_iter().zip(places).collect();
            let stride_v = out.int(form::Bits::B64, i128::from(stride));
            let off = out.binary(form::Binary::Mul, flat, stride_v);
            let addr = out.binary(form::Binary::Add, bound.values[0], off);
            let vals = self.load(out, addr, &scalars);
            return Some((elem_ty, vals));
        }
        // Small unboxed array held directly in SSA values: select by linear index
        // without allocating a frame inside the loop.
        let elem_size = self.size(&elem_ty);
        if elem_size == 0 {
            return Some((elem_ty, Vec::new()));
        }
        let mut chosen = bound.values[..elem_size].to_vec();
        for i in 1..total as usize {
            let idx_c = out.int(form::Bits::B64, i as i128);
            let eq = out.compare(form::Compare::Equal, flat, idx_c);
            for (s, slot) in chosen.iter_mut().enumerate() {
                *slot = out.choose(eq, bound.values[i * elem_size + s], *slot);
            }
        }
        Some((elem_ty, chosen))
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_map_callee(
        &mut self,
        target_out: &mut Out<'a>,
        callee: &Func<'a>,
        in_elem: &Ty,
        out_elem: &Ty,
        elem_vals: Vec<form::Value>,
    ) -> Vec<form::Value> {
        match callee {
            Func::Named(instance) => {
                let prepared = self.copy_for(target_out, instance);
                self.finish_call(target_out, prepared, elem_vals, out_elem)
            }
            Func::Lambda(lambda, _, lenv) => {
                let saved_len = target_out.names().len();
                target_out.define(&lambda.params[0].0, in_elem.clone(), elem_vals);
                let gives = self.block(target_out, &lambda.body, lenv);
                target_out.names_mut().truncate(saved_len);
                if let Some(Stmt::Expr(last_expr)) = lambda.body.last() {
                    let given = self.typed.type_of(last_expr, lenv);
                    self.held_as(target_out, &given, out_elem, gives)
                } else {
                    gives
                }
            }
            Func::Each(..) => unreachable!("checked map callee"),
        }
    }

    fn eval_fused_producer_cpu(
        &mut self,
        out: &mut Out<'a>,
        prod: &FusedProducer<'a>,
        cons_idx_vals: &[(Ty, Vec<form::Value>)],
        sizes: &[u64],
    ) -> Option<(Ty, Vec<form::Value>)> {
        let (prod_elem, _) = prod.ty.elements()?;
        match prod.kind {
            FusedProducerKind::For(prod_for) => {
                let saved_names_len = out.names().len();
                for ((prod_idx_name, _), (ity, ivals)) in prod_for.indices.iter().zip(cons_idx_vals)
                {
                    if prod_idx_name != "_" {
                        out.define(prod_idx_name, ity.clone(), ivals.clone());
                    }
                }
                let Some(Stmt::Expr(last_expr)) = prod_for.round.body.last() else {
                    out.names_mut().truncate(saved_names_len);
                    return None;
                };
                let gives = self.block(out, &prod_for.round.body, &prod.env);
                let given = self.typed.type_of(last_expr, &prod.env);
                let held = self.held_as(out, &given, prod_elem, gives);
                out.names_mut().truncate(saved_names_len);
                Some((prod_elem.clone(), held))
            }
            FusedProducerKind::Map {
                call,
                fn_arg,
                arr_arg,
            } => {
                let callee = self.resolve_pure_map_callee(out, call, fn_arg, &prod.env)?;
                let (in_elem, elem_vals) = match arr_arg {
                    Expr::Name { name, .. } => {
                        if let Some(pair) = out.fused_scalars.get(name).cloned() {
                            pair
                        } else {
                            let flat = Self::linear_index_from_vals(
                                out,
                                sizes,
                                cons_idx_vals,
                                form::Bits::B64,
                            );
                            self.load_array_at_linear_cpu(out, name, flat)?
                        }
                    }
                    Expr::For(inner_f) => {
                        let inner_ty = self.typed.type_of(arr_arg, &prod.env);
                        let inner_prod = FusedProducer {
                            kind: FusedProducerKind::For(inner_f),
                            ty: inner_ty,
                            env: prod.env.clone(),
                        };
                        self.eval_fused_producer_cpu(out, &inner_prod, cons_idx_vals, sizes)?
                    }
                    _ => return None,
                };
                let res = self.apply_map_callee(out, &callee, &in_elem, prod_elem, elem_vals);
                Some((prod_elem.clone(), res))
            }
        }
    }

    fn eval_single_fused_producer_at_linear(
        &mut self,
        out: &mut Out<'a>,
        prod: &FusedProducer<'a>,
        counter: (form::Value, Int),
    ) -> Option<Vec<form::Value>> {
        let (_, total) = prod.ty.elements()?;
        let sizes: Vec<u64> = match &prod.ty {
            Ty::Matrix(_, s) => s.clone(),
            _ => vec![total],
        };
        let idx_names: Vec<String> = match prod.kind {
            FusedProducerKind::For(f) => f.indices.iter().map(|(n, _)| n.clone()).collect(),
            FusedProducerKind::Map { .. } => {
                (0..sizes.len()).map(|k| format!("__fused_i{k}")).collect()
            }
        };
        let indices: Vec<(&str, u64)> = idx_names
            .iter()
            .zip(&sizes)
            .map(|(n, &d)| (n.as_str(), d))
            .collect();
        let saved_len = out.names().len();
        let saved_fused_scalars = if !out.fused_producers.is_empty() {
            Some(out.fused_scalars.clone())
        } else {
            None
        };
        self.define_indices(out, &indices, counter);
        let cons_idx_vals: Vec<(Ty, Vec<form::Value>)> = indices
            .iter()
            .map(|&(name, _)| {
                let at = out.find(name).expect("index defined");
                (out.names()[at].ty.clone(), out.read(at))
            })
            .collect();

        // Evaluate transitive fused dependencies in topological order.
        let deps = match prod.kind {
            FusedProducerKind::For(f) => Self::collect_fused_producers_order(out, &f.round.body),
            FusedProducerKind::Map { arr_arg, .. } => {
                Self::collect_fused_producers_order_for_expr(out, arr_arg)
            }
        };
        let saved_in_device = self.in_device;
        let saved_in_f16 = self.in_f16_device;
        self.in_device = 0;
        self.in_f16_device = 0;
        for (dep_name, dep_prod) in &deps {
            if let Some(pair) = self.eval_fused_producer_cpu(out, dep_prod, &cons_idx_vals, &sizes)
            {
                out.fused_scalars.insert(dep_name.clone(), pair);
            }
        }
        let result = self
            .eval_fused_producer_cpu(out, prod, &cons_idx_vals, &sizes)
            .map(|(_, vals)| vals);
        self.in_device = saved_in_device;
        self.in_f16_device = saved_in_f16;
        if let Some(prev) = saved_fused_scalars {
            out.fused_scalars = prev;
        }
        out.names_mut().truncate(saved_len);
        result
    }

    fn eval_fused_producer_into_kernel(
        &mut self,
        outer_out: &Out<'a>,
        kout: &mut Out<'a>,
        prod_name: &str,
        prod: &FusedProducer<'a>,
        cons_idx_vals: &[(Ty, Vec<form::Value>)],
        sizes: &[u64],
    ) -> Result<(Ty, form::Value), String> {
        let (prod_elem, _) = prod
            .ty
            .elements()
            .ok_or_else(|| "fused producer must have array or matrix type".to_string())?;
        let held = match prod.kind {
            FusedProducerKind::For(prod_for) => {
                let saved_names_len = kout.names().len();
                for ((prod_idx_name, _), (ity, ivals)) in prod_for.indices.iter().zip(cons_idx_vals)
                {
                    if prod_idx_name != "_" {
                        kout.define(prod_idx_name, ity.clone(), ivals.clone());
                    }
                }
                let Some(Stmt::Expr(last_expr)) = prod_for.round.body.last() else {
                    kout.names_mut().truncate(saved_names_len);
                    return Err("fused producer body must end with a value expression".to_string());
                };
                let gives = self.block(kout, &prod_for.round.body, &prod.env);
                let given = self.typed.type_of(last_expr, &prod.env);
                let held = self.held_as(kout, &given, prod_elem, gives);
                kout.names_mut().truncate(saved_names_len);
                held
            }
            FusedProducerKind::Map {
                call,
                fn_arg,
                arr_arg,
            } => {
                let callee = self
                    .resolve_pure_map_callee(outer_out, call, fn_arg, &prod.env)
                    .ok_or_else(|| format!("fused GPU `map` `{prod_name}` callee is not pure"))?;
                let (in_elem, elem_val) = match arr_arg {
                    Expr::Name { name, .. } => {
                        if let Some((et, vals)) = kout.fused_scalars.get(name).cloned() {
                            (et, vals[0])
                        } else {
                            let at = kout.find(name).ok_or_else(|| {
                                format!("fused GPU `map` input `{name}` not bound in kernel")
                            })?;
                            let bound = kout.names()[at].clone();
                            let (in_elem, _) = bound
                                .ty
                                .elements()
                                .ok_or_else(|| "map input must be an array".to_string())?;
                            let in_elem = in_elem.clone();
                            let home = bound.home.ok_or_else(|| {
                                format!("fused GPU `map` input `{name}` missing buffer home")
                            })?;
                            let flat = Self::linear_index_from_vals(
                                kout,
                                sizes,
                                cons_idx_vals,
                                form::Bits::B64,
                            );
                            let stride = kout.int(form::Bits::B64, i128::from(home.stride));
                            let off = kout.binary(form::Binary::Mul, flat, stride);
                            let addr = kout.binary(form::Binary::Add, home.frame, off);
                            let loaded = kout.emit(
                                form::Op::Load {
                                    ty: home.scalars[0].0,
                                    address: addr,
                                },
                                vec![home.scalars[0].0],
                            )[0];
                            let narrowed = self.narrow_gpu_loaded_scalar(kout, &in_elem, loaded);
                            (in_elem, narrowed)
                        }
                    }
                    Expr::For(inner_f) => {
                        let inner_ty = self.typed.type_of(arr_arg, &prod.env);
                        let inner_prod = FusedProducer {
                            kind: FusedProducerKind::For(inner_f),
                            ty: inner_ty,
                            env: prod.env.clone(),
                        };
                        self.eval_fused_producer_into_kernel(
                            outer_out,
                            kout,
                            prod_name,
                            &inner_prod,
                            cons_idx_vals,
                            sizes,
                        )?
                    }
                    _ => {
                        return Err(format!(
                            "unsupported fused GPU `map` input in `{prod_name}`"
                        ));
                    }
                };
                self.apply_map_callee(kout, &callee, &in_elem, prod_elem, vec![elem_val])
            }
        };
        if held.len() != 1 {
            return Err(format!(
                "fused GPU producer `{prod_name}` must produce 1 scalar, got {}",
                held.len()
            ));
        }
        Ok((prod_elem.clone(), held[0]))
    }

    /// Evaluates fused elementwise producers in topological order inside an
    /// extracted GPU kernel (`kout`), storing their per-element scalar values
    /// in `kout.fused_scalars`.
    fn eval_fused_producers_into_kernel(
        &mut self,
        outer_out: &Out<'a>,
        kout: &mut Out<'a>,
        fused_order: &[(String, FusedProducer<'a>)],
        indices: &[(&str, u64)],
    ) -> Result<(), String> {
        let cons_idx_vals: Vec<(Ty, Vec<form::Value>)> = indices
            .iter()
            .map(|&(name, _)| {
                let at = kout.find(name).expect("consumer index defined");
                (kout.names()[at].ty.clone(), kout.read(at))
            })
            .collect();
        let sizes: Vec<u64> = indices.iter().map(|&(_, s)| s).collect();
        for (prod_name, prod) in fused_order {
            let (elem_ty, val) = self.eval_fused_producer_into_kernel(
                outer_out,
                kout,
                prod_name,
                prod,
                &cons_idx_vals,
                &sizes,
            )?;
            kout.fused_scalars
                .insert(prod_name.clone(), (elem_ty, vec![val]));
        }
        Ok(())
    }

    /// Evaluates fused elementwise producers in topological order inside a CPU
    /// `for` loop (`round` or `reduction_loop`), storing their per-element
    /// values in `out.fused_scalars`.
    pub(super) fn eval_fused_producers_at_indices(
        &mut self,
        out: &mut Out<'a>,
        body: &'a [Stmt],
        indices: &[(&str, u64)],
    ) {
        let fused_order = Self::collect_fused_producers_order(out, body);
        if fused_order.is_empty() {
            return;
        }
        let cons_idx_vals: Vec<(Ty, Vec<form::Value>)> = indices
            .iter()
            .map(|&(name, _)| {
                let at = out.find(name).expect("consumer index defined");
                (out.names()[at].ty.clone(), out.read(at))
            })
            .collect();
        let sizes: Vec<u64> = indices.iter().map(|&(_, s)| s).collect();
        let saved_in_device = self.in_device;
        let saved_in_f16 = self.in_f16_device;
        self.in_device = 0;
        self.in_f16_device = 0;
        for (prod_name, prod) in &fused_order {
            if let Some(pair) = self.eval_fused_producer_cpu(out, prod, &cons_idx_vals, &sizes) {
                out.fused_scalars.insert(prod_name.clone(), pair);
            }
        }
        self.in_device = saved_in_device;
        self.in_f16_device = saved_in_f16;
    }

    /// Extracts a single fused GPU compute [`KernelSpec`] for `map(f, arr)`
    /// (with optional `sum`/`mean` reduction) when `arr` is a fused producer
    /// name or inline `for` comprehension.
    #[allow(clippy::too_many_arguments)]
    fn extract_fused_map_kernel(
        &mut self,
        out: &Out<'a>,
        ty: &Ty,
        call: &'a Call,
        fn_arg: &'a Expr,
        arr_arg: &'a Expr,
        reduction: ReductionKind,
        env: &[Ty],
    ) -> Result<KernelSpec, String> {
        let Some((element, total)) = ty.elements() else {
            return Err("expected array or matrix type for `map`".to_string());
        };
        if total == 0 {
            return Err("empty array cannot be dispatched to GPU".to_string());
        }
        let Some(out_et) = self.gpu_element_type(element) else {
            let desc = self.typed.defs.describe(element, &Scope::default());
            return Err(format!("unsupported GPU element type `{desc}`"));
        };
        let sizes: Vec<u64> = match ty {
            Ty::Matrix(_, s) => s.clone(),
            _ => vec![total],
        };
        let shape: Vec<u32> = sizes.iter().map(|&n| n as u32).collect();
        let idx_names: Vec<String> = (0..sizes.len()).map(|k| format!("__map_i{k}")).collect();
        let indices: Vec<(&str, u64)> = idx_names
            .iter()
            .zip(&sizes)
            .map(|(n, &d)| (n.as_str(), d))
            .collect();

        let fused_order = Self::collect_fused_producers_order_for_expr(out, arr_arg);
        let fused_names: HashSet<&str> = fused_order.iter().map(|(n, _)| n.as_str()).collect();

        let map_prod = FusedProducer {
            kind: FusedProducerKind::Map {
                call,
                fn_arg,
                arr_arg,
            },
            ty: ty.clone(),
            env: env.to_vec(),
        };
        let mut referenced: HashSet<String> = HashSet::new();
        let mut used_paths: HashSet<(String, Vec<String>)> = HashSet::new();
        let mut bare_names: HashSet<String> = HashSet::new();
        Self::collect_producer_refs(
            out,
            &map_prod,
            &mut referenced,
            &mut used_paths,
            &mut bare_names,
        );
        for (_, prod) in &fused_order {
            Self::collect_producer_refs(
                out,
                prod,
                &mut referenced,
                &mut used_paths,
                &mut bare_names,
            );
        }
        for &fn_name in &fused_names {
            referenced.remove(fn_name);
        }

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;
        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));

        let mut inputs = Vec::new();
        let mut seen_names = HashSet::new();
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
                && let Some(mut in_et) = self.gpu_element_type(in_elem)
            {
                if in_et == ElementType::F32 && out.gpu_f16_handles.contains(&b.name) {
                    in_et = ElementType::F16;
                }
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

        let saved_kernels = self.gpu_kernels.take();
        let prev_in_gpu_kernel = self.in_gpu_kernel;
        self.define_indices(&mut kout, &indices, (gid, Int::U32));
        self.in_gpu_kernel = true;
        if !fused_order.is_empty()
            && let Err(reason) =
                self.eval_fused_producers_into_kernel(out, &mut kout, &fused_order, &indices)
        {
            self.in_gpu_kernel = prev_in_gpu_kernel;
            self.gpu_kernels = saved_kernels;
            return Err(reason);
        }
        let cons_idx_vals: Vec<(Ty, Vec<form::Value>)> = indices
            .iter()
            .map(|&(name, _)| {
                let at = kout.find(name).expect("index defined");
                (kout.names()[at].ty.clone(), kout.read(at))
            })
            .collect();
        let res = self.eval_fused_producer_into_kernel(
            out,
            &mut kout,
            "map",
            &map_prod,
            &cons_idx_vals,
            &sizes,
        );
        self.in_gpu_kernel = prev_in_gpu_kernel;
        self.gpu_kernels = saved_kernels;
        let (_, mut res_val) = res?;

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

        let kind_tag = match reduction {
            ReductionKind::None => "map",
            ReductionKind::Sum => "sum",
            ReductionKind::Mean => "mean",
        };
        let kernel_index = self.gpu_kernels.as_ref().map_or(0, Vec::len);
        let name = format!("gpu_{kind_tag}_{kernel_index}");
        let body_fn = form::Function {
            types: kout.types,
            results: vec![want_ty],
            blocks: kout.blocks,
            cold: false,
            name: name.clone(),
        };
        Ok(KernelSpec {
            name,
            shape,
            total_elements: total as u32,
            dynamic_total_binding: None,
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs,
            output,
            reduction,
            gemm: None,
            body: body_fn,
        })
    }

    /// Lowers `map(f, arr)` on CPU when `arr` is a fused producer name or
    /// inline `for` comprehension, allocating only the final output buffer.
    #[allow(clippy::too_many_arguments)]
    fn lower_fused_map_cpu(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        target_home: Option<&Home>,
        call: &'a Call,
        fn_arg: &'a Expr,
        arr_arg: &'a Expr,
        env: &[Ty],
    ) -> Vec<form::Value> {
        let (out_elem, size) = ty.elements().expect("checked");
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

        let map_prod = FusedProducer {
            kind: FusedProducerKind::Map {
                call,
                fn_arg,
                arr_arg,
            },
            ty: ty.clone(),
            env: env.to_vec(),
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
        let res_vals = self
            .eval_single_fused_producer_at_linear(out, &map_prod, (idx, Int::U64))
            .expect("fused map element");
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
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx],
        });

        out.current = exit_blk;
        if target_home.is_some() {
            Vec::new()
        } else if boxed {
            vec![home.frame]
        } else {
            out.load_array(home)
        }
    }

    /// Collects root variable names referenced by any `DynDim::Var` inside `ty`.
    fn collect_ty_dyn_dim_roots(ty: &Ty, out_roots: &mut Vec<String>) {
        match ty {
            Ty::DynArray(args, dims) => {
                for d in dims {
                    if let DynDim::Var(name) = d {
                        let root = name.split('.').next().unwrap_or(name);
                        out_roots.push(root.to_string());
                    }
                }
                for a in args {
                    Self::collect_ty_dyn_dim_roots(a, out_roots);
                }
            }
            Ty::Array(args, _) | Ty::Matrix(args, _) | Ty::Tuple(args) | Ty::Struct(_, args) => {
                for a in args {
                    Self::collect_ty_dyn_dim_roots(a, out_roots);
                }
            }
            _ => {}
        }
    }

    /// Computes the element index types for each dimension of a `Ty::DynArray`.
    fn dyn_index_types(&self, out: &Out<'a>, dims: &[DynDim]) -> Vec<Ty> {
        let names: Vec<(String, Ty)> = out
            .names()
            .iter()
            .map(|l| (l.name.clone(), l.ty.clone()))
            .collect();
        dims.iter()
            .map(|d| match d {
                DynDim::Const(n) => {
                    Int::between(0, *n as i128 - 1).map_or(Ty::Int(Int::U64), Ty::Int)
                }
                DynDim::Var(dim_name) => {
                    let upper = super::super::dyn_dim_ty(self.typed.defs, &names, dim_name)
                        .and_then(|t| match t {
                            Ty::Int(int) => Some(int.max()),
                            _ => None,
                        })
                        .unwrap_or(u64::MAX as i128);
                    Int::between(0, (upper - 1).max(0)).map_or(Ty::Int(Int::U64), Ty::Int)
                }
            })
            .collect()
    }

    /// Widens a runtime-length packed `DynArray` into a GPU storage buffer when
    /// the host element stride differs from the GPU element stride (e.g. `u8`/`i16`).
    fn copy_dyn_to_gpu_buf(
        out: &mut Out<'a>,
        src_ptr: form::Value,
        total_elems: form::Value,
        src_ty: form::Type,
        src_stride: u64,
        dst_elem: ElementType,
    ) -> form::Value {
        let dst_ty = dst_elem.scalar_type();
        let dst_stride = u64::from(dst_elem.byte_stride());
        let signed = matches!(dst_elem, ElementType::I32 | ElementType::I64);
        let dst_stride_v = out.int(form::Bits::B64, i128::from(dst_stride));
        let raw_bytes = out.binary(form::Binary::Mul, total_elems, dst_stride_v);
        let pad = out.int(form::Bits::B64, 8);
        let alloc_bytes = out.binary(form::Binary::Add, raw_bytes, pad);
        let dst_ptr = out.emit(
            form::Op::System {
                call: form::System::Allocate,
                args: vec![alloc_bytes],
            },
            vec![form::Type::Address],
        )[0];

        let start = out.int(form::Bits::B64, 0);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, total_elems);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        out.switch_to(cond, vec![exit_blk, body_blk]);

        out.current = body_blk;
        let s_stride = out.int(form::Bits::B64, i128::from(src_stride));
        let s_off = out.binary(form::Binary::Mul, idx, s_stride);
        let s_addr = out.binary(form::Binary::Add, src_ptr, s_off);
        let raw_v = out.emit(
            form::Op::Load {
                ty: src_ty,
                address: s_addr,
            },
            vec![src_ty],
        )[0];
        let widened = if src_ty == dst_ty {
            raw_v
        } else {
            out.emit(
                form::Op::Widen {
                    value: raw_v,
                    signed,
                },
                vec![dst_ty],
            )[0]
        };
        let d_off = out.binary(form::Binary::Mul, idx, dst_stride_v);
        let d_addr = out.binary(form::Binary::Add, dst_ptr, d_off);
        out.emit(
            form::Op::Store {
                ty: dst_ty,
                address: d_addr,
                value: widened,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx],
        });

        out.current = exit_blk;
        dst_ptr
    }

    /// Narrows a GPU output buffer back into a runtime-length host `DynArray`
    /// when GPU and host element strides differ.
    #[allow(clippy::too_many_arguments)]
    fn copy_dyn_gpu_narrow_loop(
        out: &mut Out<'a>,
        src_ptr: form::Value,
        dst_ptr: form::Value,
        total_elems: form::Value,
        src_stride: u64,
        src_ty: form::Type,
        dst_ty: form::Type,
        dst_stride: u64,
        dst_place: u64,
    ) {
        let start = out.int(form::Bits::B64, 0);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, total_elems);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        out.switch_to(cond, vec![exit_blk, body_blk]);

        out.current = body_blk;
        let s_stride = out.int(form::Bits::B64, i128::from(src_stride));
        let s_off = out.binary(form::Binary::Mul, idx, s_stride);
        let s_addr = out.binary(form::Binary::Add, src_ptr, s_off);
        let raw_v = out.emit(
            form::Op::Load {
                ty: src_ty,
                address: s_addr,
            },
            vec![src_ty],
        )[0];
        let narrowed = if src_ty == dst_ty {
            raw_v
        } else {
            out.emit(form::Op::Narrow(raw_v), vec![dst_ty])[0]
        };
        let d_stride = out.int(form::Bits::B64, i128::from(dst_stride));
        let d_off = out.binary(form::Binary::Mul, idx, d_stride);
        let d_base = out.binary(form::Binary::Add, dst_ptr, d_off);
        let d_addr = out.moved(d_base, dst_place);
        out.emit(
            form::Op::Store {
                ty: dst_ty,
                address: d_addr,
                value: narrowed,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx],
        });

        out.current = exit_blk;
    }

    /// Extracts a parameterized GPU compute [`KernelSpec`] for a runtime-dimensioned
    /// `for` comprehension (or fused `sum`/`mean` over a `for`) inside `with device(gpu)`.
    #[allow(clippy::too_many_arguments)]
    fn extract_dyn_for_kernel(
        &mut self,
        out: &Out<'a>,
        elem: &Ty,
        dims: &[DynDim],
        f: &'a For,
        reduction: ReductionKind,
        env: &[Ty],
    ) -> Result<KernelSpec, String> {
        let Some(out_et) = self.gpu_element_type(elem) else {
            let desc = self.typed.defs.describe(elem, &Scope::default());
            return Err(format!(
                "unsupported GPU kernel element type `{desc}` (expected scalar numeric or enum)"
            ));
        };

        let mut referenced: HashSet<String> = used_names(&f.round.body)
            .into_iter()
            .map(str::to_string)
            .collect();
        for (idx_name, _) in &f.indices {
            referenced.remove(idx_name);
        }
        // Always capture runtime dimension roots of the output shape.
        for d in dims {
            if let DynDim::Var(name) = d {
                let root = name.split('.').next().unwrap_or(name);
                referenced.insert(root.to_string());
            }
        }
        let mut used_paths: HashSet<(String, Vec<String>)> = HashSet::new();
        let mut bare_names: HashSet<String> = HashSet::new();
        collect_field_uses(&f.round.body, &mut used_paths, &mut bare_names);
        // Also record struct-field dimension paths (e.g. `img.h`, `img.w`).
        for d in dims {
            if let DynDim::Var(name) = d {
                let mut parts = name.split('.');
                let root = parts.next().unwrap_or(name).to_string();
                let fields: Vec<String> = parts.map(str::to_string).collect();
                if fields.is_empty() {
                    bare_names.insert(root);
                } else {
                    used_paths.insert((root, fields));
                }
            }
        }
        // Include dimension roots of any captured DynArray variables.
        let mut extra_dim_roots = Vec::new();
        for b in out.frames[out.at].iter().rev() {
            if referenced.contains(&b.name) {
                Self::collect_ty_dyn_dim_roots(&b.ty, &mut extra_dim_roots);
            }
        }
        for root in extra_dim_roots {
            referenced.insert(root);
        }

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;
        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));

        let mut inputs = Vec::new();
        let mut seen_names = HashSet::new();
        let mut captured: Vec<&Bound<'a>> = Vec::new();
        for b in out.frames[out.at].iter().rev() {
            if referenced.contains(&b.name) && seen_names.insert(b.name.clone()) {
                captured.push(b);
            }
        }
        captured.reverse();

        for b in captured {
            if let Ty::DynArray(of, _) = &b.ty
                && let Some(in_et) = self.gpu_element_type(&of[0])
            {
                let binding = inputs.len() as u32;
                inputs.push(BufferBinding {
                    binding,
                    name: b.name.clone(),
                    element: in_et,
                    len: 0,
                    shape: Vec::new(),
                    writable: false,
                });
                let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
                kout.names_mut().push(Bound {
                    name: b.name.clone(),
                    ty: b.ty.clone(),
                    values: vec![buf_addr],
                    func: None,
                    home: None,
                    comptime: None,
                });
            } else if let Some((in_elem, in_size)) = b.ty.elements()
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

        // Append the runtime `total_elements` (`u32`) parameter buffer.
        let dyn_total_bind = inputs.len() as u32;
        inputs.push(BufferBinding {
            binding: dyn_total_bind,
            name: "__gpu_total_elements".to_string(),
            element: ElementType::U32,
            len: 1,
            shape: vec![1],
            writable: false,
        });
        let _total_addr = add_kernel_param(&mut kout, form::Type::Address);

        let out_binding = inputs.len() as u32;
        let output = BufferBinding {
            binding: out_binding,
            name: "out".to_string(),
            element: out_et,
            len: match reduction {
                ReductionKind::None => 0,
                ReductionKind::Sum | ReductionKind::Mean => 1,
            },
            shape: match reduction {
                ReductionKind::None => Vec::new(),
                ReductionKind::Sum | ReductionKind::Mean => vec![1],
            },
            writable: true,
        };

        // Decompose linear `gid` (`u32`) into row-major indices `(i0, i1, ...)`.
        let idx_tys = self.dyn_index_types(out, dims);
        let mut rem = kout.emit(
            form::Op::Widen {
                value: gid,
                signed: false,
            },
            vec![form::Type::Int(form::Bits::B64)],
        )[0];
        let mut idx_vals = vec![rem; dims.len()];
        for a in (0..dims.len()).rev() {
            if a == 0 {
                idx_vals[0] = rem;
            } else {
                let d_val = self.dyn_dim_value(&mut kout, &dims[a]);
                idx_vals[a] = kout.binary(form::Binary::RemU, rem, d_val);
                rem = kout.binary(form::Binary::DivU, rem, d_val);
            }
        }
        for ((name, _), (&idx_b64, idx_ty)) in
            f.indices.iter().zip(idx_vals.iter().zip(idx_tys.iter()))
        {
            let val = match idx_ty {
                Ty::Int(t) if t.bits() < 64 => {
                    let bits = match t.bits() {
                        8 => form::Bits::B8,
                        16 => form::Bits::B16,
                        32 => form::Bits::B32,
                        _ => form::Bits::B64,
                    };
                    kout.emit(form::Op::Narrow(idx_b64), vec![form::Type::Int(bits)])[0]
                }
                _ => idx_b64,
            };
            kout.define(name, idx_ty.clone(), vec![val]);
        }

        let Some(Stmt::Expr(last_expr)) = f.round.body.last() else {
            return Err("`for` comprehension body must end with a value expression".to_string());
        };
        let saved_kernels = self.gpu_kernels.take();
        let prev_in_gpu_kernel = self.in_gpu_kernel;
        self.in_gpu_kernel = true;
        let gives = self.block(&mut kout, &f.round.body, env);
        let given = self.typed.type_of(last_expr, env);
        let held = self.held_as(&mut kout, &given, elem, gives);
        self.in_gpu_kernel = prev_in_gpu_kernel;
        self.gpu_kernels = saved_kernels;

        if held.len() != 1 {
            return Err(format!(
                "GPU kernel body must produce a single scalar value, got {}",
                held.len()
            ));
        }
        let mut res_val = held[0];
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

        let kind_tag = match reduction {
            ReductionKind::None => "dyn_for",
            ReductionKind::Sum => "dyn_sum",
            ReductionKind::Mean => "dyn_mean",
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

        Ok(KernelSpec {
            name,
            shape: Vec::new(),
            total_elements: 0,
            dynamic_total_binding: Some(dyn_total_bind),
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs,
            output,
            reduction,
            gemm: None,
            body: body_fn,
        })
    }

    /// Extracts a parameterized direct reduction GPU [`KernelSpec`] for
    /// `sum(xs)` or `mean(xs)` on a runtime-dimensioned `Ty::DynArray`.
    fn extract_dyn_direct_reduction_kernel(
        &self,
        elem: &Ty,
        reduction: ReductionKind,
        direct_name: &str,
    ) -> Result<KernelSpec, String> {
        let Some(et) = self.gpu_element_type(elem) else {
            let desc = self.typed.defs.describe(elem, &Scope::default());
            return Err(format!("unsupported GPU reduction element type `{desc}`"));
        };
        let mut kout = Out::new();
        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));
        let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
        let _total_addr = add_kernel_param(&mut kout, form::Type::Address);
        let stride = kout.int(form::Bits::B32, i128::from(et.byte_stride()));
        let byte_off = kout.binary(form::Binary::Mul, gid, stride);
        let addr = kout.binary(form::Binary::Add, buf_addr, byte_off);
        let val = kout.emit(
            form::Op::Load {
                ty: et.scalar_type(),
                address: addr,
            },
            vec![et.scalar_type()],
        )[0];
        kout.blocks[kout.current].end = form::End::Return(vec![val]);

        let kind_tag = match reduction {
            ReductionKind::Sum => "dyn_sum",
            ReductionKind::Mean => "dyn_mean",
            ReductionKind::None => "dyn_for",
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
            shape: Vec::new(),
            total_elements: 0,
            dynamic_total_binding: Some(1),
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs: vec![
                BufferBinding {
                    binding: 0,
                    name: direct_name.to_string(),
                    element: et,
                    len: 0,
                    shape: Vec::new(),
                    writable: false,
                },
                BufferBinding {
                    binding: 1,
                    name: "__gpu_total_elements".to_string(),
                    element: ElementType::U32,
                    len: 1,
                    shape: vec![1],
                    writable: false,
                },
            ],
            output: BufferBinding {
                binding: 2,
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

    /// Dispatches a runtime-dimensioned elementwise GPU kernel with runtime grid
    /// size `ceil(total_elems / DEFAULT_LOCAL_SIZE)` and CPU fallback for
    /// `with gpu.cpu()`.
    #[allow(clippy::too_many_arguments)]
    fn dispatch_dyn_elementwise_gpu_or_cpu<F>(
        &mut self,
        out: &mut Out<'a>,
        pos: Pos,
        ty: &Ty,
        elem: &Ty,
        dims: &[DynDim],
        spec: &KernelSpec,
        lower_cpu: F,
    ) -> (Ty, Vec<form::Value>)
    where
        F: FnOnce(&mut Self, &mut Out<'a>, form::Value, form::Value, &[(form::Type, u64)], u64),
    {
        if let Some(kernels) = self.gpu_kernels.as_mut() {
            kernels.push((spec.clone(), pos));
        }
        let (ptr, total_elems, scalars, stride) = self.alloc_dyn_array(out, elem, dims);
        let zero64 = out.int(form::Bits::B64, 0);
        let non_empty = out.compare(form::Compare::LessU, zero64, total_elems);
        let run_blk = out.new_block();
        let done_blk = out.new_block();
        out.switch_to(non_empty, vec![done_blk, run_blk]);

        out.current = run_blk;
        let total_u32 = out.emit(
            form::Op::Narrow(total_elems),
            vec![form::Type::Int(form::Bits::B32)],
        )[0];
        let bindings_res = self.build_gpu_bindings(out, spec, Some(total_u32));
        let (bindings_ptr, binding_count) = match bindings_res {
            Ok(b) => b,
            Err(reason) => {
                self.errors.push(Error::new(
                    pos,
                    format!("cannot bind GPU kernel inputs: {reason}"),
                ));
                lower_cpu(self, out, ptr, total_elems, &scalars, stride);
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: Vec::new(),
                });
                out.current = done_blk;
                return (ty.clone(), vec![ptr]);
            }
        };
        let (kernel_id, datum_idx) = self.embed_gpu_kernel_blob(spec, pos);
        let elem_stride = u64::from(spec.output.element.byte_stride());
        let elem_stride_v = out.int(form::Bits::B64, i128::from(elem_stride));
        let out_bytes = out.binary(form::Binary::Mul, total_elems, elem_stride_v);
        let needs_narrow = stride != elem_stride;
        let recv_frame = if needs_narrow {
            let pad = out.int(form::Bits::B64, 8);
            let alloc_bytes = out.binary(form::Binary::Add, out_bytes, pad);
            out.emit(
                form::Op::System {
                    call: form::System::Allocate,
                    args: vec![alloc_bytes],
                },
                vec![form::Type::Address],
            )[0]
        } else {
            ptr
        };
        let lx_m1 = out.int(form::Bits::B64, i128::from(DEFAULT_LOCAL_SIZE - 1));
        let lx = out.int(form::Bits::B64, i128::from(DEFAULT_LOCAL_SIZE));
        let grid_num = out.binary(form::Binary::Add, total_elems, lx_m1);
        let grid_x64 = out.binary(form::Binary::DivU, grid_num, lx);
        let grid_x = out.emit(
            form::Op::Narrow(grid_x64),
            vec![form::Type::Int(form::Bits::B32)],
        )[0];
        let kid = out.int(form::Bits::B32, i128::from(kernel_id));
        let blob_addr = out.constant(form::Constant::Data(datum_idx), form::Type::Address);
        let bcount = out.int(form::Bits::B64, i128::from(binding_count));
        let omode = out.int(form::Bits::B32, i128::from(OUT_INLINE));
        let res = self.call_runtime(
            out,
            Runtime::GpuDispatch,
            vec![
                kid,
                blob_addr,
                bindings_ptr,
                bcount,
                grid_x,
                omode,
                recv_frame,
                out_bytes,
            ],
            vec![
                form::Type::Int(form::Bits::B8),
                form::Type::Int(form::Bits::B64),
            ],
        );
        let ok = res[0];
        let cpu_blk = out.new_block();
        if needs_narrow {
            let gpu_blk = out.new_block();
            out.switch_to(ok, vec![cpu_blk, gpu_blk]);

            out.current = gpu_blk;
            let want_ty = spec.output.element.scalar_type();
            if let Some(&(dst_ty, dst_place)) = scalars.first() {
                Self::copy_dyn_gpu_narrow_loop(
                    out,
                    recv_frame,
                    ptr,
                    total_elems,
                    elem_stride,
                    want_ty,
                    dst_ty,
                    stride,
                    dst_place,
                );
            }
            out.blocks[out.current].end = form::End::Jump(form::Jump {
                block: done_blk,
                args: Vec::new(),
            });
        } else {
            out.switch_to(ok, vec![cpu_blk, done_blk]);
        }

        out.current = cpu_blk;
        lower_cpu(self, out, ptr, total_elems, &scalars, stride);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: done_blk,
            args: Vec::new(),
        });

        out.current = done_blk;
        (ty.clone(), vec![ptr])
    }

    /// Lowers `for i0, i1, ... { body }` of a runtime-dimensioned `Ty::DynArray`
    /// onto GPU (when inside `with device(gpu)`) or nested CPU loops writing
    /// row-major into a region-allocated buffer.
    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_for(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        f: &'a For,
        ty: &Ty,
        elem: &Ty,
        dims: &[DynDim],
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        if self.in_device > 0
            && !self.in_comptime
            && !self.in_gpu_kernel
            && self.skip_for_addr != Some(addr(expr))
        {
            match self.extract_dyn_for_kernel(out, elem, dims, f, ReductionKind::None, env) {
                Ok(spec) => {
                    return self.dispatch_dyn_elementwise_gpu_or_cpu(
                        out,
                        expr.pos(),
                        ty,
                        elem,
                        dims,
                        &spec,
                        |this, out, ptr, _total, scalars, stride| {
                            this.lower_dyn_for_into(out, f, ptr, elem, scalars, stride, dims, env);
                        },
                    );
                }
                Err(reason) => {
                    self.errors.push(Error::new(
                        expr.pos(),
                        format!("cannot compile `for` comprehension to GPU kernel: {reason}"),
                    ));
                }
            }
        }
        let (ptr, _total_elems, scalars, stride) = self.alloc_dyn_array(out, elem, dims);
        self.lower_dyn_for_into(out, f, ptr, elem, &scalars, stride, dims, env);
        (ty.clone(), vec![ptr])
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_for_into(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        ptr: form::Value,
        elem: &Ty,
        scalars: &[(form::Type, u64)],
        stride: u64,
        dims: &[DynDim],
        env: &[Ty],
    ) {
        let dim_vals: Vec<form::Value> = dims.iter().map(|d| self.dyn_dim_value(out, d)).collect();
        let idx_tys = self.dyn_index_types(out, dims);
        let zero = out.int(form::Bits::B64, 0);
        let mut bound_indices: Vec<form::Value> = Vec::with_capacity(dims.len());
        let _ = self.lower_dyn_for_axis(
            out,
            f,
            (ptr, scalars, stride, elem),
            (&dim_vals, &idx_tys),
            0,
            zero,
            &mut bound_indices,
            env,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_for_axis(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        target: (form::Value, &[(form::Type, u64)], u64, &Ty),
        axes: (&[form::Value], &[Ty]),
        axis: usize,
        flat_in: form::Value,
        bound_indices: &mut Vec<form::Value>,
        env: &[Ty],
    ) -> form::Value {
        let (ptr, scalars, stride, elem) = target;
        let (dim_vals, idx_tys) = axes;
        if axis == dim_vals.len() {
            let saved_names = out.names().len();
            for ((name, _), (&idx_b64, idx_ty)) in f
                .indices
                .iter()
                .zip(bound_indices.iter().zip(idx_tys.iter()))
            {
                let val = match idx_ty {
                    Ty::Int(t) if t.bits() < 64 => {
                        let bits = match t.bits() {
                            8 => form::Bits::B8,
                            16 => form::Bits::B16,
                            32 => form::Bits::B32,
                            _ => form::Bits::B64,
                        };
                        out.emit(form::Op::Narrow(idx_b64), vec![form::Type::Int(bits)])[0]
                    }
                    _ => idx_b64,
                };
                out.define(name, idx_ty.clone(), vec![val]);
            }
            let body_vals = self.block(out, &f.round.body, env);
            let body_vals = if let Some(Stmt::Expr(last_expr)) = f.round.body.last() {
                let given = self.typed.type_of(last_expr, env);
                self.held_as(out, &given, elem, body_vals)
            } else {
                body_vals
            };
            out.names_mut().truncate(saved_names);

            let stride_val = out.int(form::Bits::B64, i128::from(stride));
            let byte_off = out.binary(form::Binary::Mul, flat_in, stride_val);
            let dst_addr = out.binary(form::Binary::Add, ptr, byte_off);
            for (&v, &(sty, place)) in body_vals.iter().zip(scalars) {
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
            return out.binary(form::Binary::Add, flat_in, one);
        }

        let zero = out.int(form::Bits::B64, 0);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        let flat = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx, flat];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![zero, flat_in],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, dim_vals[axis]);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        let exit_flat = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[exit_blk].params = vec![exit_flat];
        out.blocks[head].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit_blk,
                    args: vec![flat],
                },
                form::Jump {
                    block: body_blk,
                    args: Vec::new(),
                },
            ],
        };

        out.current = body_blk;
        bound_indices.push(idx);
        let next_flat =
            self.lower_dyn_for_axis(out, f, target, axes, axis + 1, flat, bound_indices, env);
        bound_indices.pop();
        let one = out.int(form::Bits::B64, 1);
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx, next_flat],
        });

        out.current = exit_blk;
        exit_flat
    }

    /// Lowers `zeros()` for a runtime-dimensioned `Ty::DynArray`.
    fn lower_dyn_zeros(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        elem: &Ty,
        dims: &[DynDim],
    ) -> (Ty, Vec<form::Value>) {
        let kinds = self.scalars(elem);
        let zero_elem: Vec<form::Value> = kinds
            .iter()
            .map(|&t| out.constant(top_values::zero(t), t))
            .collect();
        let (ptr, total_elems, scalars, stride) = self.alloc_dyn_array(out, elem, dims);
        let start = out.int(form::Bits::B64, 0);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, total_elems);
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
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx],
        });

        out.current = exit_blk;
        (ty.clone(), vec![ptr])
    }

    /// Lowers element-wise arithmetic (`+`, `-`, `-x`, `* s`, `s *`, `/ s`) on
    /// runtime-dimensioned float arrays (on GPU when inside `with device(gpu)`).
    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_array_op(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        ty: &Ty,
        elem: &Ty,
        dims: &[DynDim],
        unary: bool,
        float_bin: form::FloatBinary,
        left: &'a Expr,
        right: &'a Expr,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let Ty::Float(fsize) = *elem else {
            unreachable!("checked float array op");
        };
        let fbits = float_bits(fsize);
        let fty = form::Type::Float(fbits);
        let (lhs_arr, lhs_ty, lhs_val, rhs_arr, rhs_ty, rhs_val) = if unary {
            let (rt, rv) = self.expr(out, right, env);
            (false, rt.clone(), rv[0], true, rt, rv[0])
        } else {
            let (lt, lv) = self.expr(out, left, env);
            let (rt, rv) = self.expr(out, right, env);
            (
                matches!(lt, Ty::DynArray(..)),
                lt,
                lv[0],
                matches!(rt, Ty::DynArray(..)),
                rt,
                rv[0],
            )
        };

        if self.in_device > 0 && !self.in_comptime && !self.in_gpu_kernel {
            if let Some(out_et) = self.gpu_element_type(elem) {
                let saved_len = out.names().len();
                let mut kout = Out::new();
                let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));
                let mut inputs = Vec::new();
                let stride_c = kout.int(form::Bits::B32, i128::from(out_et.byte_stride()));
                let byte_off = kout.binary(form::Binary::Mul, gid, stride_c);

                let res_val = if unary {
                    out.define("__gpu_dyn_rhs", rhs_ty.clone(), vec![rhs_val]);
                    inputs.push(BufferBinding {
                        binding: 0,
                        name: "__gpu_dyn_rhs".to_string(),
                        element: out_et,
                        len: 0,
                        shape: Vec::new(),
                        writable: false,
                    });
                    let r_base = add_kernel_param(&mut kout, form::Type::Address);
                    let r_addr = kout.binary(form::Binary::Add, r_base, byte_off);
                    let r_v = kout.emit(
                        form::Op::Load {
                            ty: fty,
                            address: r_addr,
                        },
                        vec![fty],
                    )[0];
                    kout.emit(form::Op::FloatNegate(r_v), vec![fty])[0]
                } else {
                    out.define("__gpu_dyn_lhs", lhs_ty.clone(), vec![lhs_val]);
                    out.define("__gpu_dyn_rhs", rhs_ty.clone(), vec![rhs_val]);
                    inputs.push(BufferBinding {
                        binding: 0,
                        name: "__gpu_dyn_lhs".to_string(),
                        element: out_et,
                        len: if lhs_arr { 0 } else { 1 },
                        shape: if lhs_arr { Vec::new() } else { vec![1] },
                        writable: false,
                    });
                    let l_base = add_kernel_param(&mut kout, form::Type::Address);
                    inputs.push(BufferBinding {
                        binding: 1,
                        name: "__gpu_dyn_rhs".to_string(),
                        element: out_et,
                        len: if rhs_arr { 0 } else { 1 },
                        shape: if rhs_arr { Vec::new() } else { vec![1] },
                        writable: false,
                    });
                    let r_base = add_kernel_param(&mut kout, form::Type::Address);
                    let l_addr = if lhs_arr {
                        kout.binary(form::Binary::Add, l_base, byte_off)
                    } else {
                        l_base
                    };
                    let a = kout.emit(
                        form::Op::Load {
                            ty: fty,
                            address: l_addr,
                        },
                        vec![fty],
                    )[0];
                    let r_addr = if rhs_arr {
                        kout.binary(form::Binary::Add, r_base, byte_off)
                    } else {
                        r_base
                    };
                    let b = kout.emit(
                        form::Op::Load {
                            ty: fty,
                            address: r_addr,
                        },
                        vec![fty],
                    )[0];
                    kout.emit(
                        form::Op::FloatBinary {
                            op: float_bin,
                            a,
                            b,
                        },
                        vec![fty],
                    )[0]
                };
                kout.blocks[kout.current].end = form::End::Return(vec![res_val]);

                let dyn_total_bind = inputs.len() as u32;
                inputs.push(BufferBinding {
                    binding: dyn_total_bind,
                    name: "__gpu_total_elements".to_string(),
                    element: ElementType::U32,
                    len: 1,
                    shape: vec![1],
                    writable: false,
                });
                let _total_addr = add_kernel_param(&mut kout, form::Type::Address);
                let out_binding = inputs.len() as u32;
                let kernel_index = self.gpu_kernels.as_ref().map_or(0, Vec::len);
                let name = format!("gpu_dyn_ew_{kernel_index}");
                let spec = KernelSpec {
                    name: name.clone(),
                    shape: Vec::new(),
                    total_elements: 0,
                    dynamic_total_binding: Some(dyn_total_bind),
                    local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
                    inputs,
                    output: BufferBinding {
                        binding: out_binding,
                        name: "out".to_string(),
                        element: out_et,
                        len: 0,
                        shape: Vec::new(),
                        writable: true,
                    },
                    reduction: ReductionKind::None,
                    gemm: None,
                    body: form::Function {
                        types: kout.types,
                        results: vec![fty],
                        blocks: kout.blocks,
                        cold: false,
                        name,
                    },
                };
                let res = self.dispatch_dyn_elementwise_gpu_or_cpu(
                    out,
                    expr.pos(),
                    ty,
                    elem,
                    dims,
                    &spec,
                    |_, out, dst, total_elems, _, stride| {
                        Self::lower_dyn_array_op_cpu(
                            out,
                            dst,
                            total_elems,
                            stride,
                            fty,
                            unary,
                            float_bin,
                            (lhs_arr, lhs_val),
                            (rhs_arr, rhs_val),
                        );
                    },
                );
                out.names_mut().truncate(saved_len);
                return res;
            }
            let desc = self.typed.defs.describe(elem, &Scope::default());
            self.errors.push(Error::new(
                expr.pos(),
                format!("cannot compile array operation to GPU kernel: unsupported element type `{desc}`"),
            ));
        }

        let (dst, total_elems, _scalars, stride) = self.alloc_dyn_array(out, elem, dims);
        Self::lower_dyn_array_op_cpu(
            out,
            dst,
            total_elems,
            stride,
            fty,
            unary,
            float_bin,
            (lhs_arr, lhs_val),
            (rhs_arr, rhs_val),
        );
        (ty.clone(), vec![dst])
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_array_op_cpu(
        out: &mut Out<'a>,
        dst: form::Value,
        total_elems: form::Value,
        stride: u64,
        fty: form::Type,
        unary: bool,
        float_bin: form::FloatBinary,
        lhs: (bool, form::Value),
        rhs: (bool, form::Value),
    ) {
        let (lhs_arr, lhs_val) = lhs;
        let (rhs_arr, rhs_val) = rhs;
        let start = out.int(form::Bits::B64, 0);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, total_elems);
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
        let res = if unary {
            let r_addr = out.binary(form::Binary::Add, rhs_val, byte_off);
            let r_elem = out.emit(
                form::Op::Load {
                    ty: fty,
                    address: r_addr,
                },
                vec![fty],
            )[0];
            out.emit(form::Op::FloatNegate(r_elem), vec![fty])[0]
        } else {
            let a = if lhs_arr {
                let l_addr = out.binary(form::Binary::Add, lhs_val, byte_off);
                out.emit(
                    form::Op::Load {
                        ty: fty,
                        address: l_addr,
                    },
                    vec![fty],
                )[0]
            } else {
                lhs_val
            };
            let b = if rhs_arr {
                let r_addr = out.binary(form::Binary::Add, rhs_val, byte_off);
                out.emit(
                    form::Op::Load {
                        ty: fty,
                        address: r_addr,
                    },
                    vec![fty],
                )[0]
            } else {
                rhs_val
            };
            out.emit(
                form::Op::FloatBinary {
                    op: float_bin,
                    a,
                    b,
                },
                vec![fty],
            )[0]
        };
        let dst_addr = out.binary(form::Binary::Add, dst, byte_off);
        out.emit(
            form::Op::Store {
                ty: fty,
                address: dst_addr,
                value: res,
            },
            Vec::new(),
        );
        let one = out.int(form::Bits::B64, 1);
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx],
        });

        out.current = exit_blk;
    }

    /// Lowers `sum(xs)` or `mean(xs)` on a runtime-dimensioned float array,
    /// emitting a parameterized GPU tree-reduction kernel inside `with device(gpu)`
    /// or an allocation-free inline loop when nested inside a GPU kernel body.
    fn lower_dyn_reduction(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        arg_expr: &'a Expr,
        kind: ReductionKind,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let arg_ty = self.typed.type_of(arg_expr, env);
        let Ty::DynArray(of, dims) = &arg_ty else {
            unreachable!("checked dyn reduction");
        };
        let elem = &of[0];
        let Ty::Float(fsize) = *elem else {
            unreachable!("checked float reduction");
        };
        let fbits = float_bits(fsize);
        let fty = form::Type::Float(fbits);
        let stride: u64 = match fbits {
            form::FloatBits::F32 => 4,
            form::FloatBits::F64 => 8,
        };

        // Inside a GPU kernel body, lower `sum(for ...)` / `mean(for ...)` as an
        // inline nested loop with zero heap allocation.
        if self.in_gpu_kernel
            && let Expr::For(inner_f) = arg_expr
        {
            return self.lower_dyn_for_reduction_inline(out, inner_f, elem, dims, kind, fty, env);
        }

        if self.in_device > 0 && !self.in_comptime && !self.in_gpu_kernel {
            let mut temp_red_bound: Option<(usize, form::Value)> = None;
            let extracted_spec = if let Expr::For(inner_f) = arg_expr {
                match self.extract_dyn_for_kernel(out, elem, dims, inner_f, kind, env) {
                    Ok(spec) => Some((spec, true)),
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
                let (direct_name, ptr) = match arg_expr {
                    Expr::Name { name, .. } => {
                        let (_, vals) = self.expr(out, arg_expr, env);
                        (name.as_str(), vals[0])
                    }
                    _ => {
                        let saved_len = out.names().len();
                        let (eval_ty, eval_vals) = self.expr(out, arg_expr, env);
                        let p = eval_vals[0];
                        out.define("__gpu_red_in", eval_ty, eval_vals);
                        temp_red_bound = Some((saved_len, p));
                        ("__gpu_red_in", p)
                    }
                };
                match self.extract_dyn_direct_reduction_kernel(elem, kind, direct_name) {
                    Ok(spec) => {
                        if temp_red_bound.is_none() {
                            temp_red_bound = Some((out.names().len(), ptr));
                        }
                        Some((spec, false))
                    }
                    Err(reason) => {
                        if let Some((saved_len, _)) = temp_red_bound {
                            out.names_mut().truncate(saved_len);
                        }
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
            };

            if let Some((spec, is_for)) = extracted_spec {
                if let Some(kernels) = self.gpu_kernels.as_mut() {
                    kernels.push((spec.clone(), call.pos));
                }
                let total_elems = self.dyn_total_elems(out, dims);
                let zero64 = out.int(form::Bits::B64, 0);
                let zero_f = out.constant(top_values::zero(fty), fty);
                let non_empty = out.compare(form::Compare::LessU, zero64, total_elems);
                let run_blk = out.new_block();
                let done_blk = out.new_block();
                let done_param = out.fresh(fty);
                out.blocks[done_blk].params = vec![done_param];
                out.blocks[out.current].end = form::End::Switch {
                    on: non_empty,
                    jumps: vec![
                        form::Jump {
                            block: done_blk,
                            args: vec![zero_f],
                        },
                        form::Jump {
                            block: run_blk,
                            args: Vec::new(),
                        },
                    ],
                };

                out.current = run_blk;
                let total_u32 = out.emit(
                    form::Op::Narrow(total_elems),
                    vec![form::Type::Int(form::Bits::B32)],
                )[0];
                let bindings_res = self.build_gpu_bindings(out, &spec, Some(total_u32));
                if let Some((saved_len, _)) = temp_red_bound {
                    out.names_mut().truncate(saved_len);
                }
                let (bindings_ptr, binding_count) = match bindings_res {
                    Ok(b) => b,
                    Err(reason) => {
                        self.errors.push(Error::new(
                            call.pos,
                            format!("cannot bind GPU reduction inputs: {reason}"),
                        ));
                        out.blocks[out.current].end = form::End::Jump(form::Jump {
                            block: done_blk,
                            args: vec![zero_f],
                        });
                        out.current = done_blk;
                        return (elem.clone(), vec![done_param]);
                    }
                };
                let (kernel_id, datum_idx) = self.embed_gpu_kernel_blob(&spec, call.pos);
                let out_bytes = u64::from(spec.output.element.byte_stride());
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
                let grid_x = out.int(form::Bits::B32, 1);
                let res = self.call_runtime(
                    out,
                    Runtime::GpuDispatch,
                    vec![
                        kid,
                        blob_addr,
                        bindings_ptr,
                        bcount,
                        grid_x,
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
                let cpu_val = if is_for {
                    let Expr::For(inner_f) = arg_expr else {
                        unreachable!()
                    };
                    self.lower_dyn_for_reduction_inline(out, inner_f, elem, dims, kind, fty, env)
                        .1[0]
                } else {
                    let ptr = temp_red_bound.expect("bound ptr").1;
                    Self::lower_dyn_reduction_from_ptr(out, ptr, total_elems, stride, fty, kind)
                };
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: done_blk,
                    args: vec![cpu_val],
                });

                out.current = done_blk;
                return (elem.clone(), vec![done_param]);
            }
        }

        let (_, vals) = self.expr(out, arg_expr, env);
        let ptr = vals[0];
        let total_elems = self.dyn_total_elems(out, dims);
        let res = Self::lower_dyn_reduction_from_ptr(out, ptr, total_elems, stride, fty, kind);
        (elem.clone(), vec![res])
    }

    fn lower_dyn_reduction_from_ptr(
        out: &mut Out<'a>,
        ptr: form::Value,
        total_elems: form::Value,
        stride: u64,
        fty: form::Type,
        kind: ReductionKind,
    ) -> form::Value {
        let start = out.int(form::Bits::B64, 0);
        let zero_f = out.constant(top_values::zero(fty), fty);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        let acc = out.fresh(fty);
        out.blocks[head].params = vec![idx, acc];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start, zero_f],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, total_elems);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        let final_acc = out.fresh(fty);
        out.blocks[exit_blk].params = vec![final_acc];
        out.blocks[head].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit_blk,
                    args: vec![acc],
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
        let addr = out.binary(form::Binary::Add, ptr, byte_off);
        let v = out.emit(
            form::Op::Load {
                ty: fty,
                address: addr,
            },
            vec![fty],
        )[0];
        let next_acc = out.emit(
            form::Op::FloatBinary {
                op: form::FloatBinary::Add,
                a: acc,
                b: v,
            },
            vec![fty],
        )[0];
        let one = out.int(form::Bits::B64, 1);
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx, next_acc],
        });

        out.current = exit_blk;
        match kind {
            ReductionKind::Mean => {
                let denom = out.emit(
                    form::Op::FloatFromInt {
                        value: total_elems,
                        signed: false,
                    },
                    vec![fty],
                )[0];
                out.emit(
                    form::Op::FloatBinary {
                        op: form::FloatBinary::Div,
                        a: final_acc,
                        b: denom,
                    },
                    vec![fty],
                )[0]
            }
            _ => final_acc,
        }
    }

    /// Lowers `sum(for ...)` / `mean(for ...)` over a `Ty::DynArray` directly
    /// as nested scalar loops with zero heap allocation (used both inside GPU
    /// kernel bodies and for CPU fallback).
    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_for_reduction_inline(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        elem: &Ty,
        dims: &[DynDim],
        kind: ReductionKind,
        fty: form::Type,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let dim_vals: Vec<form::Value> = dims.iter().map(|d| self.dyn_dim_value(out, d)).collect();
        let idx_tys = self.dyn_index_types(out, dims);
        let zero_f = out.constant(top_values::zero(fty), fty);
        let mut bound_indices = Vec::with_capacity(dims.len());
        let final_acc = self.lower_dyn_for_reduction_axis(
            out,
            f,
            elem,
            fty,
            (&dim_vals, &idx_tys),
            0,
            zero_f,
            &mut bound_indices,
            env,
        );
        let res = match kind {
            ReductionKind::Mean => {
                let total_elems = self.dyn_total_elems(out, dims);
                let denom = out.emit(
                    form::Op::FloatFromInt {
                        value: total_elems,
                        signed: false,
                    },
                    vec![fty],
                )[0];
                out.emit(
                    form::Op::FloatBinary {
                        op: form::FloatBinary::Div,
                        a: final_acc,
                        b: denom,
                    },
                    vec![fty],
                )[0]
            }
            _ => final_acc,
        };
        (elem.clone(), vec![res])
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_for_reduction_axis(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        elem: &Ty,
        fty: form::Type,
        axes: (&[form::Value], &[Ty]),
        axis: usize,
        acc_in: form::Value,
        bound_indices: &mut Vec<form::Value>,
        env: &[Ty],
    ) -> form::Value {
        let (dim_vals, idx_tys) = axes;
        if axis == dim_vals.len() {
            let saved_names = out.names().len();
            for ((name, _), (&idx_b64, idx_ty)) in f
                .indices
                .iter()
                .zip(bound_indices.iter().zip(idx_tys.iter()))
            {
                let val = match idx_ty {
                    Ty::Int(t) if t.bits() < 64 => {
                        let bits = match t.bits() {
                            8 => form::Bits::B8,
                            16 => form::Bits::B16,
                            32 => form::Bits::B32,
                            _ => form::Bits::B64,
                        };
                        out.emit(form::Op::Narrow(idx_b64), vec![form::Type::Int(bits)])[0]
                    }
                    _ => idx_b64,
                };
                out.define(name, idx_ty.clone(), vec![val]);
            }
            let body_vals = self.block(out, &f.round.body, env);
            let body_vals = if let Some(Stmt::Expr(last_expr)) = f.round.body.last() {
                let given = self.typed.type_of(last_expr, env);
                self.held_as(out, &given, elem, body_vals)
            } else {
                body_vals
            };
            out.names_mut().truncate(saved_names);
            return out.emit(
                form::Op::FloatBinary {
                    op: form::FloatBinary::Add,
                    a: acc_in,
                    b: body_vals[0],
                },
                vec![fty],
            )[0];
        }

        let zero = out.int(form::Bits::B64, 0);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        let acc = out.fresh(fty);
        out.blocks[head].params = vec![idx, acc];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![zero, acc_in],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, dim_vals[axis]);
        let body_blk = out.new_block();
        let exit_blk = out.new_block();
        let exit_acc = out.fresh(fty);
        out.blocks[exit_blk].params = vec![exit_acc];
        out.blocks[head].end = form::End::Switch {
            on: cond,
            jumps: vec![
                form::Jump {
                    block: exit_blk,
                    args: vec![acc],
                },
                form::Jump {
                    block: body_blk,
                    args: Vec::new(),
                },
            ],
        };

        out.current = body_blk;
        bound_indices.push(idx);
        let next_acc = self.lower_dyn_for_reduction_axis(
            out,
            f,
            elem,
            fty,
            axes,
            axis + 1,
            acc,
            bound_indices,
            env,
        );
        bound_indices.pop();
        let one = out.int(form::Bits::B64, 1);
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx, next_acc],
        });

        out.current = exit_blk;
        exit_acc
    }

    /// Lowers `map(f, xs)` on a runtime-dimensioned array (on GPU when inside
    /// `with device(gpu)`).
    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_map(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        call: &'a crate::parser::Call,
        ty: &Ty,
        out_elem: &Ty,
        dims: &[DynDim],
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let fn_arg = &call.args[0].value;
        let arr_arg = &call.args[1].value;
        let (arr_ty, arr_vals) = self.expr(out, arr_arg, env);
        let Ty::DynArray(in_of, _) = &arr_ty else {
            unreachable!("checked dyn map");
        };
        let in_elem = &in_of[0];
        let src_ptr = arr_vals[0];
        let in_kinds = self.scalars(in_elem);
        let (in_places, src_stride) = form::element(&in_kinds);
        let src_scalars: Vec<(form::Type, u64)> = in_kinds.into_iter().zip(in_places).collect();
        let callee = self.resolve_map_callee(out, call, fn_arg, env);

        if self.in_device > 0 && !self.in_comptime && !self.in_gpu_kernel {
            match self.extract_dyn_map_kernel(out, in_elem, out_elem, &callee) {
                Ok(spec) => {
                    let saved_len = out.names().len();
                    out.define("__gpu_dyn_map_in", arr_ty.clone(), vec![src_ptr]);
                    let res = self.dispatch_dyn_elementwise_gpu_or_cpu(
                        out,
                        expr.pos(),
                        ty,
                        out_elem,
                        dims,
                        &spec,
                        |this, out, dst, total_elems, out_scalars, dst_stride| {
                            this.lower_dyn_map_cpu(
                                out,
                                src_ptr,
                                dst,
                                total_elems,
                                (in_elem, &src_scalars, src_stride),
                                (out_elem, out_scalars, dst_stride),
                                &callee,
                            );
                        },
                    );
                    out.names_mut().truncate(saved_len);
                    return res;
                }
                Err(reason) => {
                    self.errors.push(Error::new(
                        expr.pos(),
                        format!(
                            "cannot compile `map` over runtime-dimensioned array to GPU kernel: {reason}"
                        ),
                    ));
                }
            }
        }

        let (dst, total_elems, out_scalars, dst_stride) = self.alloc_dyn_array(out, out_elem, dims);
        self.lower_dyn_map_cpu(
            out,
            src_ptr,
            dst,
            total_elems,
            (in_elem, &src_scalars, src_stride),
            (out_elem, &out_scalars, dst_stride),
            &callee,
        );
        (ty.clone(), vec![dst])
    }

    fn extract_dyn_map_kernel(
        &mut self,
        out: &mut Out<'a>,
        in_elem: &Ty,
        out_elem: &Ty,
        callee: &Func<'a>,
    ) -> Result<KernelSpec, String> {
        let Some(in_et) = self.gpu_element_type(in_elem) else {
            let desc = self.typed.defs.describe(in_elem, &Scope::default());
            return Err(format!("unsupported GPU input element type `{desc}`"));
        };
        let Some(out_et) = self.gpu_element_type(out_elem) else {
            let desc = self.typed.defs.describe(out_elem, &Scope::default());
            return Err(format!("unsupported GPU output element type `{desc}`"));
        };

        let mut kout = Out::new();
        kout.place = out.place;
        kout.written = out.written;
        let gid = add_kernel_param(&mut kout, form::Type::Int(form::Bits::B32));

        let mut inputs = vec![BufferBinding {
            binding: 0,
            name: "__gpu_dyn_map_in".to_string(),
            element: in_et,
            len: 0,
            shape: Vec::new(),
            writable: false,
        }];
        let in_base = add_kernel_param(&mut kout, form::Type::Address);

        // Bind any free variables captured by a lambda callee before appending
        // the runtime `__gpu_total_elements` buffer so parameter indices align
        // 1-to-1 with `inputs`.
        if let Func::Lambda(lambda, _, _) = callee {
            let param_name = &lambda.params[0].0;
            let mut referenced: HashSet<String> = used_names(&lambda.body)
                .into_iter()
                .map(str::to_string)
                .collect();
            referenced.remove(param_name);
            let mut used_paths: HashSet<(String, Vec<String>)> = HashSet::new();
            let mut bare_names: HashSet<String> = HashSet::new();
            collect_field_uses(&lambda.body, &mut used_paths, &mut bare_names);
            let mut extra_dim_roots = Vec::new();
            for b in out.frames[out.at].iter().rev() {
                if referenced.contains(&b.name) {
                    Self::collect_ty_dyn_dim_roots(&b.ty, &mut extra_dim_roots);
                }
            }
            for root in extra_dim_roots {
                referenced.insert(root.clone());
                bare_names.insert(root);
            }

            let mut seen_names = HashSet::new();
            let mut captured: Vec<Bound<'a>> = Vec::new();
            for b in out.frames[out.at].iter().rev() {
                if referenced.contains(&b.name) && seen_names.insert(b.name.clone()) {
                    captured.push(b.clone());
                }
            }
            captured.reverse();

            for b in captured {
                if let Ty::DynArray(of, _) = &b.ty
                    && let Some(cap_et) = self.gpu_element_type(&of[0])
                {
                    let binding = inputs.len() as u32;
                    inputs.push(BufferBinding {
                        binding,
                        name: b.name.clone(),
                        element: cap_et,
                        len: 0,
                        shape: Vec::new(),
                        writable: false,
                    });
                    let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
                    kout.names_mut().push(Bound {
                        name: b.name,
                        ty: b.ty,
                        values: vec![buf_addr],
                        func: None,
                        home: None,
                        comptime: None,
                    });
                } else if let Some((cap_elem, in_size)) = b.ty.elements()
                    && in_size > 0
                    && let Some(cap_et) = self.gpu_element_type(cap_elem)
                {
                    let in_shape = match &b.ty {
                        Ty::Matrix(_, s) => s.iter().map(|&n| n as u32).collect(),
                        _ => vec![in_size as u32],
                    };
                    let binding = inputs.len() as u32;
                    inputs.push(BufferBinding {
                        binding,
                        name: b.name.clone(),
                        element: cap_et,
                        len: in_size as u32,
                        shape: in_shape,
                        writable: false,
                    });
                    let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
                    let home = Home {
                        frame: buf_addr,
                        scalars: vec![(cap_et.scalar_type(), 0)],
                        stride: u64::from(cap_et.byte_stride()),
                        size: in_size,
                    };
                    kout.names_mut().push(Bound {
                        name: b.name,
                        values: if self.is_boxed_array(&b.ty) {
                            vec![buf_addr]
                        } else {
                            Vec::new()
                        },
                        ty: b.ty,
                        func: None,
                        home: Some(home),
                        comptime: None,
                    });
                } else if let Some(cap_et) = self.gpu_element_type(&b.ty) {
                    let binding = inputs.len() as u32;
                    inputs.push(BufferBinding {
                        binding,
                        name: b.name.clone(),
                        element: cap_et,
                        len: 1,
                        shape: vec![1],
                        writable: false,
                    });
                    let buf_addr = add_kernel_param(&mut kout, form::Type::Address);
                    let loaded = kout.emit(
                        form::Op::Load {
                            ty: cap_et.scalar_type(),
                            address: buf_addr,
                        },
                        vec![cap_et.scalar_type()],
                    )[0];
                    let val = self.narrow_gpu_loaded_scalar(&mut kout, &b.ty, loaded);
                    kout.names_mut().push(Bound {
                        name: b.name,
                        ty: b.ty,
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
                        name: b.name,
                        ty: b.ty,
                        values: vals,
                        func: None,
                        home: None,
                        comptime: None,
                    });
                } else if self.size(&b.ty) == 0 {
                    kout.names_mut().push(Bound {
                        name: b.name,
                        ty: b.ty,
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
        }

        let dyn_total_bind = inputs.len() as u32;
        inputs.push(BufferBinding {
            binding: dyn_total_bind,
            name: "__gpu_total_elements".to_string(),
            element: ElementType::U32,
            len: 1,
            shape: vec![1],
            writable: false,
        });
        let _total_addr = add_kernel_param(&mut kout, form::Type::Address);

        let stride_c = kout.int(form::Bits::B32, i128::from(in_et.byte_stride()));
        let byte_off = kout.binary(form::Binary::Mul, gid, stride_c);
        let in_addr = kout.binary(form::Binary::Add, in_base, byte_off);
        let loaded = kout.emit(
            form::Op::Load {
                ty: in_et.scalar_type(),
                address: in_addr,
            },
            vec![in_et.scalar_type()],
        )[0];
        let in_val = self.narrow_gpu_loaded_scalar(&mut kout, in_elem, loaded);

        let saved_kernels = self.gpu_kernels.take();
        let prev_in_gpu_kernel = self.in_gpu_kernel;
        self.in_gpu_kernel = true;
        let res_vals = match callee {
            Func::Named(instance) => {
                let prepared = self.copy_for(&mut kout, instance);
                self.finish_call(&mut kout, prepared, vec![in_val], out_elem)
            }
            Func::Lambda(lambda, _, lenv) => {
                let ls = kout.names().len();
                kout.define(&lambda.params[0].0, in_elem.clone(), vec![in_val]);
                let gives = self.block(&mut kout, &lambda.body, lenv);
                kout.names_mut().truncate(ls);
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
        let mut out_v = res_vals[0];
        let want_ty = out_et.scalar_type();
        if kout.types[out_v.0] != want_ty
            && let (form::Type::Int(src_bits), form::Type::Int(dst_bits)) =
                (kout.types[out_v.0], want_ty)
            && src_bits.count() < dst_bits.count()
        {
            let signed = matches!(out_et, ElementType::I32 | ElementType::I64);
            out_v = kout.emit(
                form::Op::Widen {
                    value: out_v,
                    signed,
                },
                vec![want_ty],
            )[0];
        }
        kout.blocks[kout.current].end = form::End::Return(vec![out_v]);

        let out_binding = inputs.len() as u32;
        let kernel_index = self.gpu_kernels.as_ref().map_or(0, Vec::len);
        let name = format!("gpu_dyn_map_{kernel_index}");
        Ok(KernelSpec {
            name: name.clone(),
            shape: Vec::new(),
            total_elements: 0,
            dynamic_total_binding: Some(dyn_total_bind),
            local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
            inputs,
            output: BufferBinding {
                binding: out_binding,
                name: "out".to_string(),
                element: out_et,
                len: 0,
                shape: Vec::new(),
                writable: true,
            },
            reduction: ReductionKind::None,
            gemm: None,
            body: form::Function {
                types: kout.types,
                results: vec![want_ty],
                blocks: kout.blocks,
                cold: false,
                name,
            },
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_dyn_map_cpu(
        &mut self,
        out: &mut Out<'a>,
        src_ptr: form::Value,
        dst: form::Value,
        total_elems: form::Value,
        src_info: (&Ty, &[(form::Type, u64)], u64),
        dst_info: (&Ty, &[(form::Type, u64)], u64),
        callee: &Func<'a>,
    ) {
        let (in_elem, src_scalars, src_stride) = src_info;
        let (out_elem, out_scalars, dst_stride) = dst_info;
        let start = out.int(form::Bits::B64, 0);
        let head = out.new_block();
        let idx = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[head].params = vec![idx];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![start],
        });

        out.current = head;
        let cond = out.compare(form::Compare::LessU, idx, total_elems);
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
        let elem_vals = self.load(out, s_addr, src_scalars);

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

        let d_stride = out.int(form::Bits::B64, i128::from(dst_stride));
        let d_off = out.binary(form::Binary::Mul, idx, d_stride);
        let d_addr = out.binary(form::Binary::Add, dst, d_off);
        for (&v, &(sty, place)) in res_vals.iter().zip(out_scalars) {
            let to = out.moved(d_addr, place);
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
        let next_idx = out.binary(form::Binary::Add, idx, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: head,
            args: vec![next_idx],
        });

        out.current = exit_blk;
    }
}

enum FusionConsumer<'a> {
    For(&'a For, &'a Expr),
    Reduction,
    Map(&'a Call),
}
