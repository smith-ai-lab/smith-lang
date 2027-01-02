//! Lowers `loop` expressions (over a range, over a value via `Iterate`, and
//! open-ended) and `break`.

use super::*;

/// The names of what a `loop` over a value keeps of a `return` in its block,
/// which no name written in a program can be.
const KEPT_RAN: &str = "return@ran";
const KEPT_VALUE: &str = "return@kept";

impl<'a> Lowering<'a> {
    /// `.go` or `.stop`, of the prelude's `Flow`.
    pub(super) fn flow(&self, out: &mut Out<'a>, stop: bool) -> form::Value {
        let defs = self.typed.defs;
        let name = if stop { "stop" } else { "go" };
        let case = defs.case_of(defs.flow, name).expect("a case");
        out.constant(form::Constant::Int(case as u64), BYTE)
    }

    /// Where the block of a `loop` over a value keeps what a `return` in it
    /// gives, if it has one.
    pub(super) fn kept_of(&self, out: &Out<'a>, l: &Loop) -> Option<Kept> {
        has_return(&l.body).then(|| Kept {
            frame: out.at,
            ran: out.find(KEPT_RAN).expect("kept"),
            value: out.find(KEPT_VALUE).expect("kept"),
        })
    }

    /// Lowers `break`, either jumping directly to the exit of a direct-exit
    /// `loop` over a value, answering `.stop` from a general `Iterate` block,
    /// or recording an exit from the current `round`.
    pub(super) fn break_expr(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
    ) -> (Ty, Vec<form::Value>) {
        let from_depth = out.loops.last().expect("checked").temp_depth;
        let from_gpu_depth = out.loops.last().expect("checked").gpu_scope_depth;
        self.drop_active_temps(out, from_depth);
        self.free_active_gpu_handles(out, from_gpu_depth);
        self.drop_at(out, Site::Leave(addr(expr)));
        if let Some(idx) = out.loops.last().expect("checked").direct_each {
            let limits = out.direct_each[idx].limits.clone();
            let names = self.names_now(out, &limits);
            let block = out.current;
            out.direct_each[idx].breaks.push(Leaving {
                block,
                args: Vec::new(),
                names,
            });
            out.current = out.new_block();
            out.dead.push(out.current);
            return (Ty::Nothing, Vec::new());
        }
        if out.loops.last().expect("checked").body {
            let stop = self.flow(out, true);
            self.leave(out, vec![stop]);
            return (Ty::Nothing, Vec::new());
        }
        let round = out.loops.last().expect("checked");
        let values = round
            .carried
            .iter()
            .flat_map(|&(f, at)| out.frames[f][at].values.clone())
            .collect();
        let from = out.current;
        out.loops
            .last_mut()
            .expect("checked")
            .leaving
            .push((from, values));
        // What follows a `break` is reached by nothing.
        out.current = out.new_block();
        out.dead.push(out.current);
        (Ty::Nothing, Vec::new())
    }

    /// The bindings in `out.frames` that `body` (or an active lambda, handler,
    /// or scheduler) may assign, and therefore must be carried as loop header
    /// parameters.
    fn carried_of(&mut self, out: &mut Out<'a>, body: &'a [Stmt]) -> Vec<(usize, usize)> {
        // A name is a `mut` of the frame it is written in, so a name that
        // the body assigns is of this frame, and one that a lambda assigns
        // is of the frame the lambda is written in. A lambda written outside
        // the `loop` may be called inside it, so what the lambdas in any
        // frame assign is carried too.
        let names_of = |body: &'a [Stmt]| -> Vec<&'a str> {
            statements(body)
                .into_iter()
                .flat_map(|stmt| match stmt {
                    Stmt::Define { name, .. } | Stmt::Assign { name, .. } => vec![name.as_str()],
                    Stmt::Destructure { pattern, .. } => {
                        pattern_names(pattern).into_iter().map(|(n, _)| n).collect()
                    }
                    Stmt::Expr(_) => Vec::new(),
                })
                .collect()
        };
        let mut assigned: Vec<(usize, &str)> = (names_of(body).into_iter())
            .map(|name| (out.at, name))
            .collect();
        for bound in out.frames.iter().flatten() {
            match &bound.func {
                Some(Func::Lambda(lambda, frame, _)) => {
                    assigned.extend(names_of(&lambda.body).into_iter().map(|n| (*frame, n)));
                }
                // The block of a `loop` over a value assigns what it keeps of
                // a `return`, and the names it assigns itself, which a loop
                // in the block that is being lowered does not carry for it,
                // as the block is not called in itself.
                Some(Func::Each(each, frame, _)) => {
                    let lowering = out.returns.iter().any(|r| r.of == Some(addr(*each)))
                        || out
                            .direct_each
                            .iter()
                            .any(|d| d.loop_addr == addr(*each) && d.in_body);
                    if !lowering {
                        assigned.extend(names_of(&each.body).into_iter().map(|n| (*frame, n)));
                    }
                    if has_return(&each.body)
                        && !out.direct_each.iter().any(|d| d.loop_addr == addr(*each))
                    {
                        assigned.push((*frame, KEPT_RAN));
                        assigned.push((*frame, KEPT_VALUE));
                    }
                }
                _ => {}
            }
        }
        // What the functions of the handlers in force assign, which a call of
        // an operation inside the `loop` runs.
        for handler in &out.handlers {
            for func in &handler.operations {
                if let Func::Lambda(lambda, frame, _) = func {
                    assigned.extend(names_of(&lambda.body).into_iter().map(|n| (*frame, n)));
                }
            }
        }
        // The state of a scheduler is given and taken by every wait and every
        // call of an operation, which the body may make, so it is carried too.
        let mut kept: Vec<(usize, String)> = (self.scheduler_state(out).into_iter())
            .map(|slot| (slot.frame, slot.name))
            .collect();
        // Handler state (including synthetic region bindings) is given back by
        // calls under that handler inside the loop, even when not written in
        // the handler's source body.
        for handler in &out.handlers {
            if let Some(def) = &handler.def {
                for (i, (orig, names)) in def.frames.iter().enumerate() {
                    let frame = handler.frames.get(i).copied().unwrap_or(*orig);
                    for c in names.iter().filter(|c| c.assigned) {
                        kept.push((frame, c.name.clone()));
                    }
                }
            }
        }
        let mut carried = Vec::new();
        for (f, frame) in out.frames.iter().enumerate() {
            for (at, bound) in frame.iter().enumerate() {
                if !bound.values.is_empty()
                    && (assigned.contains(&(f, bound.name.as_str()))
                        || kept.iter().any(|(kf, kn)| *kf == f && *kn == bound.name))
                {
                    carried.push((f, at));
                }
            }
        }
        carried
    }

