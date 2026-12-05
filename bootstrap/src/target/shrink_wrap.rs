//! Shrink-wrapping: places the frame allocation, link-register save (on arm64),
//! and callee-saved register saves only on the paths that need them, and
//! restores/releases them on every way out of those paths.
//!
//! For each resource `R` (each callee-saved register, the link register, and
//! the stack frame) with a set of blocks `need[b]` that directly require `R`:
//!
//! 1. **Backward (`must_use`, least fixed point):** a block is added when it
//!    has at least one successor and every successor is in `must_use`. Every
//!    path starting from a `must_use` block is guaranteed to reach a `need`
//!    block before returning, so saving `R` on entry to `must_use` never saves
//!    `R` on a path that does not go on to use it.
//! 2. **Forward (`available`, greatest fixed point):** a reachable non-entry
//!    block is kept in the region when every reachable predecessor is in the
//!    region. Because SSA definitions dominate all uses and live-through
//!    blocks, every block where a value in `R` is live is automatically inside
//!    the region, and restores are pushed to the exits of the region rather
//!    than duplicated on interior edges.
//!
//! Callee-saved registers and the link register are solved first, and their
//! active regions are included in `need_frame`, guaranteeing that the frame is
//! always active whenever any register or link register is saved or restored.

use super::alloc::{Allocation, Home};
use crate::scalar::{Function, Op, System as Call, Value};

/// Where a function's frame, link register, and callee-saved registers are
/// active, by block.
pub struct Plan {
    /// Whether the stack frame is active during block `b`.
    pub frame: Vec<bool>,
    /// Whether the link register (`x30` on arm64) is saved during block `b`.
    /// Always all-false on x86-64.
    pub lr: Vec<bool>,
    /// For each saved register `k` (indexing into `allocation.saved`), whether
    /// register `k` is saved during block `b`.
    pub regs: Vec<Vec<bool>>,
    /// Whether any block in the function takes the frame.
    pub uses_frame: bool,
}

impl Plan {
    /// Whether transitioning from block `from` to block `to` requires taking
    /// or releasing the frame, or saving or restoring any register or LR.
    pub fn edge_has_transition(&self, from: usize, to: usize) -> bool {
        self.frame[from] != self.frame[to]
            || self.lr[from] != self.lr[to]
            || self.regs.iter().any(|r| r[from] != r[to])
    }
}

