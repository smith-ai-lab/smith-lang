//! The first pass over the scalar form: a call of a small function becomes
//! the function's own instructions.
//!
//! A call is replaced when the function is called from one place only, or
//! when the function is no larger than `BOUND`, or when every function it
//! calls is cold and it is no larger than `COLD_BOUND`, or when it calls
//! nothing and is no larger than `LEAF_BOUND`, and never when the function is
//! cold, is `main`, or belongs to a ring of calls.
//! Nothing measured from a run is used. Functions are taken callees first, so each is already as small
//! as it will be when a call of it is looked at, and a copy of it is never
//! looked at again. The pass is one walk over the program it gives, and
//! gives the same program every time.

use super::{Block, End, Function, Instruction, Jump, Op, Program, System, Value};

/// The most a function may hold, as `size` counts, for a call of it to be
/// replaced when it is called from more than one place.
pub const BOUND: usize = 4;

/// The most a function whose only calls are to cold functions may hold, as
/// `size` counts, for a call of it to be replaced. A cold function is never
/// inlined and is only reached on a slow path, so the hot path holds no call,
/// while the cold call still adds a slow-path branch and argument moves.
pub const COLD_BOUND: usize = 20;

/// The most a function that calls nothing may hold, as `size` counts, for a
/// call of it to be replaced. A copy of it holds no call, so what the later
/// stages make of the copy does not grow with the calls it makes.
pub const LEAF_BOUND: usize = 40;

/// How large a function is: its instructions, and one for how each block
/// ends.
pub fn size(f: &Function) -> usize {
    f.blocks.iter().map(|b| b.instructions.len() + 1).sum()
}

/// The program with every call that the rule replaces replaced, and every
/// function that nothing calls left out. A function with no call that is
/// replaced is the one it was, not a copy.
pub fn inline(program: Program) -> Program {
    inline_with(program, false)
}

/// Like [`inline`], but inlines every non-cold, non-recursive callee regardless
/// of call-site count or size bound. Used when flattening GPU shader/kernel
/// bodies into standalone MSL/SPIR-V functions.
pub fn inline_all_except_cold(program: Program) -> Program {
    inline_with(program, true)
}

fn inline_with(program: Program, inline_all: bool) -> Program {
    let (order, in_ring) = callees_first(&program);
    let cold: Vec<bool> = program.functions.iter().map(|f| f.cold).collect();
    let mut pinned = vec![false; program.functions.len()];
    for (idx, func) in program.functions.iter().enumerate() {
        if func.name == "<gemm_f32_rows>"
            || func.name == "<gemm_f64_rows>"
            || func.name == "<parallel_for>"
        {
            pinned[idx] = true;
        }
        for b in &func.blocks {
            for i in &b.instructions {
                if let Op::System {
                    call: System::ParallelFor { worker, runner },
                    ..
                } = i.op
                {
                    pinned[worker] = true;
                    pinned[runner] = true;
                }
            }
        }
    }
    let mut sites = vec![0usize; program.functions.len()];
    for &f in &order {
        for callee in calls(&program.functions[f]) {
            sites[callee] += 1;
        }
    }
    let (data, main) = (program.data, program.main);
    let mut pending: Vec<Option<Function>> = program.functions.into_iter().map(Some).collect();
    let mut done: Vec<Option<Function>> = pending.iter().map(|_| None).collect();
    let mut replaced = vec![false; pending.len()];
    let mut min_size = vec![0usize; pending.len()];
    // Decide which functions are replaced, callees first. A single-site
    // function is always replaced and stays in `pending` until its caller is
    // built; a multi-site function is only materialized here when its lower
    // bound is small enough that it might fit `LEAF_BOUND`.
    for &f in &order {
        let func = pending[f].as_ref().unwrap();
        min_size[f] = min_inlined_size(func, &replaced, &min_size);
        if func.cold || in_ring[f] || f == main || pinned[f] {
            continue;
        }
        if sites[f] == 1 {
            replaced[f] = true;
        } else if sites[f] > 1 && (inline_all || min_size[f] <= LEAF_BOUND) {
            let mut inliner = Inliner {
                pending: &mut pending,
                done: &done,
                sites: &sites,
                replaced: &replaced,
            };
            let materialized = inliner.materialize(f);
            replaced[f] = inline_all || is_small(&materialized, &cold);
            done[f] = Some(materialized);
        }
    }
    // Materialize what `main` still calls, in one top-down walk per kept
    // function so a chain of single-site callees is shifted once.
    let mut kept = vec![false; done.len()];
    kept[main] = true;
    let mut stack = vec![main];
    while let Some(f) = stack.pop() {
        if done[f].is_none() {
            let mut inliner = Inliner {
                pending: &mut pending,
                done: &done,
                sites: &sites,
                replaced: &replaced,
            };
            done[f] = Some(inliner.materialize(f));
        }
        for callee in calls(done[f].as_ref().unwrap()) {
            if !kept[callee] {
                kept[callee] = true;
                stack.push(callee);
            }
        }
    }
    let mut place = vec![0usize; kept.len()];
    let mut count = 0;
    for (f, keep) in kept.iter().enumerate() {
        place[f] = count;
        count += usize::from(*keep);
    }
    let functions = (done.into_iter().enumerate())
        .filter(|(f, _)| kept[*f])
        .map(|(_, f)| {
            let mut f = f.unwrap();
            for block in &mut f.blocks {
                for i in &mut block.instructions {
                    match &mut i.op {
                        Op::Call { function, .. } => *function = place[*function],
                        Op::System {
                            call: System::ParallelFor { worker, runner },
                            ..
                        } => {
                            *worker = place[*worker];
                            *runner = place[*runner];
                        }
                        _ => {}
                    }
                }
            }
            f
        })
        .collect();
    Program {
        data,
        functions,
        main: place[main],
    }
}