    /// Lowers a `loop`. Each round is the block `head`, which takes the
    /// number it is on, when the `loop` runs over a range, and the values
    /// of the names the body assigns, and goes to the next round, or leaves
    /// when the range is used up. A `break` leaves too, and the blocks that
    /// leave meet in one, which gives the names their values after the
    /// `loop`. For the `loop` of a `for`, `keep` is where the array is built
    /// and the type of its element: the counter runs from 0 to the size, and
    /// what the block gives on each round is written to the element at the
    /// counter.
    pub(super) fn round(&mut self, out: &mut Out<'a>, l: &'a Loop, keep: Option<Keep>, env: &[Ty]) {
        let carried = self.carried_of(out, &l.body);
        let mut assigned_names: std::collections::HashSet<String> = carried
            .iter()
            .map(|&(f, at)| out.frames[f][at].name.clone())
            .collect();
        for stmt in statements(&l.body) {
            match stmt {
                Stmt::Define { name, .. } | Stmt::Assign { name, .. } => {
                    assigned_names.insert(name.clone());
                }
                Stmt::Destructure { pattern, .. } => {
                    for (n, _) in pattern_names(pattern) {
                        assigned_names.insert(n.to_string());
                    }
                }
                Stmt::Expr(_) => {}
            }
        }
        // Hoist CPU downloads of immutable/outer resident GPU handles that are
        // read on CPU inside the loop body so each is downloaded once before
        // entering the loop instead of on every iteration.
        if !self.in_gpu_kernel && !out.gpu_handles.is_empty() {
            let mut candidates: Vec<String> = out
                .gpu_handles
                .keys()
                .filter(|n| {
                    !out.gpu_downloaded.contains_key(n.as_str())
                        && !assigned_names.contains(n.as_str())
                })
                .cloned()
                .collect();
            candidates.sort();
            for name in candidates {
                let mut g = 0usize;
                let mut c = 0usize;
                self.count_gpu_vs_cpu_uses_in_stmts(&name, &l.body, env, false, &mut g, &mut c);
                if c > 0
                    && let Some(&handle) = out.gpu_handles.get(&name)
                    && let Some(bound_at) = out.find(&name)
                {
                    let ty = out.names()[bound_at].ty.clone();
                    let vals = out.read(bound_at);
                    let is_f16 = out.gpu_f16_handles.contains(&name);
                    let materialized =
                        self.download_gpu_values(out, handle, &ty, &vals, false, is_f16);
                    out.gpu_downloaded.insert(name, materialized);
                }
            }
        }
        // Identify assigned `mut` variables (whether SSA-valued or homed) that
        // already hold a GPU-resident handle and are exclusively updated via
        // top-level GPU-resident assignments in a non-exiting counted loop
        // (e.g. Newton-Schulz in `muon.step`), threading `(handle: u64, owns: u8)`
        // as loop params.
        let mut gpu_carried: Vec<(String, form::Value)> = Vec::new();
        if keep.is_none()
            && self.in_device > 0
            && self.in_gpu_run == 0
            && self.in_f16_device == 0
            && !self.in_gpu_kernel
            && !self.in_comptime
            && !can_stop(&l.body)
        {
            let mut seen = std::collections::HashSet::new();
            let frame_len = out.frames[out.at].len();
            for at in 0..frame_len {
                let name = out.frames[out.at][at].name.clone();
                if assigned_names.contains(name.as_str())
                    && out.find(&name) == Some(at)
                    && seen.insert(name.clone())
                    && let Some(&h_init) = out.gpu_handles.get(&name)
                    && !out.gpu_f16_handles.contains(&name)
                    && !out.loop_gpu_carried.contains_key(&name)
                    && self.loop_can_carry_gpu_mut(&name, l, env)
                {
                    gpu_carried.push((name, h_init));
                }
            }
        }
        // Defensive guard: any variable assigned in this loop that holds a
        // GPU handle but is NOT carried as a loop GPU param must be
        // materialized to CPU and evicted from `gpu_handles` before entering
        // the loop so the loop body never reads a stale handle.
        if keep.is_none() && !self.in_gpu_kernel && !out.gpu_handles.is_empty() {
            let gpu_carried_set: std::collections::HashSet<&str> =
                gpu_carried.iter().map(|(n, _)| n.as_str()).collect();
            let mut to_evict: Vec<String> = out
                .gpu_handles
                .keys()
                .filter(|n| {
                    assigned_names.contains(n.as_str()) && !gpu_carried_set.contains(n.as_str())
                })
                .cloned()
                .collect();
            to_evict.sort();
            for name in to_evict {
                if let Some(&handle) = out.gpu_handles.get(&name)
                    && let Some(bound_at) = out.find(&name)
                {
                    let ty = out.names()[bound_at].ty.clone();
                    let vals = out.read(bound_at);
                    let is_f16 = out.gpu_f16_handles.contains(&name);
                    let byte_offset = out.gpu_offsets.get(&name).copied().unwrap_or(0);
                    let materialized = self.download_gpu_values_at_offset(
                        out,
                        handle,
                        byte_offset,
                        &ty,
                        &vals,
                        false,
                        is_f16,
                    );
                    out.assign(bound_at, materialized);
                }
                out.gpu_handles.remove(name.as_str());
                out.gpu_offsets.remove(name.as_str());
                out.gpu_f16_handles.remove(name.as_str());
                out.gpu_handle_owners.remove(name.as_str());
                out.gpu_downloaded.remove(name.as_str());
            }
        }
        let held = |out: &Out<'a>| -> Vec<form::Value> {
            (carried.iter())
                .flat_map(|&(f, at)| out.frames[f][at].values.clone())
                .collect()
        };
        let range = match (&l.range, keep) {
            (Some(r), Some((home, ..))) => {
                let t = Int::between(0, i128::from(home.size)).expect("a size");
                let from = vec![out.int(bits_of(t), 0)];
                let to = vec![out.int(bits_of(t), i128::from(home.size))];
                Some((r.name.as_str(), t, from, to))
            }
            (Some(r), None) => {
                // The counter has the type the ends are taken as, which is
                // that of the first end as it is widened.
                let (Ty::Int(t), from) = self.expr(out, &r.from, env) else {
                    unreachable!("checked")
                };
                let to = self.expr(out, &r.to, env).1;
                Some((r.name.as_str(), t, from, to))
            }
            (None, _) => None,
        };
        let mut start = held(out);
        for &(_, h_init) in &gpu_carried {
            start.push(h_init);
            start.push(out.int(form::Bits::B8, 0));
        }
        let mut types: Vec<form::Type> = start.iter().map(|v| out.types[v.0]).collect();
        let counter_types: Vec<form::Type> = match &range {
            Some((_, t, ..)) if t.wide() => {
                vec![
                    form::Type::Int(form::Bits::B64),
                    form::Type::Int(form::Bits::B64),
                ]
            }
            Some((_, t, ..)) => vec![form::Type::Int(bits_of(*t))],
            None => Vec::new(),
        };
        let counter_len = counter_types.len();
        types.splice(0..0, counter_types);
        let head = out.new_block();
        let params: Vec<form::Value> = types.iter().map(|t| out.fresh(*t)).collect();
        out.blocks[head].params = params.clone();
        let mut args = start;
        if let Some((.., from, _)) = &range {
            args.splice(0..0, from.iter().copied());
        }
        let before = out.current;
        out.blocks[before].end = form::End::Jump(form::Jump { block: head, args });
        out.current = head;
        let mut at_param = counter_len;
        let is_unbounded = l.range.is_none()
            && l.over.is_none()
            && l.decreases.is_none()
            && keep.is_none()
            && !self.in_comptime
            && !self.in_gpu_kernel;
        let mut unbounded_param_names = if is_unbounded {
            Vec::with_capacity(params.len())
        } else {
            Vec::new()
        };
        for &(f, at) in &carried {
            let size = out.frames[f][at].values.len();
            if is_unbounded {
                let name = out.frames[f][at].name.clone();
                for _ in 0..size {
                    unbounded_param_names.push(Some(name.clone()));
                }
            }
            out.frames[f][at].values = params[at_param..at_param + size].to_vec();
            at_param += size;
        }
        let saved_loop_gpu = if !gpu_carried.is_empty() {
            let s_lgc = out.loop_gpu_carried.clone();
            let s_gh = out.gpu_handles.clone();
            let s_gd = out.gpu_downloaded.clone();
            for (name, _) in &gpu_carried {
                let h_cur = params[at_param];
                let owns_cur = params[at_param + 1];
                at_param += 2;
                if is_unbounded {
                    unbounded_param_names.push(Some(name.clone()));
                    unbounded_param_names.push(Some(name.clone()));
                }
                out.gpu_handles.insert(name.clone(), h_cur);
                out.gpu_downloaded.remove(name.as_str());
                out.loop_gpu_carried.insert(name.clone(), (h_cur, owns_cur));
            }
            Some((s_lgc, s_gh, s_gd))
        } else {
            None
        };
        if is_unbounded {
            self.current_unbounded_loops
                .push(form::handler::UnboundedLoop {
                    header: head,
                    pos: l.pos,
                    param_names: unbounded_param_names,
                });
        }
        let mut round = Round {
            carried: carried.clone(),
            leaving: Vec::new(),
            body: false,
            direct_each: None,
            temp_depth: out.temp_drops.len(),
            gpu_scope_depth: out.gpu_handle_scopes.len(),
        };
        let names = out.names().len();
        let saved_fused_scalars = if keep.is_some() && !out.fused_producers.is_empty() {
            Some(out.fused_scalars.clone())
        } else {
            None
        };
        if let Some((name, t, _, to)) = &range {
            // A number below the end is on this round, and the rest leave.
            let signed = t.signed();
            let below = if t.wide() {
                self.wide_less(out, (signed, signed), &params[..2], to)
            } else {
                out.compare(
                    if signed {
                        form::Compare::LessS
                    } else {
                        form::Compare::LessU
                    },
                    params[0],
                    to[0],
                )
            };
            let [leave, inside] = out.switch(below, 2)[..] else {
                unreachable!("two cases")
            };
            // What the loop's owner did not hand on, and another path did, is
            // dropped where the range ends.
            out.current = leave;
            self.drop_at(out, Site::Done(addr(l)));
            let mut leave_vals = held(out);
            for (name, _) in &gpu_carried {
                let (h, o) = out.loop_gpu_carried[name];
                leave_vals.push(h);
                leave_vals.push(o);
            }
            round.leaving.push((out.current, leave_vals));
            out.current = inside;
            match keep {
                // Each index of a `for` is below its size.
                Some((.., indices)) => {
                    self.define_indices(out, indices, (params[0], *t));
                    if saved_fused_scalars.is_some() {
                        self.eval_fused_producers_at_indices(out, &l.body, indices);
                    }
                }
                None => {
                    if *name != "_" {
                        out.define(name, Ty::Int(*t), params[..counter_len].to_vec());
                    }
                }
            }
        }
        out.loops.push(round);
        let gives = self.block(out, &l.body, env);
        if let Some(prev) = saved_fused_scalars {
            out.fused_scalars = prev;
        }
        if let Some((home, element, _)) = keep {
            self.keep_round(out, l, (home, element), params[0], gives, env);
        }
        let round = out.loops.pop().expect("pushed");
        out.names_mut().truncate(names);
        let mut args = held(out);
        for (name, _) in &gpu_carried {
            let (h, o) = out.loop_gpu_carried[name];
            args.push(h);
            args.push(o);
        }
        if let Some((s_lgc, s_gh, s_gd)) = saved_loop_gpu {
            out.loop_gpu_carried = s_lgc;
            out.gpu_handles = s_gh;
            out.gpu_downloaded = s_gd;
        }
        if let Some((_, t, ..)) = &range {
            if t.wide() {
                let one = out.int(form::Bits::B64, 1);
                let low = out.binary(form::Binary::Add, params[0], one);
                let carried = out.compare(form::Compare::LessU, low, params[0]);
                let carry = out.resize(false, carried, form::Bits::B64);
                let high = out.binary(form::Binary::Add, params[1], carry);
                args.splice(0..0, [low, high]);
            } else {
                let one = out.int(bits_of(*t), 1);
                args.insert(0, out.binary(form::Binary::Add, params[0], one));
            }
        }
        let last = out.current;
        out.blocks[last].end = form::End::Jump(form::Jump { block: head, args });
        let after: Vec<form::Type> = types[counter_len..].to_vec();
        let joined = out.join(&after, round.leaving);
        let mut at_param = 0;
        for (f, at) in carried {
            let size = out.frames[f][at].values.len();
            out.frames[f][at].values = joined[at_param..at_param + size].to_vec();
            at_param += size;
        }
        for (name, _) in gpu_carried {
            let h_final = joined[at_param];
            let owns_final = joined[at_param + 1];
            at_param += 2;
            let zero64 = out.int(form::Bits::B64, 0);
            let to_free = out.choose(owns_final, h_final, zero64);
            if let Some(scope) = out.gpu_handle_scopes.last_mut() {
                scope.push(to_free);
            }
            out.gpu_handles.insert(name.clone(), h_final);
            out.gpu_handle_owners.insert(name.clone(), to_free);
            out.gpu_downloaded.remove(name.as_str());
        }
    }

    /// Lowers `loop x in take xs`: one comparison and one load per round, with
    /// no call and no bounds check. Each round owns its element; `break`,
    /// `return`, and cancellation drop or close the remaining elements
    /// (`i + 1 .. len`) via `out.take_rest`.
    pub(super) fn take_loop(&mut self, out: &mut Out<'a>, l: &'a Loop, o: &'a Over, env: &[Ty]) {
        let (Ty::List(of), list_values) = self.expr(out, &o.value, env) else {
            unreachable!("checked")
        };
        let elem_ty = of[0].clone();
        let ptr = list_values[0];
        let len = list_values[1];
        let room = list_values[2];
        let scalars = self.scalars(&elem_ty);
        let (places, stride) = form::element(&scalars);
        let places: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
        let carried = self.carried_of(out, &l.body);
        let held = |out: &Out<'a>| -> Vec<form::Value> {
            (carried.iter())
                .flat_map(|&(f, at)| out.frames[f][at].values.clone())
                .collect()
        };
        let start = held(out);
        let word = form::Type::Int(form::Bits::B64);
        let mut types: Vec<form::Type> = Vec::with_capacity(1 + start.len());
        types.push(word);
        types.extend(start.iter().map(|v| out.types[v.0]));
        let head = out.new_block();
        let params: Vec<form::Value> = types.iter().map(|t| out.fresh(*t)).collect();
        out.blocks[head].params = params.clone();
        let zero = out.int(form::Bits::B64, 0);
        let mut args = Vec::with_capacity(1 + start.len());
        args.push(zero);
        args.extend(start);
        let before = out.current;
        out.blocks[before].end = form::End::Jump(form::Jump { block: head, args });
        out.current = head;
        let mut at_param = 1;
        for &(f, at) in &carried {
            let size = out.frames[f][at].values.len();
            out.frames[f][at].values = params[at_param..at_param + size].to_vec();
            at_param += size;
        }
        let mut round = Round {
            carried: carried.clone(),
            leaving: Vec::new(),
            body: false,
            direct_each: None,
            temp_depth: out.temp_drops.len(),
            gpu_scope_depth: out.gpu_handle_scopes.len(),
        };
        let names = out.names().len();
        let i = params[0];
        let below = out.compare(form::Compare::LessU, i, len);
        let [leave, inside] = out.switch(below, 2)[..] else {
            unreachable!("two cases")
        };
        out.current = leave;
        self.free_list_buffer(out, ptr, room, stride);
        self.drop_at(out, Site::Done(addr(l)));
        round.leaving.push((out.current, held(out)));
        out.current = inside;
        let elem_values = if places.is_empty() {
            Vec::new()
        } else {
            let stride_val = out.int(form::Bits::B64, i128::from(stride));
            let offset = out.binary(form::Binary::Mul, i, stride_val);
            let at = out.binary(form::Binary::Add, ptr, offset);
            self.load(out, at, &places)
        };
        let key = super::ownership::discard_slot(&o.name, o.pos, false);
        out.define(&key, elem_ty.clone(), elem_values);
        out.take_rest.push(TakeRest {
            name: rest_name(l),
            elem: elem_ty,
            ptr,
            len,
            room,
            index: i,
            stride,
        });
        out.loops.push(round);
        let _ = self.block(out, &l.body, env);
        self.drop_at(out, Site::Round(addr(l)));
        out.take_rest.pop();
        let round = out.loops.pop().expect("pushed");
        out.names_mut().truncate(names);
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, i, one);
        let mut args = held(out);
        args.insert(0, next);
        let last = out.current;
        out.blocks[last].end = form::End::Jump(form::Jump { block: head, args });
        let after: Vec<form::Type> = types[1..].to_vec();
        let joined = out.join(&after, round.leaving);
        let mut at_param = 0;
        for (f, at) in carried {
            let size = out.frames[f][at].values.len();
            out.frames[f][at].values = joined[at_param..at_param + size].to_vec();
            at_param += size;
        }
    }

    /// Lowers a `loop` over a value: the `each` of its `Iterate`, in place,
    /// given the block of the loop as the function it calls on each
    /// element. A `return` in the block is kept, and the function gives it
    /// once `each` is over.
    pub(super) fn each_loop(&mut self, out: &mut Out<'a>, l: &'a Loop, o: &'a Over, env: &[Ty]) {
        let exits = out.exits;
        self.each_loop_blocks(out, l, o, env);
        // A task that was asked to end in the block leaves the function once the
        // loop has stopped.
        if out.exits > exits {
            self.cancel_exit(out);
        }
    }

    fn each_loop_blocks(&mut self, out: &mut Out<'a>, l: &'a Loop, o: &'a Over, env: &[Ty]) {
        let typed = self.typed;
        let defs = typed.defs;
        let instance = typed.each_of(o, env).expect("checked");
        let view = defs.view(instance.template);
        let params: Vec<(String, Ty)> = (view.params.iter())
            .map(|(n, t)| (n.clone(), t.subst(&instance.args)))
            .collect();
        let flow = Ty::Enum(defs.flow, vec![Ty::Nothing, Ty::Nothing]);
        let direct = !self.may_suspend(&l.body)
            && direct_each_body(&view.f.body, &params[1].0, &self.typed.drops);
        let outer = out.names().len();
        if !direct && has_return(&l.body) {
            let gives = match out.returns.last().expect("checked") {
                Returns {
                    kept: Some(kept), ..
                } => out.frames[kept.frame][kept.value].ty.clone(),
                returns => returns.gives.clone(),
            };
            let ran = self.truth(out, false);
            out.define(KEPT_RAN, Ty::Enum(defs.boolean, Vec::new()), vec![ran]);
            let zeros = self
                .scalars(&gives)
                .into_iter()
                .map(|t| out.zero(t))
                .collect();
            out.define(KEPT_VALUE, gives, zeros);
        }
        let mut walked_values = self.passed(out, &o.value, &params[0].1, env);
        let mut snapshot_scope = false;
        if let Ty::List(of) = &params[0].1
            && matches!(self.typed.type_of(&o.value, env), Ty::List(_))
            && self.place_mutated_in(out, &o.value, &l.body)
            && let Some(snap) = self.snapshot_list_buffer(out, &of[0], &walked_values)
        {
            walked_values = snap.walked;
            out.temp_drops
                .push(vec![(snap.drop_ty, snap.drop_values, None)]);
            snapshot_scope = true;
        }
        let walked = Bound {
            name: params[0].0.clone(),
            ty: params[0].1.clone(),
            values: walked_values,
            func: None,
            home: None,
            comptime: None,
        };
        let body = Bound {
            name: params[1].0.clone(),
            ty: params[1].1.clone(),
            values: Vec::new(),
            func: Some(Func::Each(l, out.at, env.to_vec())),
            home: None,
            comptime: None,
        };
        // A value that the loop is made over where it is written is a name of
        // the block around the loop, until it is dropped there.
        let hidden = (self.typed.drops.held.contains(&addr(l)))
            .then(|| (walked.ty.clone(), walked.values.clone()));
        let limits: Vec<usize> = out.frames.iter().map(Vec::len).collect();
        if direct {
            let return_target = out.returns.len() - 1;
            out.direct_each.push(DirectEach {
                loop_addr: addr(l),
                limits: limits.clone(),
                breaks: Vec::new(),
                return_target,
                in_body: false,
                temp_depth: out.temp_drops.len(),
                gpu_scope_depth: out.gpu_handle_scopes.len(),
            });
        }
        out.frames.push(vec![walked, body]);
        let caller = std::mem::replace(&mut out.at, out.frames.len() - 1);
        let written = out.written;
        if !of_prelude(view.f.pos) {
            out.written = form::names::intern(&self.name_of(&instance));
        }
        let code = Code::Stmts(&view.f.body);
        let result = self.leaving(out, code, &instance.args, (&flow, false), limits);
        out.written = written;
        out.frames.pop();
        out.at = caller;
        let done = self.typed.drops.at.contains_key(&Site::Done(addr(l)));
        if direct {
            // A direct-exit loop never reads the `Flow` that `each` gives, so a
            // constant that was only built to give it is not kept.
            if let [value] = &result[..] {
                let value = *value;
                let last = out.blocks[out.current].instructions.last();
                let built = last
                    .is_some_and(|i| i.results == [value] && matches!(i.op, form::Op::Constant(_)));
                if built && value.0 + 1 == out.types.len() {
                    out.blocks[out.current].instructions.pop();
                    out.types.pop();
                }
            }
            let direct_each = out.direct_each.pop().expect("pushed");
            let reached = !out.dead.contains(&out.current);
            if done && reached {
                self.drop_at(out, Site::Done(addr(l)));
            }
            let mut ends = direct_each.breaks;
            if !ends.is_empty() {
                if reached {
                    ends.push(Leaving {
                        block: out.current,
                        args: Vec::new(),
                        names: self.names_now(out, &direct_each.limits),
                    });
                }
                self.join_returns(out, &[], ends, &direct_each.limits);
            }
        } else {
            // What a path that leaves the loop by a `break` handed on, and the path
            // that runs it to its end did not, is dropped where `each` is over, which
            // it tells by the `Flow` it gives.
            if let (true, [flow]) = (done, &result[..]) {
                let on = defs.case_of(defs.flow, "go").expect("a case");
                let arms = out.switch(*flow, 2);
                let mut ends = Vec::new();
                for (k, &block) in arms.iter().enumerate() {
                    out.current = block;
                    if k == on {
                        self.drop_at(out, Site::Done(addr(l)));
                    }
                    ends.push((out.current, Vec::new()));
                }
                out.join(&[], ends);
            }
            // A loop reads nothing of the `Flow` that `each` gives, so a constant
            // that was only built to give it is not kept.
            if let ([value], false) = (&result[..], done) {
                let value = *value;
                let last = out.blocks[out.current].instructions.last();
                let built = last
                    .is_some_and(|i| i.results == [value] && matches!(i.op, form::Op::Constant(_)));
                if built && value.0 + 1 == out.types.len() {
                    out.blocks[out.current].instructions.pop();
                    out.types.pop();
                }
            }
            if out.names().len() > outer {
                // The function gives what a `return` in the block kept, when
                // one ran; when this loop is inside another `loop` over a value,
                // it hands the kept value on to the enclosing loop and answers
                // `.stop` to stop it as well.
                let ran = out.names()[outer].values[0];
                let kept = out.names()[outer + 1].values.clone();
                let [no, yes] = out.switch(ran, 2)[..] else {
                    unreachable!("two cases")
                };
                let limits = out.returns.last().expect("checked").limits.clone();
                let from_depth = out.returns.last().map(|r| r.temp_depth).unwrap_or(0);
                let from_gpu_depth = out.returns.last().map(|r| r.gpu_scope_depth).unwrap_or(0);
                out.current = yes;
                self.drop_active_temps(out, from_depth);
                self.free_active_gpu_handles(out, from_gpu_depth);
                let (args, names) = match out.returns.last().and_then(|r| r.kept) {
                    Some(outer_kept) => {
                        let ran = self.truth(out, true);
                        let stop = self.flow(out, true);
                        let saved_ran = std::mem::replace(
                            &mut out.frames[outer_kept.frame][outer_kept.ran].values,
                            vec![ran],
                        );
                        let saved_value = std::mem::replace(
                            &mut out.frames[outer_kept.frame][outer_kept.value].values,
                            kept,
                        );
                        let names = self.names_now(out, &limits);
                        out.frames[outer_kept.frame][outer_kept.ran].values = saved_ran;
                        out.frames[outer_kept.frame][outer_kept.value].values = saved_value;
                        (vec![stop], names)
                    }
                    None => (kept, self.names_now(out, &limits)),
                };
                let block = out.current;
                let returns = out.returns.last_mut().expect("checked");
                returns.ends.push(Leaving { block, args, names });
                out.current = no;
                out.names_mut().truncate(outer);
            }
        }
        if snapshot_scope {
            let temps = out.temp_drops.pop().unwrap_or_default();
            if !out.dead.contains(&out.current) {
                self.drain_temps(out, temps);
            }
        }
        if let Some((ty, values)) = hidden {
            out.define(&held_name(l), ty, values);
        }
    }

    /// Whether `expr` reads from a binding that `body` (or an active lambda,
    /// handler, or scheduler) may assign.
    fn place_mutated_in(&mut self, out: &mut Out<'a>, expr: &'a Expr, body: &'a [Stmt]) -> bool {
        fn root_name(expr: &Expr) -> Option<&str> {
            match expr {
                Expr::Name { name, .. } => Some(name.as_str()),
                Expr::Field { of, .. } | Expr::Index { of, .. } => root_name(of),
                _ => None,
            }
        }
        let Some(root) = root_name(expr) else {
            return false;
        };
        let Some(target) = (0..=out.at).rev().find_map(|f| {
            out.frames[f]
                .iter()
                .rposition(|b| b.name == root)
                .map(|at| (f, at))
        }) else {
            return false;
        };
        self.carried_of(out, body).contains(&target)
    }

    /// Snapshots a `List`'s backing buffer into a fresh `OwnedAlloc` block when
    /// the loop body may mutate the list, so `loop v in ys` iterates the
    /// elements the list began with even if `ys` is reallocated or reassigned.
    fn snapshot_list_buffer(
        &mut self,
        out: &mut Out<'a>,
        elem_ty: &Ty,
        list_values: &[form::Value],
    ) -> Option<ListSnapshot> {
        let scalars = self.scalars(elem_ty);
        let (_, stride) = form::element(&scalars);
        if stride == 0 {
            return None;
        }
        let ptr = list_values[0];
        let len = list_values[1];
        let zero = out.int(form::Bits::B64, 0);
        let none = out.constant(form::Constant::Null, form::Type::Address);
        let is_empty = out.compare(form::Compare::Equal, len, zero);
        let arms = out.switch(is_empty, 2);
        let (copy_block, empty_block) = (arms[0], arms[1]);
        out.current = copy_block;
        let width = out.int(form::Bits::B64, i128::from(stride));
        let bytes = out.binary(form::Binary::Mul, len, width);
        let snap_ptr = out.emit(
            form::Op::System {
                call: form::System::OwnedAlloc,
                args: vec![bytes],
            },
            vec![form::Type::Address, form::Type::Int(form::Bits::B64)],
        )[0];
        let _ = self.call_runtime(out, Runtime::Copy, vec![snap_ptr, ptr, bytes], Vec::new());
        let copy_end = out.current;
        out.current = empty_block;
        let empty_end = out.current;
        let joined = out.join(
            &[
                form::Type::Address,
                form::Type::Int(form::Bits::B64),
                form::Type::Int(form::Bits::B64),
            ],
            vec![
                (copy_end, vec![snap_ptr, bytes, len]),
                (empty_end, vec![none, zero, zero]),
            ],
        );
        let (buf_ptr, buf_bytes, buf_room) = (joined[0], joined[1], joined[2]);
        // Drop as `List[u8]` (stride 1, no owned elements) so `drop_value`
        // frees only the snapshot buffer via `OwnedFree` without touching any
        // owned elements still held by the original list.
        Some(ListSnapshot {
            walked: vec![buf_ptr, len, buf_room],
            drop_ty: Ty::List(vec![Ty::Int(Int::U8)]),
            drop_values: vec![buf_ptr, buf_bytes, buf_bytes],
        })
    }
}