/// Computes the shrink-wrapping plan for `f`.
///
/// `caller_frame_param[v]` is true when value `v` is a block-0 parameter that
/// stays in its caller-frame slot rather than using a local frame slot.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    f: &Function,
    allocation: &Allocation,
    caller_frame_param: &[bool],
    needs_lr: bool,
    through_at: bool,
    unwinding: bool,
    landing_blocks: &[usize],
    is_cold: &impl Fn(&Op) -> bool,
) -> Plan {
    let blocks = f.blocks.len();
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); blocks];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); blocks];
    for (b, block) in f.blocks.iter().enumerate() {
        for s in block.end.successors() {
            if !succs[b].contains(&s) {
                succs[b].push(s);
                preds[s].push(b);
            }
        }
    }

    // Reachability and DFS back-edges from entry block 0.
    let mut reachable = vec![false; blocks];
    let mut on_stack = vec![false; blocks];
    let mut back_edges: Vec<(usize, usize)> = Vec::new();
    let mut dfs: Vec<(usize, usize)> = vec![(0, 0)];
    reachable[0] = true;
    on_stack[0] = true;
    while let Some((b, idx)) = dfs.last_mut() {
        let b = *b;
        if *idx < succs[b].len() {
            let s = succs[b][*idx];
            *idx += 1;
            if !reachable[s] {
                reachable[s] = true;
                on_stack[s] = true;
                dfs.push((s, 0));
            } else if on_stack[s] {
                back_edges.push((b, s));
            }
        } else {
            on_stack[b] = false;
            dfs.pop();
        }
    }

    // Natural loop bodies for each back-edge (tail -> header).
    let mut loops: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut cold_block: Vec<bool> = Vec::new();
    if !back_edges.is_empty() {
        for (tail, header) in back_edges {
            let mut in_loop = vec![false; blocks];
            in_loop[header] = true;
            let mut body = vec![header];
            if !in_loop[tail] {
                in_loop[tail] = true;
                body.push(tail);
                let mut wl = vec![tail];
                while let Some(n) = wl.pop() {
                    for &p in &preds[n] {
                        if reachable[p] && !in_loop[p] {
                            in_loop[p] = true;
                            body.push(p);
                            wl.push(p);
                        }
                    }
                }
            }
            loops.push((header, body));
        }
        // A block that calls a cold function is cold; do not hoist its needs to
        // enclosing loop headers.
        cold_block = f
            .blocks
            .iter()
            .map(|b| b.instructions.iter().any(|i| is_cold(&i.op)))
            .collect();
    }

    let mut is_landing = vec![false; blocks];
    for &b in landing_blocks {
        is_landing[b] = true;
    }

    // Map each preserved register number in `allocation.saved` to its index.
    let saved_count = allocation.saved.len();
    let saved_index = |r: usize| allocation.saved.binary_search(&r).ok();

    let mut need_reg = vec![vec![false; blocks]; saved_count];
    let mut need_lr = vec![false; blocks];
    let mut need_frame = vec![false; blocks];

    let mut operands: Vec<Value> = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        let mut can_unwind_here = (b == 0 && through_at) || (unwinding && is_landing[b]);
        if can_unwind_here {
            need_frame[b] = true;
            if needs_lr {
                need_lr[b] = true;
            }
        }
        for p in &block.params {
            match allocation.homes[p.0] {
                Home::Register(r) => {
                    if let Some(k) = saved_index(r) {
                        need_reg[k][b] = true;
                    }
                }
                Home::Frame(_) if !caller_frame_param[p.0] => {
                    need_frame[b] = true;
                }
                Home::Frame(_) | Home::Held => {}
            }
        }
        for inst in &block.instructions {
            match &inst.op {
                Op::Call { .. } => {
                    need_frame[b] = true;
                    if needs_lr {
                        need_lr[b] = true;
                    }
                    if unwinding {
                        can_unwind_here = true;
                    }
                }
                Op::System { call, .. } => {
                    need_frame[b] = true;
                    if needs_lr && !matches!(call, Call::Unwinding) {
                        need_lr[b] = true;
                    }
                    if unwinding
                        && matches!(
                            call,
                            Call::Allocate | Call::Write(_) | Call::Fail | Call::Resume
                        )
                    {
                        can_unwind_here = true;
                    }
                }
                Op::Frame { .. } => {
                    need_frame[b] = true;
                }
                _ => {}
            }
            for r in &inst.results {
                match allocation.homes[r.0] {
                    Home::Register(reg) => {
                        if let Some(k) = saved_index(reg) {
                            need_reg[k][b] = true;
                        }
                    }
                    Home::Frame(_) if !caller_frame_param[r.0] => {
                        need_frame[b] = true;
                    }
                    Home::Frame(_) | Home::Held => {}
                }
            }
            inst.op.operands_into(&mut operands);
            for v in &operands {
                if matches!(allocation.homes[v.0], Home::Frame(_)) && !caller_frame_param[v.0] {
                    need_frame[b] = true;
                }
            }
        }
        block.end.operands_into(&mut operands);
        for v in &operands {
            if matches!(allocation.homes[v.0], Home::Frame(_)) && !caller_frame_param[v.0] {
                need_frame[b] = true;
            }
        }
        if can_unwind_here {
            for nr in &mut need_reg {
                nr[b] = true;
            }
        }
    }

    // Hoist non-cold loop-body needs to loop headers so saves/restores happen
    // outside hot loops rather than on every iteration.
    let hoist_loops = |need: &mut [bool]| {
        let mut changed = true;
        while changed {
            changed = false;
            for (header, body) in &loops {
                if !need[*header] && body.iter().any(|&b| need[b] && !cold_block[b]) {
                    need[*header] = true;
                    changed = true;
                }
            }
        }
    };

    for nr in &mut need_reg {
        hoist_loops(nr);
    }
    let regs: Vec<Vec<bool>> = need_reg
        .iter()
        .map(|need| solve_region(blocks, &succs, &preds, &reachable, need))
        .collect();

    let lr = if needs_lr {
        hoist_loops(&mut need_lr);
        solve_region(blocks, &succs, &preds, &reachable, &need_lr)
    } else {
        vec![false; blocks]
    };

    // Frame must be active wherever LR or any callee-saved register is active.
    for b in 0..blocks {
        if lr[b] || regs.iter().any(|r| r[b]) {
            need_frame[b] = true;
        }
    }
    hoist_loops(&mut need_frame);
    let frame = solve_region(blocks, &succs, &preds, &reachable, &need_frame);

    let uses_frame = frame.iter().any(|&x| x);
    Plan {
        frame,
        lr,
        regs,
        uses_frame,
    }
}

/// Computes the active region for a single resource in O(B + E) time.
fn solve_region(
    blocks: usize,
    succs: &[Vec<usize>],
    preds: &[Vec<usize>],
    reachable: &[bool],
    need: &[bool],
) -> Vec<bool> {
    if need[0] {
        return (0..blocks).map(|b| reachable[b] || need[b]).collect();
    }
    if !need.iter().any(|&x| x) {
        return vec![false; blocks];
    }
    // 1. Least fixed point backward: `must_use[b]` is true if `need[b]` or
    //    `b` has successors and every successor has `must_use`.
    let mut must_use = need.to_vec();
    let mut unmarked_succs: Vec<usize> = succs.iter().map(Vec::len).collect();
    let mut queue: Vec<usize> = (0..blocks).filter(|&b| must_use[b]).collect();
    while let Some(s) = queue.pop() {
        for &p in &preds[s] {
            if !must_use[p] && !succs[p].is_empty() {
                unmarked_succs[p] -= 1;
                if unmarked_succs[p] == 0 {
                    must_use[p] = true;
                    queue.push(p);
                }
            }
        }
    }

    // 2. Greatest fixed point forward: `avail[b]` is true if `must_use[b]` or
    //    `b != 0` is reachable and every reachable predecessor has `avail`.
    let mut avail: Vec<bool> = (0..blocks)
        .map(|b| {
            if b == 0 {
                must_use[0]
            } else {
                reachable[b] || must_use[b]
            }
        })
        .collect();
    queue.clear();
    if !avail[0] {
        queue.push(0);
    }
    while let Some(p) = queue.pop() {
        for &s in &succs[p] {
            if avail[s] && !must_use[s] {
                avail[s] = false;
                queue.push(s);
            }
        }
    }

    // Unreachable blocks that don't need the resource stay out of the region.
    for b in 0..blocks {
        if !reachable[b] && !must_use[b] {
            avail[b] = false;
        }
    }
    avail
}