/// The functions `main` reaches, each after the functions it calls (when not
/// in the same ring), and which functions belong to a ring of calls.
fn callees_first(program: &Program) -> (Vec<usize>, Vec<bool>) {
    let n = program.functions.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut order = Vec::new();
    let mut in_ring = vec![false; n];
    let mut next = 0;
    let root = program.main;
    index[root] = next;
    low[root] = next;
    next += 1;
    stack.push(root);
    on_stack[root] = true;
    let mut work = vec![(root, 0usize, calls(&program.functions[root]))];
    while let Some((f, at, callees)) = work.last_mut() {
        if let Some(&g) = callees.get(*at) {
            *at += 1;
            if index[g] == usize::MAX {
                index[g] = next;
                low[g] = next;
                next += 1;
                stack.push(g);
                on_stack[g] = true;
                let inner = calls(&program.functions[g]);
                work.push((g, 0, inner));
            } else if on_stack[g] {
                low[*f] = low[*f].min(index[g]);
            }
        } else {
            let f = *f;
            let self_call = callees.contains(&f);
            work.pop();
            if let Some((parent, _, _)) = work.last() {
                low[*parent] = low[*parent].min(low[f]);
            }
            if low[f] == index[f] {
                let mut group = Vec::new();
                loop {
                    let g = stack.pop().unwrap();
                    on_stack[g] = false;
                    group.push(g);
                    if g == f {
                        break;
                    }
                }
                let ring = group.len() > 1 || self_call;
                for g in group {
                    in_ring[g] = ring;
                    order.push(g);
                }
            }
        }
    }
    (order, in_ring)
}

/// Whether a call of the function is replaced when it is called from more
/// than one place.
fn is_small(f: &Function, cold: &[bool]) -> bool {
    let size = size(f);
    let callees = calls(f);
    size <= BOUND
        || (size <= LEAF_BOUND && callees.is_empty())
        || (size <= COLD_BOUND && callees.iter().all(|&c| cold[c]))
}

/// A lower bound on `size(f)` after every replaced call in `f` is inlined.
/// Replacing a call removes the call instruction, adds a continuation block
/// end, and inserts the callee's blocks; `chained` may truncate a landing
/// block from `Resume` onward, never the block itself.
fn min_inlined_size(f: &Function, replaced: &[bool], min_size: &[usize]) -> usize {
    let mut total = 0usize;
    for b in &f.blocks {
        total += 1;
        for i in &b.instructions {
            if matches!(
                i.op,
                Op::System {
                    call: System::Resume,
                    ..
                }
            ) {
                break;
            }
            if let Op::Call { function, .. } = i.op
                && replaced[function]
            {
                total = total.saturating_add(min_size[function]);
                continue;
            }
            total += 1;
        }
    }
    total
}

