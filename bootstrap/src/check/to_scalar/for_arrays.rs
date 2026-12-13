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
use crate::target::gpu_runtime::{
    BINDING_INLINE, BINDING_RESIDENT, OUT_INLINE, OUT_RESIDENT, encode_kernel_blob,
};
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
            self.extract_for_kernel(out, &ty, f, ReductionKind::None, env)
        } else {
            None
        };
        if let Some(ref spec) = extracted_spec
            && let Some(kernels) = self.gpu_kernels.as_mut()
        {
            kernels.push(spec.clone());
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
        if let Some(ref spec) = extracted_spec
            && let Some((kernel_id, datum_idx)) = self.embed_gpu_kernel_blob(spec)
            && let Some((bindings_ptr, binding_count)) = self.build_gpu_bindings(out, spec)
        {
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
                let saved_kernels = self.gpu_kernels.take();
                self.in_device = 0;
                self.round(out, &f.round, Some((&home, element, &indices)), env);
                self.in_device = saved_in_device;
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
                    if boxed {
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
            let saved_kernels = self.gpu_kernels.take();
            self.in_device = 0;
            self.lower_for_cpu(out, f, &home, element, &indices, boxed, env);
            self.in_device = saved_in_device;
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

    /// Lowers a `for` comprehension on CPU, recognizing 2D float GEMM
    /// contractions (`for i, j { sum(for k { a[i, k] * b[k, j] }) }`) into
    /// cache-friendly `ikj` nested loops with contiguous inner-loop strides
    /// so target backends can vectorize the inner SAXPY loop.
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
        if boxed && self.try_lower_cpu_gemm(out, f, home, element, indices, env) {
            return;
        }
        self.round(out, &f.round, Some((home, element, indices)), env);
    }

    fn try_lower_cpu_gemm(
        &mut self,
        out: &mut Out<'a>,
        f: &'a For,
        home: &Home,
        element: &Ty,
        indices: &[(&str, u64)],
        env: &[Ty],
    ) -> bool {
        let Ty::Float(fsize) = *element else {
            return false;
        };
        let [(i_name, m), (j_name, n)] = *indices else {
            return false;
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
        if k_name == i_name || k_name == j_name {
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

        let lookup_mat = |name: &str, want_shape: [u64; 2]| -> Option<form::Value> {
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

        let match_a = |expr: &Expr| -> Option<(form::Value, bool)> {
            let (name, idxs) = Self::extract_indexed_names(expr)?;
            match idxs.as_slice() {
                [x0, x1] if *x0 == i_name && *x1 == k_name => {
                    Some((lookup_mat(name, [m, k])?, false))
                }
                [x0, x1] if *x0 == k_name && *x1 == i_name => {
                    Some((lookup_mat(name, [k, m])?, true))
                }
                _ => None,
            }
        };

        let match_b = |expr: &Expr| -> Option<form::Value> {
            let (name, idxs) = Self::extract_indexed_names(expr)?;
            match idxs.as_slice() {
                [x0, x1] if *x0 == k_name && *x1 == j_name => lookup_mat(name, [k, n]),
                _ => None,
            }
        };

        let ((a_ptr, a_trans), b_ptr) = if let (Some(a), Some(b)) = (match_a(left), match_b(right))
        {
            (a, b)
        } else if let (Some(a), Some(b)) = (match_a(right), match_b(left)) {
            (a, b)
        } else {
            return false;
        };

        let fbits = float_bits(fsize);
        let fty = form::Type::Float(fbits);
        let stride = home.stride;
        let zero_f = match fbits {
            form::FloatBits::F32 => {
                out.constant(form::Constant::Float(0.0f32.to_bits() as u64), fty)
            }
            form::FloatBits::F64 => out.constant(form::Constant::Float(0.0f64.to_bits()), fty),
        };
        let c_ptr = home.frame;

        // Outer loop: i in 0..m
        let zero64 = out.int(form::Bits::B64, 0);
        let m_lim = out.int(form::Bits::B64, i128::from(m));
        let i_head = out.new_block();
        let i_var = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[i_head].params = vec![i_var];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: i_head,
            args: vec![zero64],
        });

        out.current = i_head;
        let i_cond = out.compare(form::Compare::LessU, i_var, m_lim);
        let i_exit = out.new_block();
        let i_body = out.new_block();
        out.blocks[i_head].end = form::End::Switch {
            on: i_cond,
            jumps: vec![
                form::Jump {
                    block: i_exit,
                    args: Vec::new(),
                },
                form::Jump {
                    block: i_body,
                    args: Vec::new(),
                },
            ],
        };

        out.current = i_body;
        let row_bytes = out.int(form::Bits::B64, i128::from(n * stride));
        let c_row_off = out.binary(form::Binary::Mul, i_var, row_bytes);
        let c_row = out.binary(form::Binary::Add, c_ptr, c_row_off);

        // Zero-initialize c[i, 0..n]
        let z_head = out.new_block();
        let z_j = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[z_head].params = vec![z_j];
        let z_start = out.int(form::Bits::B64, 0);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: z_head,
            args: vec![z_start],
        });

        out.current = z_head;
        let n_lim = out.int(form::Bits::B64, i128::from(n));
        let z_cond = out.compare(form::Compare::LessU, z_j, n_lim);
        let z_exit = out.new_block();
        let z_body = out.new_block();
        out.blocks[z_head].end = form::End::Switch {
            on: z_cond,
            jumps: vec![
                form::Jump {
                    block: z_exit,
                    args: Vec::new(),
                },
                form::Jump {
                    block: z_body,
                    args: Vec::new(),
                },
            ],
        };

        out.current = z_body;
        let stride_val = out.int(form::Bits::B64, i128::from(stride));
        let z_off = out.binary(form::Binary::Mul, z_j, stride_val);
        let z_addr = out.binary(form::Binary::Add, c_row, z_off);
        out.emit(
            form::Op::Store {
                ty: fty,
                address: z_addr,
                value: zero_f,
            },
            Vec::new(),
        );
        let one64 = out.int(form::Bits::B64, 1);
        let z_next = out.binary(form::Binary::Add, z_j, one64);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: z_head,
            args: vec![z_next],
        });

        // Middle loop: k in 0..K
        out.current = z_exit;
        let k_head = out.new_block();
        let k_var = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[k_head].params = vec![k_var];
        let k_start = out.int(form::Bits::B64, 0);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: k_head,
            args: vec![k_start],
        });

        out.current = k_head;
        let k_lim = out.int(form::Bits::B64, i128::from(k));
        let k_cond = out.compare(form::Compare::LessU, k_var, k_lim);
        let k_exit = out.new_block();
        let k_body = out.new_block();
        out.blocks[k_head].end = form::End::Switch {
            on: k_cond,
            jumps: vec![
                form::Jump {
                    block: k_exit,
                    args: Vec::new(),
                },
                form::Jump {
                    block: k_body,
                    args: Vec::new(),
                },
            ],
        };

        out.current = k_body;
        let a_idx = if a_trans {
            let m_c = out.int(form::Bits::B64, i128::from(m));
            let km = out.binary(form::Binary::Mul, k_var, m_c);
            out.binary(form::Binary::Add, km, i_var)
        } else {
            let k_c = out.int(form::Bits::B64, i128::from(k));
            let ik = out.binary(form::Binary::Mul, i_var, k_c);
            out.binary(form::Binary::Add, ik, k_var)
        };
        let a_stride = out.int(form::Bits::B64, i128::from(stride));
        let a_off = out.binary(form::Binary::Mul, a_idx, a_stride);
        let a_addr = out.binary(form::Binary::Add, a_ptr, a_off);
        let a_ik = out.emit(
            form::Op::Load {
                ty: fty,
                address: a_addr,
            },
            vec![fty],
        )[0];

        let b_row_bytes = out.int(form::Bits::B64, i128::from(n * stride));
        let b_row_off = out.binary(form::Binary::Mul, k_var, b_row_bytes);
        let b_row = out.binary(form::Binary::Add, b_ptr, b_row_off);

        // Inner loop: j in 0..n (contiguous SAXPY: c_row[j] += a_ik * b_row[j])
        let j_head = out.new_block();
        let j_var = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[j_head].params = vec![j_var];
        let j_start = out.int(form::Bits::B64, 0);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: j_head,
            args: vec![j_start],
        });

        out.current = j_head;
        let j_lim = out.int(form::Bits::B64, i128::from(n));
        let j_cond = out.compare(form::Compare::LessU, j_var, j_lim);
        let j_exit = out.new_block();
        let j_body = out.new_block();
        out.blocks[j_head].end = form::End::Switch {
            on: j_cond,
            jumps: vec![
                form::Jump {
                    block: j_exit,
                    args: Vec::new(),
                },
                form::Jump {
                    block: j_body,
                    args: Vec::new(),
                },
            ],
        };

        out.current = j_body;
        let j_stride = out.int(form::Bits::B64, i128::from(stride));
        let j_off = out.binary(form::Binary::Mul, j_var, j_stride);
        let b_addr = out.binary(form::Binary::Add, b_row, j_off);
        let b_kj = out.emit(
            form::Op::Load {
                ty: fty,
                address: b_addr,
            },
            vec![fty],
        )[0];
        let c_addr = out.binary(form::Binary::Add, c_row, j_off);
        let c_ij = out.emit(
            form::Op::Load {
                ty: fty,
                address: c_addr,
            },
            vec![fty],
        )[0];
        let prod = out.float_binary(form::FloatBinary::Mul, a_ik, b_kj);
        let sum = out.float_binary(form::FloatBinary::Add, c_ij, prod);
        out.emit(
            form::Op::Store {
                ty: fty,
                address: c_addr,
                value: sum,
            },
            Vec::new(),
        );
        let j_one = out.int(form::Bits::B64, 1);
        let j_next = out.binary(form::Binary::Add, j_var, j_one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: j_head,
            args: vec![j_next],
        });

        // Next k
        out.current = j_exit;
        let k_one = out.int(form::Bits::B64, 1);
        let k_next = out.binary(form::Binary::Add, k_var, k_one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: k_head,
            args: vec![k_next],
        });

        // Next i
        out.current = k_exit;
        let i_one = out.int(form::Bits::B64, 1);
        let i_next = out.binary(form::Binary::Add, i_var, i_one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: i_head,
            args: vec![i_next],
        });

        out.current = i_exit;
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
        let extracted_spec = if self.in_device > 0 && !self.in_comptime && !self.in_gpu_kernel {
            let arg_expr = &call.args[0].value;
            let arg_ty = self.typed.type_of(arg_expr, env);
            if let Expr::For(f) = arg_expr {
                let spec = self.extract_for_kernel(out, &arg_ty, f, kind, env);
                if spec.is_some() {
                    prev_skip = self.skip_for_addr.replace(addr(arg_expr));
                }
                spec
            } else {
                let direct_name = match arg_expr {
                    Expr::Name { name, .. } => Some(name.as_str()),
                    _ => None,
                };
                self.extract_direct_reduction_kernel(&arg_ty, kind, direct_name)
            }
        } else {
            None
        };
        if let Some(ref spec) = extracted_spec
            && let Some(kernels) = self.gpu_kernels.as_mut()
        {
            kernels.push(spec.clone());
        }

        let can_dispatch_native = matches!(&call.args[0].value, Expr::For(_) | Expr::Name { .. });
        if can_dispatch_native
            && let Some(ref spec) = extracted_spec
            && let Some((kernel_id, datum_idx)) = self.embed_gpu_kernel_blob(spec)
            && let Some((bindings_ptr, binding_count)) = self.build_gpu_bindings(out, spec)
        {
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
            let saved_kernels = self.gpu_kernels.take();
            self.in_device = 0;
            let (elem_ty, acc) = if let Some((et, vals)) =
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
                    values: if self.is_boxed_array(&b.ty) {
                        vec![buf_addr]
                    } else {
                        Vec::new()
                    },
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
        let prev_in_gpu_kernel = self.in_gpu_kernel;
        let Some(Stmt::Expr(last_expr)) = f.round.body.last() else {
            self.gpu_kernels = saved_kernels;
            return None;
        };
        self.in_gpu_kernel = true;
        let gives = self.block(&mut kout, &f.round.body, env);
        let given = self.typed.type_of(last_expr, env);
        let held = self.held_as(&mut kout, &given, element, gives);
        self.in_gpu_kernel = prev_in_gpu_kernel;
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

        let gemm = if reduction == ReductionKind::None {
            self.detect_gemm_spec(f, &indices, &inputs, &output, env)
        } else {
            None
        };
        let local_size = if gemm.is_some() {
            [GEMM_TILE, GEMM_TILE, 1]
        } else {
            [DEFAULT_LOCAL_SIZE, 1, 1]
        };

        Some(KernelSpec {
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

    fn extract_indexed_names(expr: &Expr) -> Option<(&str, Vec<&str>)> {
        let Expr::Index { of, index, .. } = expr else {
            return None;
        };
        let Expr::Name { name: buf_name, .. } = of.as_ref() else {
            return None;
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
        Some((buf_name.as_str(), idxs))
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

    /// Compiles `spec` to both SPIR-V (Linux/Windows) and MSL (macOS) and embeds
    /// `[spirv_len: u32][msl_len: u32][spirv_blob][msl_blob]` into `self.data`.
    fn embed_gpu_kernel_blob(&mut self, spec: &KernelSpec) -> Option<(u32, usize)> {
        let kernel_id = self.next_gpu_kernel_id;
        let spirv_blob = encode_kernel_blob(kernel_id, spec, false).unwrap_or_default();
        let msl_blob = encode_kernel_blob(kernel_id, spec, true).unwrap_or_default();
        if spirv_blob.is_empty() && msl_blob.is_empty() {
            return None;
        }
        self.next_gpu_kernel_id += 1;
        let mut combined = Vec::with_capacity(8 + spirv_blob.len() + msl_blob.len());
        combined.extend_from_slice(&(spirv_blob.len() as u32).to_le_bytes());
        combined.extend_from_slice(&(msl_blob.len() as u32).to_le_bytes());
        combined.extend_from_slice(&spirv_blob);
        combined.extend_from_slice(&msl_blob);
        let datum_idx = self.data.len();
        self.data.push(form::Datum::from(combined));
        Some((kernel_id, datum_idx))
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

    /// Builds the on-stack bindings table for `Runtime::GpuDispatch`.
    /// Each 24-byte entry is `[kind: u32, pad: u32, ptr_or_id: Address/u64, byte_len: u64]`.
    fn build_gpu_bindings(
        &mut self,
        out: &mut Out<'a>,
        spec: &KernelSpec,
    ) -> Option<(form::Value, u64)> {
        let count = spec.inputs.len();
        let table = out.emit(
            form::Op::Frame {
                bytes: (count.max(1) as u64) * 24,
            },
            vec![form::Type::Address],
        )[0];
        for (idx, inp) in spec.inputs.iter().enumerate() {
            let bound = out.frames[out.at]
                .iter()
                .rev()
                .find(|b| b.name == inp.name)?
                .clone();
            let elem_stride = u64::from(inp.element.byte_stride());
            let byte_len = u64::from(inp.len) * elem_stride;
            let host_ptr = if let Some(ref home) = bound.home {
                if home.stride == elem_stride {
                    home.frame
                } else {
                    let vals = out.load_array(home);
                    if vals.len() != inp.len as usize {
                        return None;
                    }
                    Self::store_gpu_values_to_frame(out, &vals, inp.element).0
                }
            } else if self.is_boxed_array(&bound.ty) && bound.values.len() == 1 {
                let (in_elem, _) = bound.ty.elements().expect("boxed array");
                let elem_scalars = self.scalars(in_elem);
                let (_, native_stride) = form::element(&elem_scalars);
                if native_stride == elem_stride {
                    bound.values[0]
                } else {
                    Self::copy_boxed_to_gpu_buf(
                        out,
                        bound.values[0],
                        u64::from(inp.len),
                        elem_scalars[0],
                        native_stride,
                        inp.element,
                    )
                }
            } else {
                if bound.values.len() != inp.len as usize {
                    return None;
                }
                Self::store_gpu_values_to_frame(out, &bound.values, inp.element).0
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
            if let Some(&handle) = out.gpu_handles.get(&inp.name) {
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
        Some((table, count as u64))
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
    ) -> Vec<form::Value> {
        if let Some((elem_ty, total)) = ty.elements()
            && total > 0
            && let Some(et) = element_type_of(elem_ty)
        {
            let stride = u64::from(et.byte_stride());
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
                let elem_scalars = self.scalars(elem_ty);
                let (_, native_stride) = form::element(&elem_scalars);
                let gpu_out_ptr = if native_stride == stride {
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
                let want_ty = et.scalar_type();
                let mut gpu_vals = Vec::with_capacity(host_vals.len());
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
                        loaded =
                            out.emit(form::Op::Narrow(loaded), vec![form::Type::Int(want_b)])[0];
                    }
                    gpu_vals.push(loaded);
                }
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
        let vals = self.download_gpu_values(out, handle, gives, host_vals, true);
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
