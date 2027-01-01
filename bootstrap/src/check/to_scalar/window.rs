//! Lowering for `std.window` default runtime operations (`system_create`,
//! `system_close`, `system_next_event`, `system_request_redraw`,
//! `system_render`) and `std.gpu` graphics runtime calls (`mesh`, `pipeline`,
//! `window_clear`, `window_draw`).

use super::*;
use crate::target::spirv::ShaderField;

fn jump_to(out: &mut Out<'_>, block: usize, args: Vec<form::Value>) {
    out.blocks[out.current].end = form::End::Jump(form::Jump { block, args });
}

impl<'a> Lowering<'a> {
    /// Lowers a `std.window` default effect operation (`Window.create`,
    /// `Window.close`, `Window.next_event`, `Window.request_redraw`,
    /// `Window.render`) when no custom `with Window(...)` handler is in force.
    pub(super) fn window_system_op(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        f: usize,
        through: &str,
        gives: Ty,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let defs = self.typed.defs;
        let g = defs
            .function(defs.file.functions[f].pos, through)
            .expect("std.window has the system_* function");
        let instance = Instance {
            template: Template::Free(g),
            args: Vec::new(),
        };
        let params = defs.params(instance.template);
        let mut args: Vec<Option<Bound<'a>>> = vec![None; params.len()];
        for (arg, at) in call.args.iter().zip(
            params_of(&params, defs.by_position(instance.template), &call.args).expect("checked"),
        ) {
            args[at] = Some(self.argument(out, &arg.value, &params[at], env));
        }
        let args: Vec<Bound<'a>> = args.into_iter().map(|a| a.expect("given")).collect();

        match through {
            "system_create" => {
                // params: (title: str, width: u32, height: u32) -> Win
                let title_ptr = args[0].values[0];
                let title_len = args[0].values[1];
                let width = args[1].values[0];
                let height = args[2].values[0];
                let win_id = self.call_runtime(
                    out,
                    Runtime::WindowCreate,
                    vec![title_ptr, title_len, width, height],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0];
                let zero64 = out.int(form::Bits::B64, 0);
                let is_zero = out.emit(
                    form::Op::Compare {
                        op: form::Compare::Equal,
                        a: win_id,
                        b: zero64,
                        secret: false,
                    },
                    vec![form::Type::Int(form::Bits::B8)],
                )[0];
                let false_v = out.int(form::Bits::B8, 0);
                let true_v = out.int(form::Bits::B8, 1);
                let opened = out.emit(
                    form::Op::Choose {
                        on: is_zero,
                        then: false_v,
                        otherwise: true_v,
                        secret: false,
                    },
                    vec![form::Type::Int(form::Bits::B8)],
                )[0];
                let closed = self.close(out, &gives, vec![win_id, opened]);
                (gives, closed)
            }
            "system_close" => {
                let win_id = args[0].values[0];
                self.call_runtime(out, Runtime::WindowClose, vec![win_id], Vec::new());
                (gives, Vec::new())
            }
            "system_request_redraw" => {
                let win_vals = args[0].values.clone();
                let win_id = win_vals[0];
                self.call_runtime(out, Runtime::WindowRequestRedraw, vec![win_id], Vec::new());
                (gives, win_vals)
            }
            "system_next_event" => {
                let win_vals = args[0].values.clone();
                let win_id = win_vals[0];
                let event_ty = match &gives {
                    Ty::Tuple(items) if items.len() == 2 => items[1].clone(),
                    other => other.clone(),
                };
                let ev_vals = self.lower_window_next_event(out, win_id, &event_ty);
                let mut combined = win_vals;
                combined.extend(ev_vals);
                let closed = self.close(out, &gives, combined);
                (gives, closed)
            }
            "system_render" => {
                let win_vals = args[0].values.clone();
                let win_id = win_vals[0];
                let body_func = args[1].func.clone();
                let frame_ty = self.find_std_struct("std.gpu", "Frame");
                let dim_buf = out.emit(form::Op::Frame { bytes: 16 }, vec![form::Type::Address])[0];
                let ok = self.call_runtime(
                    out,
                    Runtime::WindowBeginFrame,
                    vec![win_id, dim_buf],
                    vec![form::Type::Int(form::Bits::B8)],
                )[0];

                let render_blk = out.new_block();
                let done_blk = out.new_block();
                out.switch_to(ok, vec![done_blk, render_blk]);

                out.current = render_blk;
                if let (Some(func), Some(fty)) = (body_func, frame_ty) {
                    let w32 = out.emit(
                        form::Op::Load {
                            ty: form::Type::Int(form::Bits::B32),
                            address: dim_buf,
                        },
                        vec![form::Type::Int(form::Bits::B32)],
                    )[0];
                    let h_addr = out.moved(dim_buf, 4);
                    let h32 = out.emit(
                        form::Op::Load {
                            ty: form::Type::Int(form::Bits::B32),
                            address: h_addr,
                        },
                        vec![form::Type::Int(form::Bits::B32)],
                    )[0];
                    let w64 = out.emit(
                        form::Op::Widen {
                            signed: false,
                            value: w32,
                        },
                        vec![form::Type::Int(form::Bits::B64)],
                    )[0];
                    let h64 = out.emit(
                        form::Op::Widen {
                            signed: false,
                            value: h32,
                        },
                        vec![form::Type::Int(form::Bits::B64)],
                    )[0];
                    let f32_ty = form::Type::Float(form::FloatBits::F32);
                    let f0 = out.constant(form::Constant::Float(0.0f32.to_bits() as u64), f32_ty);
                    let f1 = out.constant(form::Constant::Float(1.0f32.to_bits() as u64), f32_ty);
                    let zero_ptr = out.zero(form::Type::Address);
                    let zero64 = out.int(form::Bits::B64, 0);
                    let frame_vals =
                        self.close(out, &fty, vec![w64, h64, f0, f0, f0, f1, zero_ptr, zero64]);
                    let frame_bound = Bound {
                        name: String::new(),
                        ty: fty,
                        values: frame_vals,
                        func: None,
                        home: None,
                        comptime: None,
                    };
                    let _ = self.run_func(out, func, vec![frame_bound], &Ty::Nothing, false);
                }
                self.call_runtime(out, Runtime::WindowEndFrame, vec![win_id], Vec::new());
                jump_to(out, done_blk, Vec::new());

                out.current = done_blk;
                (gives, win_vals)
            }
            _ => {
                let mut result = self.run_func(out, Func::Named(instance), args, &gives, false);
                if gives == Ty::Nothing {
                    result.clear();
                }
                (gives, result)
            }
        }
    }