/// The function of each call in the function, in order.
pub(super) fn calls(f: &Function) -> Vec<usize> {
    let mut out = Vec::new();
    for b in &f.blocks {
        for i in &b.instructions {
            match i.op {
                Op::Call { function, .. } => out.push(function),
                Op::System {
                    call: System::ParallelFor { worker, runner },
                    ..
                } => {
                    out.push(worker);
                    out.push(runner);
                }
                _ => {}
            }
        }
    }
    out
}

struct Inliner<'a> {
    pending: &'a mut [Option<Function>],
    done: &'a [Option<Function>],
    sites: &'a [usize],
    replaced: &'a [bool],
}

impl Inliner<'_> {
    /// The function with each call that the rule replaces replaced by the
    /// callee's blocks, expanding single-site callees top-down directly into
    /// this function so each block is placed and renamed once.
    fn materialize(&mut self, f: usize) -> Function {
        let func = self.pending[f].take().unwrap();
        if !(func.blocks.iter().flat_map(|b| &b.instructions))
            .any(|i| matches!(&i.op, Op::Call { function, .. } if self.replaced[*function]))
        {
            return func;
        }
        let Function {
            mut types,
            results,
            blocks: old,
            cold,
            name,
        } = func;
        let mut blocks: Vec<Block> = Vec::new();
        self.emit(old, 0, None, &mut blocks, &mut types);
        Function {
            types,
            results,
            blocks,
            cold,
            name,
        }
    }

    /// Emits `old` into `blocks` and `types`, shifting its values by `base`.
    /// When `returns` is `Some`, `old` is an inlined callee: its `Return` ends
    /// become jumps to the continuation block, recorded in `returns` to be
    /// patched once the continuation block's index is known.
    fn emit(
        &mut self,
        old: Vec<Block>,
        base: usize,
        mut returns: Option<&mut Vec<usize>>,
        blocks: &mut Vec<Block>,
        types: &mut Vec<super::Type>,
    ) {
        let rename = |v: Value| Value(v.0 + base);
        let mut first = Vec::with_capacity(old.len());
        let mut original_ends = Vec::with_capacity(old.len());
        let mut later: Vec<(usize, usize, usize)> = Vec::new();
        for block in old {
            let Block {
                mut params,
                instructions,
                mut end,
            } = block;
            if returns.is_some() {
                crate::work::moved(params.len() + instructions.len() + 1);
            }
            if base != 0 {
                params.iter_mut().for_each(|v| *v = rename(*v));
            }
            let mut at = blocks.len();
            first.push(at);
            blocks.push(Block {
                params,
                instructions: Vec::new(),
                end: End::Return(Vec::new()),
            });
            // The block of this function that is the landing of the call that
            // ends this block's instructions, when the call has one: the first
            // jump of the choice on `Unwinding` that follows the call.
            let outer = outer_landing(&instructions, &end);
            for (index, instruction) in instructions.into_iter().enumerate() {
                let Instruction {
                    results: mut call_results,
                    mut op,
                    at: place,
                } = instruction;
                if base != 0 {
                    call_results.iter_mut().for_each(|v| *v = rename(*v));
                    op.rename(&rename);
                }
                let (function, args) = match op {
                    Op::Call { function, args } if self.replaced[function] => (function, args),
                    op => {
                        blocks[at].instructions.push(Instruction {
                            results: call_results,
                            op,
                            at: place,
                        });
                        continue;
                    }
                };
                // The blocks of the callee for this call: emitted directly from
                // `pending` when this is the only call of it, and copied from
                // its already-materialized `done` body when it is not.
                let callee_base = types.len();
                let entry = blocks.len();
                blocks[at].end = End::Jump(Jump { block: entry, args });
                let mut callee_returns = Vec::new();
                if self.sites[function] == 1 {
                    let callee = self.pending[function].take().unwrap();
                    types.extend(callee.types);
                    self.emit(
                        callee.blocks,
                        callee_base,
                        Some(&mut callee_returns),
                        blocks,
                        types,
                    );
                } else {
                    let callee = self.done[function].as_ref().unwrap();
                    types.extend_from_slice(&callee.types);
                    let callee_rename = |v: Value| Value(v.0 + callee_base);
                    let after = entry + callee.blocks.len();
                    for mut cb in callee.blocks.clone() {
                        crate::work::moved(cb.params.len() + cb.instructions.len() + 1);
                        cb.params.iter_mut().for_each(|v| *v = callee_rename(*v));
                        for i in &mut cb.instructions {
                            i.results.iter_mut().for_each(|v| *v = callee_rename(*v));
                            i.op.rename(&callee_rename);
                        }
                        cb.end = match cb.end {
                            End::Return(mut values) => {
                                values.iter_mut().for_each(|v| *v = callee_rename(*v));
                                End::Jump(Jump {
                                    block: after,
                                    args: values,
                                })
                            }
                            mut end => {
                                if let End::Switch { on, .. } = &mut end {
                                    *on = callee_rename(*on);
                                }
                                for j in super::graph::jumps_mut(&mut end) {
                                    j.block += entry;
                                    j.args.iter_mut().for_each(|v| *v = callee_rename(*v));
                                }
                                end
                            }
                        };
                        blocks.push(cb);
                    }
                }
                let after = blocks.len();
                for ret in callee_returns {
                    if let End::Jump(j) = &mut blocks[ret].end {
                        j.block = after;
                    }
                }
                at = after;
                blocks.push(Block {
                    params: call_results,
                    instructions: Vec::new(),
                    end: End::Return(Vec::new()),
                });
                if let Some((landing, _, args)) =
                    outer.as_ref().filter(|(_, call, _)| *call == index)
                {
                    let args: Vec<Value> = if base != 0 {
                        args.iter().map(|&v| rename(v)).collect()
                    } else {
                        args.clone()
                    };
                    chained(
                        blocks,
                        types,
                        entry..after,
                        (*landing, &args),
                        place,
                        &mut later,
                    );
                }
            }
            if base != 0 {
                match &mut end {
                    End::Return(values) => values.iter_mut().for_each(|v| *v = rename(*v)),
                    End::Jump(j) => j.args.iter_mut().for_each(|v| *v = rename(*v)),
                    End::Switch { on, jumps } => {
                        *on = rename(*on);
                        for j in jumps {
                            j.args.iter_mut().for_each(|v| *v = rename(*v));
                        }
                    }
                }
            }
            match (&mut returns, end) {
                (Some(ret_blocks), End::Return(values)) => {
                    blocks[at].end = End::Jump(Jump {
                        block: 0,
                        args: values,
                    });
                    ret_blocks.push(at);
                }
                (_, end) => {
                    blocks[at].end = end;
                    original_ends.push(at);
                }
            }
        }
        for (block, jump, to) in later {
            match &mut blocks[block].end {
                End::Jump(j) => j.block = first[to],
                End::Switch { jumps, .. } => jumps[jump].block = first[to],
                End::Return(_) => {}
            }
        }
        for at in original_ends {
            let to = |j: &mut Jump| j.block = first[j.block];
            match &mut blocks[at].end {
                End::Jump(j) => to(j),
                End::Switch { jumps, .. } => jumps.iter_mut().for_each(to),
                End::Return(_) => {}
            }
        }
    }
}