struct ListSnapshot {
    walked: Vec<form::Value>,
    drop_ty: Ty,
    drop_values: Vec<form::Value>,
}

/// Whether `body` of an `Iterate::each(c, param)` propagates `.stop` directly
/// with no local cleanup of its own: every use of `param` is either
/// `match param(arg) { .stop { return .stop } .go { ... } }` or `try param(arg)`
/// with no drops on the `.stop` arm or its `return`, and `body` has no other
/// `return`.
fn direct_each_body(body: &[Stmt], param: &str, drops: &crate::check::ownership::Drops) -> bool {
    fn has_drops(drops: &crate::check::ownership::Drops, site: Site) -> bool {
        drops.at.get(&site).is_some_and(|v| !v.is_empty())
    }
    fn is_param_call<'a>(e: &'a Expr, param: &str) -> Option<&'a Call> {
        let Expr::Call(c) = e else { return None };
        (c.callee == param && c.through.is_none() && c.qualifier.is_none()).then_some(c)
    }
    fn stmts(body: &[Stmt], param: &str, drops: &crate::check::ownership::Drops) -> bool {
        body.iter().all(|s| match s {
            Stmt::Define { value, .. }
            | Stmt::Destructure { value, .. }
            | Stmt::Assign { value, .. }
            | Stmt::Expr(value) => expr(value, param, drops),
        })
    }
    fn expr(e: &Expr, param: &str, drops: &crate::check::ownership::Drops) -> bool {
        match e {
            Expr::Match(m) => {
                // `try param(arg)` desugars to `match Try::split(param(arg)) { .go(v) { v } .stop(s) { return s } }`.
                if matches!(m.form, Form::Try)
                    && let Expr::Call(split) = &m.of
                    && split.args.len() == 1
                    && let Some(call) = is_param_call(&split.args[0].value, param)
                {
                    let stop_arm = m.arms.iter().find(
                        |a| matches!(&a.pattern, Pattern::Case { name, .. } if name == "stop"),
                    );
                    let Some(stop_arm) = stop_arm else {
                        return false;
                    };
                    let [Stmt::Expr(ret @ Expr::Return { .. })] = stop_arm.body.as_slice() else {
                        return false;
                    };
                    if has_drops(drops, Site::Arm(addr(stop_arm)))
                        || has_drops(drops, Site::Leave(addr(ret)))
                    {
                        return false;
                    }
                    return call.args.iter().all(|a| expr(&a.value, param, drops));
                }
                // `match param(arg) { .stop { return .stop } .go { ... } }`.
                if let Some(call) = is_param_call(&m.of, param) {
                    if m.arms.len() != 2 {
                        return false;
                    }
                    let go_arm = m.arms.iter().find(|a| {
                        matches!(&a.pattern, Pattern::Case { name, inner: None, .. } if name == "go")
                    });
                    let stop_arm = m.arms.iter().find(|a| {
                        matches!(&a.pattern, Pattern::Case { name, inner: None, .. } if name == "stop")
                    });
                    let (Some(go_arm), Some(stop_arm)) = (go_arm, stop_arm) else {
                        return false;
                    };
                    let [
                        Stmt::Expr(
                            ret @ Expr::Return {
                                value: Some(val), ..
                            },
                        ),
                    ] = stop_arm.body.as_slice()
                    else {
                        return false;
                    };
                    if !matches!(val.as_ref(), Expr::Case { name, payload: None, .. } if name == "stop")
                    {
                        return false;
                    }
                    if has_drops(drops, Site::Arm(addr(stop_arm)))
                        || has_drops(drops, Site::Leave(addr(ret)))
                    {
                        return false;
                    }
                    return call.args.iter().all(|a| expr(&a.value, param, drops))
                        && stmts(&go_arm.body, param, drops);
                }
                expr(&m.of, param, drops) && m.arms.iter().all(|a| stmts(&a.body, param, drops))
            }
            Expr::Return { .. } => false,
            Expr::Name { name, .. } => name != param,
            Expr::Call(call) => {
                if call.callee == param && call.through.is_none() && call.qualifier.is_none() {
                    return false;
                }
                call.args.iter().all(|a| expr(&a.value, param, drops))
            }
            Expr::Field { of, .. } => expr(of, param, drops),
            Expr::Arith { left, right, .. } => {
                expr(left, param, drops) && expr(right, param, drops)
            }
            Expr::Case { payload, .. } => payload.as_ref().is_none_or(|p| expr(p, param, drops)),
            Expr::Tuple { items, .. } | Expr::List { items, .. } => {
                items.iter().all(|item| expr(item, param, drops))
            }
            Expr::Index { of, index, .. } => expr(of, param, drops) && expr(index, param, drops),
            Expr::Slice { of, from, to, .. } => {
                expr(of, param, drops)
                    && from.as_ref().is_none_or(|f| expr(f, param, drops))
                    && to.as_ref().is_none_or(|t| expr(t, param, drops))
            }
            Expr::Loop(l) => {
                l.over.is_none()
                    && l.range
                        .iter()
                        .flat_map(|r| [&r.from, &r.to])
                        .chain(l.decreases.iter())
                        .all(|e| expr(e, param, drops))
                    && stmts(&l.body, param, drops)
            }
            Expr::For(f) => {
                f.round.over.is_none()
                    && f.round
                        .range
                        .iter()
                        .flat_map(|r| [&r.from, &r.to])
                        .all(|e| expr(e, param, drops))
                    && stmts(&f.round.body, param, drops)
            }
            Expr::Lambda(_) => false,
            Expr::Interp { parts, .. } => parts
                .iter()
                .all(|p| !matches!(p, Part::Expr(e) if !expr(e, param, drops))),
            Expr::Break { .. }
            | Expr::Text { .. }
            | Expr::Number { .. }
            | Expr::Float { .. }
            | Expr::Unbuilt { .. }
            | Expr::Hole { .. } => true,
        }
    }
    stmts(body, param, drops)
}