    /// Calls `Runtime::WindowNextEvent(win_id, ev_buf)` and decodes the 5-word
    /// wire payload `[tag, a, b, c, d]` into `std.window.Event`.
    fn lower_window_next_event(
        &mut self,
        out: &mut Out<'a>,
        win_id: form::Value,
        event_ty: &Ty,
    ) -> Vec<form::Value> {
        let key_ty = self
            .find_std_enum("std.window", "Key")
            .expect("std.window.Key exists");
        let btn_ty = self
            .find_std_enum("std.window", "Button")
            .expect("std.window.Button exists");

        let ev_buf = out.emit(form::Op::Frame { bytes: 24 }, vec![form::Type::Address])[0];
        self.call_runtime(
            out,
            Runtime::WindowNextEvent,
            vec![win_id, ev_buf],
            Vec::new(),
        );

        let u32_ty = form::Type::Int(form::Bits::B32);
        let f32_ty = form::Type::Float(form::FloatBits::F32);
        let tag = out.emit(
            form::Op::Load {
                ty: u32_ty,
                address: ev_buf,
            },
            vec![u32_ty],
        )[0];
        let a_addr = out.moved(ev_buf, 4);
        let b_addr = out.moved(ev_buf, 8);
        let c_addr = out.moved(ev_buf, 12);
        let a_u32 = out.emit(
            form::Op::Load {
                ty: u32_ty,
                address: a_addr,
            },
            vec![u32_ty],
        )[0];
        let b_u32 = out.emit(
            form::Op::Load {
                ty: u32_ty,
                address: b_addr,
            },
            vec![u32_ty],
        )[0];
        let c_u32 = out.emit(
            form::Op::Load {
                ty: u32_ty,
                address: c_addr,
            },
            vec![u32_ty],
        )[0];

        let seven = out.int(form::Bits::B32, 7);
        let zero32 = out.int(form::Bits::B32, 0);
        let valid = out.emit(
            form::Op::Compare {
                op: form::Compare::LessU,
                a: tag,
                b: seven,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B8)],
        )[0];
        let safe_tag = out.emit(
            form::Op::Choose {
                on: valid,
                then: tag,
                otherwise: zero32,
                secret: false,
            },
            vec![u32_ty],
        )[0];

        let b_close = out.new_block();
        let b_resize = out.new_block();
        let b_key_down = out.new_block();
        let b_key_up = out.new_block();
        let b_ptr_move = out.new_block();
        let b_ptr_btn = out.new_block();
        let b_redraw = out.new_block();
        let done_blk = out.new_block();
        let ev_scalar_tys = self.scalars(event_ty);
        let done_params: Vec<form::Value> = ev_scalar_tys.iter().map(|&t| out.fresh(t)).collect();
        out.blocks[done_blk].params = done_params.clone();

        out.switch_to(
            safe_tag,
            vec![
                b_close, b_resize, b_key_down, b_key_up, b_ptr_move, b_ptr_btn, b_redraw,
            ],
        );

        // 0: Event.close
        out.current = b_close;
        let v_close = self.wrap_case(out, event_ty, 0, &[]);
        jump_to(out, done_blk, v_close);

        // 1: Event.resize(Size(width: a, height: b))
        out.current = b_resize;
        let v_resize = self.wrap_case(out, event_ty, 1, &[a_u32, b_u32]);
        jump_to(out, done_blk, v_resize);

        // 2: Event.key_down(key)
        out.current = b_key_down;
        let key_dn = self.decode_window_key(out, &key_ty, a_u32, b_u32);
        let v_key_dn = self.wrap_case(out, event_ty, 2, &key_dn);
        jump_to(out, done_blk, v_key_dn);