/// The instruction with each value it reads given by `rename`.
pub(super) fn renamed(op: &Op, rename: &impl Fn(Value) -> Value) -> Op {
    let mut op = op.clone();
    op.rename(rename);
    op
}

/// The block that is the landing of the call that is the last of the
/// instructions, which the choice on `Unwinding` in `end` goes to first.
fn outer_landing(instructions: &[Instruction], end: &End) -> Option<(usize, usize, Vec<Value>)> {
    let unwinding = instructions.iter().position(|i| {
        matches!(
            i.op,
            Op::System {
                call: System::Unwinding,
                ..
            }
        )
    })?;
    let call = unwinding.checked_sub(1)?;
    if !matches!(instructions[call].op, Op::Call { .. }) {
        return None;
    }
    match end {
        End::Switch { jumps, .. } => jumps.first().map(|j| (j.block, call, j.args.clone())),
        _ => None,
    }
}

/// Makes the blocks that a call was replaced by end what the call's own
/// function owned, and then what the function that holds them owns across the
/// call, as a failure that went up through the call did: each landing among
/// them goes on to `landing` where it went on up from the function, and each
/// call among them that has no landing is given a choice on `Unwinding` whose
/// first jump is `landing`. The landing is a block of the function, which is
/// placed later, and `later` is told of the jumps to it.
fn chained(
    blocks: &mut Vec<Block>,
    types: &mut Vec<super::Type>,
    copy: std::ops::Range<usize>,
    (landing, landing_args): (usize, &[Value]),
    place: super::Place,
    later: &mut Vec<(usize, usize, usize)>,
) {
    // The blocks that the landings of the copy are made of: a call in one of them
    // is a failure inside a landing, which ends the program, and is left as it is.
    let mut in_landing = vec![false; copy.len()];
    let mut stack: Vec<usize> = Vec::new();
    for b in copy.clone() {
        let has_unwinding = blocks[b].instructions.iter().any(|i| {
            matches!(
                i.op,
                Op::System {
                    call: System::Unwinding,
                    ..
                }
            )
        });
        if let (true, End::Switch { jumps, .. }) = (has_unwinding, &blocks[b].end) {
            stack.push(jumps[0].block);
        }
    }
    while let Some(b) = stack.pop() {
        if copy.contains(&b) && !in_landing[b - copy.start] {
            in_landing[b - copy.start] = true;
            stack.extend(super::graph::jumps(&blocks[b].end).iter().map(|j| j.block));
        }
    }
    for b in copy.clone() {
        if in_landing[b - copy.start] {
            if let Some(r) = blocks[b].instructions.iter().position(|i| {
                matches!(
                    i.op,
                    Op::System {
                        call: System::Resume,
                        ..
                    }
                )
            }) {
                blocks[b].instructions.truncate(r);
                blocks[b].end = End::Jump(Jump {
                    block: 0,
                    args: landing_args.to_vec(),
                });
                later.push((b, 0, landing));
            }
            continue;
        }
        let mut b = b;
        // A call, or an instruction that the system may refuse, whose next instruction is
        // not `Unwinding` has no landing.
        while let Some(c) = (0..blocks[b].instructions.len()).find(|&c| {
            may_fail(&blocks[b].instructions[c].op)
                && !matches!(
                    blocks[b].instructions.get(c + 1).map(|i| &i.op),
                    Some(Op::System {
                        call: System::Unwinding,
                        ..
                    })
                )
        }) {
            let rest = blocks[b].instructions.split_off(c + 1);
            let end = std::mem::replace(&mut blocks[b].end, End::Return(Vec::new()));
            let int = super::Type::Int(super::Bits::B64);
            let mut fresh = |ty: super::Type| {
                types.push(ty);
                Value(types.len() - 1)
            };
            let (asked, none, equal) = (
                fresh(int),
                fresh(int),
                fresh(super::Type::Int(super::Bits::B8)),
            );
            let (call, constant, compare) = (
                Op::System {
                    call: System::Unwinding,
                    args: Vec::new(),
                },
                Op::Constant(super::Constant::Int(0)),
                Op::Compare {
                    op: super::Compare::Equal,
                    a: asked,
                    b: none,
                    secret: false,
                },
            );
            for (results, op) in [(asked, call), (none, constant), (equal, compare)] {
                blocks[b].instructions.push(Instruction {
                    results: vec![results],
                    op,
                    at: place,
                });
            }
            let next = blocks.len();
            blocks.push(Block {
                params: Vec::new(),
                instructions: rest,
                end,
            });
            blocks[b].end = End::Switch {
                on: equal,
                jumps: vec![
                    Jump {
                        block: 0,
                        args: landing_args.to_vec(),
                    },
                    Jump {
                        block: next,
                        args: Vec::new(),
                    },
                ],
            };
            later.push((b, 0, landing));
            b = next;
        }
    }
}

/// Whether a failure may start at the instruction: a call, whose callee may
/// fail, or a request for memory, a write, or a failure itself.
fn may_fail(op: &Op) -> bool {
    matches!(
        op,
        Op::Call { .. }
            | Op::System {
                call: System::Allocate | System::OwnedAlloc | System::Write(_) | System::Fail,
                ..
            }
    )
}