        // 3: Event.key_up(key)
        out.current = b_key_up;
        let key_up = self.decode_window_key(out, &key_ty, a_u32, b_u32);
        let v_key_up = self.wrap_case(out, event_ty, 3, &key_up);
        jump_to(out, done_blk, v_key_up);

        // 4: Event.pointer_move(Point(x, y))
        out.current = b_ptr_move;
        let x_f32 = out.emit(
            form::Op::Load {
                ty: f32_ty,
                address: a_addr,
            },
            vec![f32_ty],
        )[0];
        let y_f32 = out.emit(
            form::Op::Load {
                ty: f32_ty,
                address: b_addr,
            },
            vec![f32_ty],
        )[0];
        let v_ptr_move = self.wrap_case(out, event_ty, 4, &[x_f32, y_f32]);
        jump_to(out, done_blk, v_ptr_move);

        // 5: Event.pointer_button(PointerButton(button, pressed))
        out.current = b_ptr_btn;
        let mut pb_payload = self.decode_window_button(out, &btn_ty, a_u32, b_u32);
        let is_zero_c = out.emit(
            form::Op::Compare {
                op: form::Compare::Equal,
                a: c_u32,
                b: zero32,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B8)],
        )[0];
        let f_bool = out.int(form::Bits::B8, 0);
        let t_bool = out.int(form::Bits::B8, 1);
        let pressed = out.emit(
            form::Op::Choose {
                on: is_zero_c,
                then: f_bool,
                otherwise: t_bool,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B8)],
        )[0];
        pb_payload.push(pressed);
        let v_ptr_btn = self.wrap_case(out, event_ty, 5, &pb_payload);
        jump_to(out, done_blk, v_ptr_btn);

        // 6: Event.redraw
        out.current = b_redraw;
        let v_redraw = self.wrap_case(out, event_ty, 6, &[]);
        jump_to(out, done_blk, v_redraw);

        out.current = done_blk;
        done_params
    }

    fn decode_window_key(
        &mut self,
        out: &mut Out<'a>,
        key_ty: &Ty,
        ktag: form::Value,
        kcode: form::Value,
    ) -> Vec<form::Value> {
        let u32_ty = form::Type::Int(form::Bits::B32);
        let eleven = out.int(form::Bits::B32, 11);
        let ten = out.int(form::Bits::B32, 10);
        let valid = out.emit(
            form::Op::Compare {
                op: form::Compare::LessU,
                a: ktag,
                b: eleven,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B8)],
        )[0];
        let safe = out.emit(
            form::Op::Choose {
                on: valid,
                then: ktag,
                otherwise: ten,
                secret: false,
            },
            vec![u32_ty],
        )[0];

        let mut arms = Vec::with_capacity(11);
        for _ in 0..11 {
            arms.push(out.new_block());
        }
        let done = out.new_block();
        let params: Vec<form::Value> = self.scalars(key_ty).iter().map(|&t| out.fresh(t)).collect();
        out.blocks[done].params = params.clone();

        out.switch_to(safe, arms.clone());
        for (k, blk) in arms.into_iter().enumerate() {
            out.current = blk;
            let vals = if k == 9 || k == 10 {
                self.wrap_case(out, key_ty, k, &[kcode])
            } else {
                self.wrap_case(out, key_ty, k, &[])
            };
            jump_to(out, done, vals);
        }
        out.current = done;
        params
    }

    fn decode_window_button(
        &mut self,
        out: &mut Out<'a>,
        btn_ty: &Ty,
        btag: form::Value,
        bother: form::Value,
    ) -> Vec<form::Value> {
        let u32_ty = form::Type::Int(form::Bits::B32);
        let four = out.int(form::Bits::B32, 4);
        let three = out.int(form::Bits::B32, 3);
        let valid = out.emit(
            form::Op::Compare {
                op: form::Compare::LessU,
                a: btag,
                b: four,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B8)],
        )[0];
        let safe = out.emit(
            form::Op::Choose {
                on: valid,
                then: btag,
                otherwise: three,
                secret: false,
            },
            vec![u32_ty],
        )[0];

        let mut arms = Vec::with_capacity(4);
        for _ in 0..4 {
            arms.push(out.new_block());
        }
        let done = out.new_block();
        let params: Vec<form::Value> = self.scalars(btn_ty).iter().map(|&t| out.fresh(t)).collect();
        out.blocks[done].params = params.clone();

        out.switch_to(safe, arms.clone());
        for (k, blk) in arms.into_iter().enumerate() {
            out.current = blk;
            let vals = if k == 3 {
                self.wrap_case(out, btn_ty, 3, &[bother])
            } else {
                self.wrap_case(out, btn_ty, k, &[])
            };
            jump_to(out, done, vals);
        }
        out.current = done;
        params
    }

    fn find_std_struct(&self, module: &str, name: &str) -> Option<Ty> {
        let defs = self.typed.defs;
        let idx = defs.file.structs.iter().position(|s| {
            s.name == name
                && defs
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(s.pos) && label == module)
        })?;
        Some(Ty::Struct(idx, Vec::new()))
    }

    fn find_std_enum(&self, module: &str, name: &str) -> Option<Ty> {
        let defs = self.typed.defs;
        let idx = defs.file.enums.iter().position(|e| {
            e.name == name
                && defs
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(e.pos) && label == module)
        })?;
        Some(Ty::Enum(idx, Vec::new()))
    }

    /// Lowers `std.gpu.mesh(vertices)` to upload vertex bytes to the host
    /// window/graphics runtime and return `Mesh[V](id: mesh_id, marker: .none)`.
    pub(super) fn gpu_mesh_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 1 || instance.args.is_empty() {
            return None;
        }
        let v_ty = instance.args.last()?.clone();
        let mut v_fields: Vec<ShaderField> = Vec::new();
        let mut v_stride = 0u32;
        if !self.flatten_shader_type(&v_ty, "", false, &mut v_fields, &mut v_stride)
            || v_stride == 0
        {
            return None;
        }
        let scalars_per_vertex: usize = v_fields.iter().map(|f| f.ty.scalar_count()).sum();
        if scalars_per_vertex == 0 {
            return None;
        }

        let (val_ty, val_scalars) = self.expr(out, &call.args[0].value, env);
        let mesh_id = match &val_ty {
            Ty::Array(_, n) if *n > 0 && self.is_boxed_array(&val_ty) && val_scalars.len() == 1 => {
                let v_count = *n as u32;
                let byte_len = (*n) * u64::from(v_stride);
                let blen = out.int(form::Bits::B64, i128::from(byte_len));
                let vc = out.int(form::Bits::B32, i128::from(v_count));
                self.call_runtime(
                    out,
                    Runtime::WindowUploadMesh,
                    vec![val_scalars[0], blen, vc],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0]
            }
            Ty::Array(_, n)
                if *n > 0 && val_scalars.len() == (*n as usize) * scalars_per_vertex =>
            {
                let v_count = *n as u32;
                let byte_len = (*n) * u64::from(v_stride);
                let frame = out.emit(
                    form::Op::Frame {
                        bytes: byte_len.max(8),
                    },
                    vec![form::Type::Address],
                )[0];
                for vi in 0..(*n as usize) {
                    let base_off = (vi as u64) * u64::from(v_stride);
                    let v_slice =
                        &val_scalars[vi * scalars_per_vertex..(vi + 1) * scalars_per_vertex];
                    Self::store_shader_fields(out, frame, base_off, &v_fields, v_slice);
                }
                let blen = out.int(form::Bits::B64, i128::from(byte_len));
                let vc = out.int(form::Bits::B32, i128::from(v_count));
                self.call_runtime(
                    out,
                    Runtime::WindowUploadMesh,
                    vec![frame, blen, vc],
                    vec![form::Type::Int(form::Bits::B64)],
                )[0]
            }
            _ => out.int(form::Bits::B64, 0),
        };

        let mut out_vals = vec![mesh_id];
        let Ty::Struct(mesh_s, mesh_args) = gives else {
            return None;
        };
        let marker_ty = self.typed.defs.fields[*mesh_s][1].subst(mesh_args);
        for ty in self.scalars(&marker_ty) {
            out_vals.push(out.zero(ty));
        }
        let closed = self.close(out, gives, out_vals);
        Some((gives.clone(), closed))
    }

    /// Lowers `std.gpu.pipeline(vertex: ..., fragment: ...)` by deferring
    /// SPIR-V and MSL compilation until all helper functions are lowered and
    /// registering the active target's pipeline on the window runtime.
    pub(super) fn gpu_pipeline_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        instance: &Instance,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        let spec = self.extract_graphics_pipeline(out, call, instance, env)?;
        if let Some(pipelines) = self.gpu_graphics_pipelines.as_mut() {
            pipelines.push(spec.clone());
        }
        let datum_idx = self.data.len();
        self.data.push(form::Datum::from(vec![0u8; 8]));
        self.pending_graphics_blobs.push((datum_idx, spec));

        let blob_addr = out.constant(form::Constant::Data(datum_idx), form::Type::Address);
        let pipe_id = self.call_runtime(
            out,
            Runtime::WindowRegisterPipeline,
            vec![blob_addr],
            vec![form::Type::Int(form::Bits::B64)],
        )[0];

        let mut out_vals = vec![pipe_id];
        let Ty::Struct(pipe_s, pipe_args) = gives else {
            return None;
        };
        for field_idx in 1..self.typed.defs.fields[*pipe_s].len() {
            let fty = self.typed.defs.fields[*pipe_s][field_idx].subst(pipe_args);
            for ty in self.scalars(&fty) {
                out_vals.push(out.zero(ty));
            }
        }
        let closed = self.close(out, gives, out_vals);
        Some((gives.clone(), closed))
    }

    /// Lowers `std.gpu.window_clear(color, pixels, init)`:
    /// - When `init` is `Option[[h, w]Vec4]` (from `gpu.offscreen[h, w]`),
    ///   allocates a stack `Op::Frame` of `h * w * 16` bytes, initializes every
    ///   texel to `color`, and returns it as `Slice[Vec4]` (zero `<Alloc>`).
    /// - When `init` is `()` (from `gpu.clear`), invokes `Runtime::WindowClear`,
    ///   fills `pixels` in place if non-empty, and returns `pixels`.
    pub(super) fn gpu_window_clear_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 3 {
            return None;
        }
        let (_, color_vals) = self.expr(out, &call.args[0].value, env);
        if color_vals.len() != 4 {
            return None;
        }
        let init_ty = self.typed.type_of(&call.args[2].value, env);
        if let Ty::Enum(_, args) = &init_ty
            && let Some(Ty::Matrix(_, dims)) = args.first()
            && dims.len() == 2
        {
            let total = dims[0].checked_mul(dims[1])?;
            let bytes = total.checked_mul(16)?;
            let buf = out.emit(
                form::Op::Frame {
                    bytes: bytes.max(8),
                },
                vec![form::Type::Address],
            )[0];
            let count = out.int(form::Bits::B64, i128::from(total));
            Self::emit_fill_vec4_buffer(out, buf, count, &color_vals);
            return Some((gives.clone(), vec![buf, count]));
        }

        let (_, slice_vals) = self.expr(out, &call.args[1].value, env);
        if slice_vals.len() != 2 {
            return None;
        }
        self.call_runtime(out, Runtime::WindowClear, color_vals.clone(), Vec::new());
        Self::emit_fill_vec4_buffer(out, slice_vals[0], slice_vals[1], &color_vals);
        Some((gives.clone(), slice_vals))
    }

    fn emit_fill_vec4_buffer(
        out: &mut Out<'a>,
        ptr: form::Value,
        len: form::Value,
        color: &[form::Value],
    ) {
        let loop_blk = out.new_block();
        let body_blk = out.new_block();
        let done_blk = out.new_block();
        let i_param = out.fresh(form::Type::Int(form::Bits::B64));
        out.blocks[loop_blk].params = vec![i_param];

        let zero64 = out.int(form::Bits::B64, 0);
        jump_to(out, loop_blk, vec![zero64]);

        out.current = loop_blk;
        let in_bounds = out.emit(
            form::Op::Compare {
                op: form::Compare::LessU,
                a: i_param,
                b: len,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B8)],
        )[0];
        out.switch_to(in_bounds, vec![done_blk, body_blk]);

        out.current = body_blk;
        let sixteen = out.int(form::Bits::B64, 16);
        let byte_off = out.emit(
            form::Op::Binary {
                op: form::Binary::Mul,
                a: i_param,
                b: sixteen,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B64)],
        )[0];
        let elem_addr = out.emit(
            form::Op::Binary {
                op: form::Binary::Add,
                a: ptr,
                b: byte_off,
                secret: false,
            },
            vec![form::Type::Address],
        )[0];
        let f32_ty = form::Type::Float(form::FloatBits::F32);
        for (c, &val) in color.iter().enumerate().take(4) {
            let addr = if c == 0 {
                elem_addr
            } else {
                out.moved(elem_addr, (c as u64) * 4)
            };
            out.emit(
                form::Op::Store {
                    ty: f32_ty,
                    address: addr,
                    value: val,
                },
                Vec::new(),
            );
        }
        let one64 = out.int(form::Bits::B64, 1);
        let next_i = out.emit(
            form::Op::Binary {
                op: form::Binary::Add,
                a: i_param,
                b: one64,
                secret: false,
            },
            vec![form::Type::Int(form::Bits::B64)],
        )[0];
        jump_to(out, loop_blk, vec![next_i]);

        out.current = done_blk;
    }

    /// Lowers `std.gpu.window_draw(pipeline_id, mesh_id, uniforms)`.
    pub(super) fn gpu_window_draw_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 3 {
            return None;
        }
        let (_, pipe_vals) = self.expr(out, &call.args[0].value, env);
        let (_, mesh_vals) = self.expr(out, &call.args[1].value, env);
        let (u_ty, u_vals) = self.expr(out, &call.args[2].value, env);
        if pipe_vals.len() != 1 || mesh_vals.len() != 1 {
            return None;
        }
        let mut u_fields: Vec<ShaderField> = Vec::new();
        let mut u_offset = 0u32;
        let ok = self.flatten_shader_type(&u_ty, "", true, &mut u_fields, &mut u_offset);
        let u_size = if !ok || u_fields.is_empty() {
            0u32
        } else {
            u_offset.div_ceil(16) * 16
        };
        let frame = out.emit(
            form::Op::Frame {
                bytes: u64::from(u_size).max(8),
            },
            vec![form::Type::Address],
        )[0];
        let zero32 = out.int(form::Bits::B32, 0);
        for off in (0..u_size).step_by(4) {
            let addr = out.moved(frame, u64::from(off));
            out.emit(
                form::Op::Store {
                    ty: form::Type::Int(form::Bits::B32),
                    address: addr,
                    value: zero32,
                },
                Vec::new(),
            );
        }
        let expected_scalars: usize = u_fields.iter().map(|f| f.ty.scalar_count()).sum();
        if ok && u_vals.len() == expected_scalars {
            Self::store_shader_fields(out, frame, 0, &u_fields, &u_vals);
        }
        let ulen = out.int(form::Bits::B32, i128::from(u_size));
        self.call_runtime(
            out,
            Runtime::WindowDraw,
            vec![pipe_vals[0], mesh_vals[0], frame, ulen],
            Vec::new(),
        );
        Some((gives.clone(), Vec::new()))
    }

    fn texture_rgb_ptr_and_dims(
        &mut self,
        out: &mut Out<'a>,
        val_ty: &Ty,
        val_scalars: &[form::Value],
    ) -> Option<(form::Value, u32, u32, u64)> {
        let (h, w) = match val_ty {
            Ty::Matrix(elem, dims)
                if dims.len() == 3
                    && dims[0] > 0
                    && dims[1] > 0
                    && dims[2] == 3
                    && elem.len() == 1
                    && matches!(elem[0], Ty::Float(Float::F32)) =>
            {
                (dims[0], dims[1])
            }
            _ => return None,
        };
        let total_floats = h.checked_mul(w)?.checked_mul(3)?;
        let byte_len = total_floats.checked_mul(4)?;
        let ptr = if self.is_boxed_array(val_ty) && val_scalars.len() == 1 {
            val_scalars[0]
        } else if val_scalars.len() == total_floats as usize {
            let frame = out.emit(
                form::Op::Frame {
                    bytes: byte_len.max(8),
                },
                vec![form::Type::Address],
            )[0];
            for (i, &val) in val_scalars.iter().enumerate() {
                let addr = out.moved(frame, (i as u64) * 4);
                let ty = out.types[val.0];
                out.emit(
                    form::Op::Store {
                        ty,
                        address: addr,
                        value: val,
                    },
                    Vec::new(),
                );
            }
            frame
        } else {
            return None;
        };
        Some((ptr, w as u32, h as u32, byte_len))
    }

    /// Lowers `std.gpu.window_upload_texture[h: Pos, w: Pos](pixels: [h, w, 3]f32) -> u64`.
    pub(super) fn gpu_window_upload_texture_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 1 {
            return None;
        }
        let (val_ty, val_scalars) = self.expr(out, &call.args[0].value, env);
        let (ptr, w, h, byte_len) = self.texture_rgb_ptr_and_dims(out, &val_ty, &val_scalars)?;
        let w_v = out.int(form::Bits::B32, i128::from(w));
        let h_v = out.int(form::Bits::B32, i128::from(h));
        let blen = out.int(form::Bits::B64, i128::from(byte_len));
        let tex_id = self.call_runtime(
            out,
            Runtime::WindowUploadTexture,
            vec![ptr, w_v, h_v, blen],
            vec![form::Type::Int(form::Bits::B64)],
        )[0];
        Some((gives.clone(), vec![tex_id]))
    }

    /// Lowers `std.gpu.window_update_texture[h: Pos, w: Pos](tex_id: u64, pixels: [h, w, 3]f32)`.
    pub(super) fn gpu_window_update_texture_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 2 {
            return None;
        }
        let (_, id_vals) = self.expr(out, &call.args[0].value, env);
        if id_vals.len() != 1 {
            return None;
        }
        let (val_ty, val_scalars) = self.expr(out, &call.args[1].value, env);
        let (ptr, w, h, byte_len) = self.texture_rgb_ptr_and_dims(out, &val_ty, &val_scalars)?;
        let w_v = out.int(form::Bits::B32, i128::from(w));
        let h_v = out.int(form::Bits::B32, i128::from(h));
        let blen = out.int(form::Bits::B64, i128::from(byte_len));
        self.call_runtime(
            out,
            Runtime::WindowUpdateTexture,
            vec![id_vals[0], ptr, w_v, h_v, blen],
            Vec::new(),
        );
        Some((gives.clone(), Vec::new()))
    }

    /// Lowers `std.gpu.window_blit_buffer_to_texture[h: Pos, w: Pos](tex_id: u64, buf: Buffer[[h, w, 3]f32]) -> bool`.
    pub(super) fn gpu_window_blit_buffer_to_texture_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 2 {
            return None;
        }
        let (_, id_vals) = self.expr(out, &call.args[0].value, env);
        if id_vals.len() != 1 {
            return None;
        }
        let (buf_ty, raw_buf_vals) = self.expr(out, &call.args[1].value, env);
        let Ty::Struct(_, ref t_args) = buf_ty else {
            return None;
        };
        let inner_ty = t_args.first()?.clone();
        let buf_vals = self.open(out, &buf_ty, &raw_buf_vals);
        if buf_vals.is_empty() {
            return None;
        }
        let buf_handle = buf_vals[0];
        let buf_host_vals = &buf_vals[1..];
        let (host_ptr, w, h, byte_len) =
            self.texture_rgb_ptr_and_dims(out, &inner_ty, buf_host_vals)?;
        let w_v = out.int(form::Bits::B32, i128::from(w));
        let h_v = out.int(form::Bits::B32, i128::from(h));
        let blen = out.int(form::Bits::B64, i128::from(byte_len));
        let ok = self.call_runtime(
            out,
            Runtime::WindowBlitBufferToTexture,
            vec![id_vals[0], buf_handle, host_ptr, w_v, h_v, blen],
            vec![form::Type::Int(form::Bits::B8)],
        )[0];
        Some((gives.clone(), vec![ok]))
    }

    /// Lowers `std.gpu.blit_buffer_to_texture[h: Pos, w: Pos](tex: mut Texture[h, w], buf: Buffer[[h, w, 3]f32])`
    /// directly to `Runtime::WindowBlitBufferToTexture` (native Metal/Vulkan
    /// compute blit), falling back cleanly to updating `tex.pixels` when running
    /// headless, in `gpu.offscreen`, or under `gpu.cpu()`.
    pub(super) fn gpu_blit_buffer_to_texture_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 2 {
            return None;
        }
        let given_back = call.args[0].given_back;
        let (tex_at_opt, tex_ty, raw_tex_vals) = if given_back {
            let (ty, vals) = self.expr(out, &call.args[0].value, env);
            (None, ty, vals)
        } else {
            let Expr::Name { name: tex_name, .. } = &call.args[0].value else {
                return None;
            };
            let tex_at = out.find(tex_name)?;
            let ty = out.names()[tex_at].ty.clone();
            let vals = out.read(tex_at);
            (Some(tex_at), ty, vals)
        };
        let tex_vals = self.open(out, &tex_ty, &raw_tex_vals);
        if tex_vals.len() < 2 {
            return None;
        }
        let tex_id = tex_vals[0];
        let old_tex_pixels = &tex_vals[1..];

        let (buf_ty, raw_buf_vals) = self.expr(out, &call.args[1].value, env);
        let Ty::Struct(_, ref t_args) = buf_ty else {
            return None;
        };
        let inner_ty = t_args.first()?.clone();
        let buf_vals = self.open(out, &buf_ty, &raw_buf_vals);
        if buf_vals.is_empty() {
            return None;
        }
        let buf_handle = buf_vals[0];
        let buf_host_vals = &buf_vals[1..];
        let (host_ptr, w, h, byte_len) =
            self.texture_rgb_ptr_and_dims(out, &inner_ty, buf_host_vals)?;
        let w_v = out.int(form::Bits::B32, i128::from(w));
        let h_v = out.int(form::Bits::B32, i128::from(h));
        let blen = out.int(form::Bits::B64, i128::from(byte_len));
        let handled = self.call_runtime(
            out,
            Runtime::WindowBlitBufferToTexture,
            vec![tex_id, buf_handle, host_ptr, w_v, h_v, blen],
            vec![form::Type::Int(form::Bits::B8)],
        )[0];

        let native_blk = out.new_block();
        let fallback_blk = out.new_block();
        let done_blk = out.new_block();
        let done_params: Vec<form::Value> = old_tex_pixels
            .iter()
            .map(|&v| out.fresh(out.types[v.0]))
            .collect();
        out.blocks[done_blk].params = done_params.clone();
        out.switch_to(handled, vec![fallback_blk, native_blk]);

        out.current = native_blk;
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: done_blk,
            args: old_tex_pixels.to_vec(),
        });

        out.current = fallback_blk;
        let downloaded =
            self.download_gpu_values(out, buf_handle, &inner_ty, buf_host_vals, false, false);
        let fallback_vals =
            if downloaded.len() == 1 && out.types[downloaded[0].0] == form::Type::Address {
                let fresh = out.emit(
                    form::Op::System {
                        call: form::System::Allocate,
                        args: vec![blen],
                    },
                    vec![form::Type::Address],
                )[0];
                // Copy in 32-bit chunks (each RGB pixel channel is `f32`) so
                // escape analysis does not alias `fresh` with `downloaded[0]`
                // through 64-bit word loads/stores in `Runtime::Copy`.
                let copy_head = out.new_block();
                let copy_body = out.new_block();
                let copy_done = out.new_block();
                let off = out.fresh(form::Type::Int(form::Bits::B64));
                out.blocks[copy_head].params = vec![off];
                let zero = out.int(form::Bits::B64, 0);
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: copy_head,
                    args: vec![zero],
                });

                out.current = copy_head;
                let more = out.compare(form::Compare::LessU, off, blen);
                out.switch_to(more, vec![copy_done, copy_body]);

                out.current = copy_body;
                let src_at = out.binary(form::Binary::Add, downloaded[0], off);
                let dst_at = out.binary(form::Binary::Add, fresh, off);
                let word = out.emit(
                    form::Op::Load {
                        ty: form::Type::Int(form::Bits::B32),
                        address: src_at,
                    },
                    vec![form::Type::Int(form::Bits::B32)],
                )[0];
                out.emit(
                    form::Op::Store {
                        ty: form::Type::Int(form::Bits::B32),
                        address: dst_at,
                        value: word,
                    },
                    Vec::new(),
                );
                let four = out.int(form::Bits::B64, 4);
                let next_off = out.binary(form::Binary::Add, off, four);
                out.blocks[out.current].end = form::End::Jump(form::Jump {
                    block: copy_head,
                    args: vec![next_off],
                });

                out.current = copy_done;
                vec![fresh]
            } else {
                downloaded
            };
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: done_blk,
            args: fallback_vals,
        });

        out.current = done_blk;
        let mut new_tex_vals = Vec::with_capacity(1 + done_params.len());
        new_tex_vals.push(tex_id);
        new_tex_vals.extend(done_params);
        let closed_tex = self.close(out, &tex_ty, new_tex_vals);
        if given_back {
            Some((gives.clone(), closed_tex))
        } else {
            out.assign(tex_at_opt.expect("checked"), closed_tex);
            Some((gives.clone(), Vec::new()))
        }
    }

    /// Lowers `std.gpu.window_draw_texture(tex_id, min, max, extra)`:
    /// - When `extra` is `()`, calls `Runtime::WindowDrawTexture`.
    /// - When `extra` is `(pixels: Slice[Vec4], idx: Nat, color: Vec4)`,
    ///   writes `color` into `pixels[idx]` in place (bounds-checked) for
    ///   zero-alloc software `gpu.offscreen` rendering.
    pub(super) fn gpu_window_draw_texture_call(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        gives: &Ty,
        env: &[Ty],
    ) -> Option<(Ty, Vec<form::Value>)> {
        if call.args.len() != 4 {
            return None;
        }
        let extra_ty = self.typed.type_of(&call.args[3].value, env);
        if extra_ty != Ty::Nothing {
            let (_, extra_vals) = self.expr(out, &call.args[3].value, env);
            if extra_vals.len() != 7 {
                return None;
            }
            let ptr = extra_vals[0];
            let len = extra_vals[1];
            let idx_raw = extra_vals[2];
            let idx = match out.types[idx_raw.0] {
                form::Type::Int(form::Bits::B64) => idx_raw,
                form::Type::Int(_) => out.emit(
                    form::Op::Widen {
                        signed: false,
                        value: idx_raw,
                    },
                    vec![form::Type::Int(form::Bits::B64)],
                )[0],
                _ => return None,
            };
            let in_bounds = out.emit(
                form::Op::Compare {
                    op: form::Compare::LessU,
                    a: idx,
                    b: len,
                    secret: false,
                },
                vec![form::Type::Int(form::Bits::B8)],
            )[0];
            let store_blk = out.new_block();
            let done_blk = out.new_block();
            out.switch_to(in_bounds, vec![done_blk, store_blk]);

            out.current = store_blk;
            let sixteen = out.int(form::Bits::B64, 16);
            let byte_off = out.emit(
                form::Op::Binary {
                    op: form::Binary::Mul,
                    a: idx,
                    b: sixteen,
                    secret: false,
                },
                vec![form::Type::Int(form::Bits::B64)],
            )[0];
            let elem_addr = out.emit(
                form::Op::Binary {
                    op: form::Binary::Add,
                    a: ptr,
                    b: byte_off,
                    secret: false,
                },
                vec![form::Type::Address],
            )[0];
            let f32_ty = form::Type::Float(form::FloatBits::F32);
            for (c, &val) in extra_vals[3..7].iter().enumerate() {
                let addr = if c == 0 {
                    elem_addr
                } else {
                    out.moved(elem_addr, (c as u64) * 4)
                };
                out.emit(
                    form::Op::Store {
                        ty: f32_ty,
                        address: addr,
                        value: val,
                    },
                    Vec::new(),
                );
            }
            jump_to(out, done_blk, Vec::new());
            out.current = done_blk;
            return Some((gives.clone(), Vec::new()));
        }

        let (_, id_vals) = self.expr(out, &call.args[0].value, env);
        let (_, min_vals) = self.expr(out, &call.args[1].value, env);
        let (_, max_vals) = self.expr(out, &call.args[2].value, env);
        if id_vals.len() != 1 || min_vals.len() != 2 || max_vals.len() != 2 {
            return None;
        }
        self.call_runtime(
            out,
            Runtime::WindowDrawTexture,
            vec![
                id_vals[0],
                min_vals[0],
                min_vals[1],
                max_vals[0],
                max_vals[1],
            ],
            Vec::new(),
        );
        Some((gives.clone(), Vec::new()))
    }

    fn store_shader_fields(
        out: &mut Out<'a>,
        frame: form::Value,
        base_off: u64,
        fields: &[ShaderField],
        scalars: &[form::Value],
    ) {
        let mut idx = 0usize;
        for field in fields {
            let count = field.ty.scalar_count();
            for c in 0..count {
                if idx >= scalars.len() {
                    return;
                }
                let off = base_off + u64::from(field.offset) + (c as u64) * 4;
                let addr = out.moved(frame, off);
                let val = scalars[idx];
                let ty = out.types[val.0];
                out.emit(
                    form::Op::Store {
                        ty,
                        address: addr,
                        value: val,
                    },
                    Vec::new(),
                );
                idx += 1;
            }
        }
    }
}
