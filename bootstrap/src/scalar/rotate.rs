//! Loop rotation: rotates top-tested natural loops into bottom-tested loops
//! guarded by a pre-header check so the hot back-edge is a single conditional
//! branch instead of a conditional branch plus an unconditional jump.
//!
//! For each reducible natural loop (processed innermost-first) whose header
//! ends with a 2-way `Switch` (one edge staying in the loop, one exiting) and
//! has at least one unconditional back-edge `End::Jump(header)`:
//!
//! 1. The header is duplicated into an entry guard (placed at the header's
//!    index, receiving all outside predecessors) and a latch test (receiving all
//!    back-edges from inside the loop).
//! 2. The in-loop target of the header becomes the new loop header. Any values
//!    defined in the original header that are used inside the loop body become
//!    parameters of the new header, and any used outside the loop (dominated by
//!    the exit block) become parameters of the exit block.
//! 3. Subsequent `fold` + `remove` passes fold constant entry guards (e.g.
//!    `0 < 100`) and join single-predecessor guards/latches into the preheader
//!    and loop body, leaving a bottom-tested loop with zero unconditional jumps
//!    on the hot back-edge.

use std::collections::HashMap;

use super::common::dominated;
use super::graph::{self, jumps, jumps_mut};
use super::{Block, End, Function, Instruction, Op, Program, Value};

/// Maximum number of non-constant instructions in a header eligible for
/// duplication during loop rotation.
const MAX_HEADER_NON_CONST: usize = 8;

/// Maximum total instructions (including constants) in a header eligible for
/// duplication during loop rotation.
const MAX_HEADER_INSTS: usize = 16;

/// Rotates eligible top-tested natural loops in every function of `program`.
pub fn rotate(program: Program) -> Program {
    Program {
        data: program.data,
        functions: program
            .functions
            .into_iter()
            .map(|mut f| {
                transform(&mut f);
                f
            })
            .collect(),
        main: program.main,
    }
}

/// Whether `op` may be duplicated when splitting a loop header into an entry
/// guard and a bottom-of-loop test.
///
/// Loop rotation is not speculative (the header executes the exact same number
/// of times with the exact same inputs), so loads and trapping arithmetic are
/// sound to duplicate. `Op::Frame` is never duplicated because two `Frame`
/// instructions allocate distinct stack regions; calls, system calls, and
/// stores are excluded to avoid code bloat.
fn rotatable_op(op: &Op) -> bool {
    !matches!(
        op,
        Op::Frame { .. } | Op::Call { .. } | Op::System { .. } | Op::Store { .. }
    )
}

struct NaturalLoop {
    header: usize,
    body: Vec<usize>,
}

/// Rotates all eligible top-tested natural loops in `f`, innermost-first.
/// Returns `true` if at least one loop was rotated.
pub(super) fn transform(f: &mut Function) -> bool {
    let orig_n = f.blocks.len();
    if orig_n <= 1 {
        return false;
    }

    let order = graph::reverse_postorder(f);
    let mut rpo_pos = vec![usize::MAX; orig_n];
    for (pos, &b) in order.iter().enumerate() {
        rpo_pos[b] = pos;
    }

    let has_backedge = order.iter().any(|&b| {
        jumps(&f.blocks[b].end)
            .iter()
            .any(|j| rpo_pos[j.block] <= rpo_pos[b])
    });
    if !has_backedge {
        return false;
    }

    let children = dominated(f);
    let mut dom_in = vec![0usize; orig_n];
    let mut dom_out = vec![0usize; orig_n];
    let mut dom_depth = vec![0usize; orig_n];
    {
        let mut tick = 0usize;
        let mut stack = vec![(0usize, 0usize)];
        while let Some((b, next)) = stack.last_mut() {
            let b = *b;
            if *next == 0 {
                tick += 1;
                dom_in[b] = tick;
            }
            if let Some(&child) = children[b].get(*next) {
                *next += 1;
                dom_depth[child] = dom_depth[b] + 1;
                stack.push((child, 0));
            } else {
                dom_out[b] = tick;
                stack.pop();
            }
        }
    }
    let dominates_orig = |a: usize, b: usize| {
        dom_in[a] != 0 && dom_in[b] != 0 && dom_in[a] <= dom_in[b] && dom_out[b] <= dom_out[a]
    };

    // Group natural loop back-edges by header (skipping block 0).
    let mut latches: Vec<Vec<usize>> = vec![Vec::new(); orig_n];
    let mut headers: Vec<usize> = Vec::new();
    for &b in &order {
        for j in jumps(&f.blocks[b].end) {
            let h = j.block;
            if h != 0 && dominates_orig(h, b) {
                if latches[h].is_empty() {
                    headers.push(h);
                }
                latches[h].push(b);
            }
        }
    }
    if headers.is_empty() {
        return false;
    }

    // Build deduplicated predecessor lists across all blocks, and reachable
    // predecessor lists for natural loop body discovery.
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); orig_n];
    let mut reach_preds: Vec<Vec<usize>> = vec![Vec::new(); orig_n];
    for (b, block) in f.blocks.iter().enumerate() {
        let reachable = dom_in[b] != 0;
        for j in jumps(&block.end) {
            let to = j.block;
            if preds[to].last() != Some(&b) {
                preds[to].push(b);
            }
            if reachable && reach_preds[to].last() != Some(&b) {
                reach_preds[to].push(b);
            }
        }
    }

    // Discover reducible natural loops.
    let mut loop_stamp = vec![0u32; orig_n];
    let mut stamp = 0u32;
    let mut loops: Vec<NaturalLoop> = Vec::with_capacity(headers.len());
    for h in headers {
        stamp += 1;
        loop_stamp[h] = stamp;
        let mut body = vec![h];
        let mut work = Vec::new();
        for &latch in &latches[h] {
            if loop_stamp[latch] != stamp {
                loop_stamp[latch] = stamp;
                body.push(latch);
                work.push(latch);
            }
        }
        let mut reducible = true;
        while let Some(cur) = work.pop() {
            if !dominates_orig(h, cur) {
                reducible = false;
                break;
            }
            for &p in &reach_preds[cur] {
                if loop_stamp[p] != stamp {
                    loop_stamp[p] = stamp;
                    body.push(p);
                    work.push(p);
                }
            }
        }
        if reducible {
            loops.push(NaturalLoop { header: h, body });
        }
    }
    if loops.is_empty() {
        return false;
    }

    // Sort outermost-first so iterating in reverse visits innermost-first.
    loops.sort_by_key(|l| (dom_depth[l.header], rpo_pos[l.header]));

    // Compute immediate enclosing loop for each loop.
    let mut parent_loop: Vec<Option<usize>> = vec![None; loops.len()];
    let mut header_loop = vec![usize::MAX; orig_n];
    for (idx, l) in loops.iter().enumerate() {
        header_loop[l.header] = idx;
    }
    for (idx, l) in loops.iter().enumerate() {
        stamp += 1;
        for &b in &l.body {
            loop_stamp[b] = stamp;
        }
        for (inner_idx, inner) in loops.iter().enumerate().skip(idx + 1) {
            if loop_stamp[inner.header] == stamp {
                parent_loop[inner_idx] = Some(idx);
            }
        }
    }

    // Build per-value list of blocks that read each original value, once for
    // the whole function so per-loop work stays linear.
    let orig_vals = f.types.len();
    let mut use_blocks: Vec<Vec<usize>> = vec![Vec::new(); orig_vals];
    let mut operands_buf: Vec<Value> = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        if dom_in[b] == 0 {
            continue;
        }
        for inst in &block.instructions {
            inst.op.operands_into(&mut operands_buf);
            for &v in &operands_buf {
                if use_blocks[v.0].last() != Some(&b) {
                    use_blocks[v.0].push(b);
                }
            }
        }
        block.end.operands_into(&mut operands_buf);
        for &v in &operands_buf {
            if use_blocks[v.0].last() != Some(&b) {
                use_blocks[v.0].push(b);
            }
        }
    }

    // Proxy block in `0..orig_n` for dominance queries on newly added blocks:
    // a newly created `H_latch` for loop header `h` is dominated by every
    // original block that dominated `h` (including `b_in` for enclosing loops)
    // and dominates no pre-existing block.
    let mut dom_proxy: Vec<usize> = (0..orig_n).collect();
    let dominates = |a: usize, b: usize, dom_proxy: &[usize]| -> bool {
        a == b || (a < orig_n && dominates_orig(a, dom_proxy[b]))
    };

    let mut rotated = false;
    let mut place_after: Vec<(usize, usize)> = Vec::new();

    // Scratch buffers reused across loops.
    let mut v_h: Vec<Value> = Vec::new();
    let mut in_v_h: HashMap<Value, usize> = HashMap::new();
    let mut body_needed: Vec<bool> = Vec::new();
    let mut exit_needed: Vec<bool> = Vec::new();
    let mut touched_blocks: Vec<usize> = Vec::new();
    let mut touched_stamp: Vec<u32> = vec![0; orig_n];
    let mut t_stamp = 0u32;

    for i in (0..loops.len()).rev() {
        let h = loops[i].header;
        stamp += 1;
        let cur_stamp = stamp;
        for &b in &loops[i].body {
            loop_stamp[b] = cur_stamp;
        }

        // Header must end with a 2-way Switch: one arm inside L (and != h),
        // one arm outside L.
        let (in_idx, out_idx, b_in, e_out) = match &f.blocks[h].end {
            End::Switch { jumps, .. } if jumps.len() == 2 => {
                let b0 = jumps[0].block;
                let b1 = jumps[1].block;
                let in0 = loop_stamp[b0] == cur_stamp && b0 != h;
                let in1 = loop_stamp[b1] == cur_stamp && b1 != h;
                let out0 = loop_stamp[b0] != cur_stamp;
                let out1 = loop_stamp[b1] != cur_stamp;
                if in0 && out1 {
                    (0, 1, b0, b1)
                } else if in1 && out0 {
                    (1, 0, b1, b0)
                } else {
                    continue;
                }
            }
            _ => continue,
        };

        // Only rotate if at least one back-edge is an unconditional Jump(h)
        // that rotation will eliminate.
        let has_uncond_latch = preds[h].iter().any(|&p| {
            loop_stamp[p] == cur_stamp && matches!(&f.blocks[p].end, End::Jump(j) if j.block == h)
        });
        if !has_uncond_latch {
            continue;
        }

        // `b_in` becomes the new loop header; require `h` to be its sole
        // predecessor so we do not merge distinct loop headers.
        if preds[b_in].len() != 1 || preds[b_in][0] != h {
            continue;
        }

        // Header instructions must be small and safe to duplicate.
        let h_insts = &f.blocks[h].instructions;
        if h_insts.len() > MAX_HEADER_INSTS {
            continue;
        }
        let mut non_const = 0usize;
        let mut ok_ops = true;
        for inst in h_insts {
            if !rotatable_op(&inst.op) {
                ok_ops = false;
                break;
            }
            if !matches!(inst.op, Op::Constant(_)) {
                non_const += 1;
            }
        }
        if !ok_ops || non_const > MAX_HEADER_NON_CONST {
            continue;
        }

        // Collect all values defined in `h` (params and instruction results).
        v_h.clear();
        in_v_h.clear();
        for &p in &f.blocks[h].params {
            in_v_h.insert(p, v_h.len());
            v_h.push(p);
        }
        for inst in &f.blocks[h].instructions {
            for &r in &inst.results {
                in_v_h.insert(r, v_h.len());
                v_h.push(r);
            }
        }

        // Classify all uses of `v_h` outside `h`.
        body_needed.clear();
        body_needed.resize(v_h.len(), false);
        exit_needed.clear();
        exit_needed.resize(v_h.len(), false);
        touched_blocks.clear();
        t_stamp += 1;
        let cur_t = t_stamp;
        let mut valid_uses = true;

        'check_uses: for (vi, &v) in v_h.iter().enumerate() {
            if v.0 >= orig_vals {
                continue;
            }
            for &u in &use_blocks[v.0] {
                if u == h {
                    continue;
                }
                if loop_stamp[u] == cur_stamp || dominates(b_in, u, &dom_proxy) {
                    body_needed[vi] = true;
                } else if dominates(e_out, u, &dom_proxy) {
                    exit_needed[vi] = true;
                } else {
                    valid_uses = false;
                    break 'check_uses;
                }
                if touched_stamp[u] != cur_t {
                    touched_stamp[u] = cur_t;
                    touched_blocks.push(u);
                }
            }
        }
        if !valid_uses {
            continue;
        }

        // If any value defined in `h` is used in blocks dominated by `e_out`,
        // every predecessor of `e_out` must be able to supply a value for the
        // new block parameter on `e_out`.
        let any_exit = exit_needed.iter().any(|&x| x);
        if any_exit {
            let mut exit_preds_ok = true;
            let mut body_reaches_exit = false;
            for &p in &preds[e_out] {
                if p == h {
                    continue;
                }
                if dom_in[dom_proxy[p]] == 0 {
                    exit_preds_ok = false;
                    break;
                }
                if loop_stamp[p] == cur_stamp || dominates(b_in, p, &dom_proxy) {
                    body_reaches_exit = true;
                } else if !dominates(e_out, p, &dom_proxy) {
                    exit_preds_ok = false;
                    break;
                }
            }
            if !exit_preds_ok {
                continue;
            }
            if body_reaches_exit {
                for vi in 0..v_h.len() {
                    if exit_needed[vi] {
                        body_needed[vi] = true;
                    }
                }
            }
        }

        // Allocate fresh SSA values for `H_guard`, `b_in` params, and `e_out` params.
        let mut guard_vals: Vec<Value> = Vec::with_capacity(v_h.len());
        for &v in &v_h {
            let nv = Value(f.types.len());
            f.types.push(f.types[v.0]);
            guard_vals.push(nv);
        }
        let map_guard = |v: Value| -> Value { in_v_h.get(&v).map_or(v, |&idx| guard_vals[idx]) };

        let mut body_vals: Vec<(usize, Value)> = Vec::new();
        let mut body_map: Vec<Value> = vec![Value(usize::MAX); v_h.len()];
        for (vi, &v) in v_h.iter().enumerate() {
            if body_needed[vi] {
                let nv = Value(f.types.len());
                f.types.push(f.types[v.0]);
                body_map[vi] = nv;
                body_vals.push((vi, nv));
                f.blocks[b_in].params.push(nv);
            }
        }

        let mut exit_vals: Vec<(usize, Value)> = Vec::new();
        let mut exit_map: Vec<Value> = vec![Value(usize::MAX); v_h.len()];
        for (vi, &v) in v_h.iter().enumerate() {
            if exit_needed[vi] {
                let nv = Value(f.types.len());
                f.types.push(f.types[v.0]);
                exit_map[vi] = nv;
                exit_vals.push((vi, nv));
                f.blocks[e_out].params.push(nv);
            }
        }

        // Build `H_guard` (replaces `f.blocks[h]`) and `H_latch` (appended).
        let orig_h = &f.blocks[h];
        let guard_params: Vec<Value> = orig_h.params.iter().map(|&p| map_guard(p)).collect();
        let guard_insts: Vec<Instruction> = orig_h
            .instructions
            .iter()
            .map(|inst| Instruction {
                op: super::inline::renamed(&inst.op, &map_guard),
                results: inst.results.iter().map(|&r| map_guard(r)).collect(),
                at: inst.at,
            })
            .collect();
        let mut guard_end = orig_h.end.clone();
        graph::rename_end(&mut guard_end, &map_guard);
        if let End::Switch { jumps, .. } = &mut guard_end {
            for &(vi, _) in &body_vals {
                jumps[in_idx].args.push(guard_vals[vi]);
            }
            for &(vi, _) in &exit_vals {
                jumps[out_idx].args.push(guard_vals[vi]);
            }
        }

        let mut latch_block = std::mem::replace(
            &mut f.blocks[h],
            Block {
                params: guard_params,
                instructions: guard_insts,
                end: guard_end,
            },
        );
        if let End::Switch { jumps, .. } = &mut latch_block.end {
            for &(vi, _) in &body_vals {
                jumps[in_idx].args.push(v_h[vi]);
            }
            for &(vi, _) in &exit_vals {
                jumps[out_idx].args.push(v_h[vi]);
            }
        }

        // Track operands of `latch_block` defined outside `h` so enclosing
        // outer loops find `latch_idx` in `use_blocks`.
        let latch_idx = f.blocks.len();
        for inst in &latch_block.instructions {
            inst.op.operands_into(&mut operands_buf);
            for &v in &operands_buf {
                if v.0 < orig_vals
                    && !in_v_h.contains_key(&v)
                    && use_blocks[v.0].last() != Some(&latch_idx)
                {
                    use_blocks[v.0].push(latch_idx);
                }
            }
        }
        latch_block.end.operands_into(&mut operands_buf);
        for &v in &operands_buf {
            if v.0 < orig_vals
                && !in_v_h.contains_key(&v)
                && use_blocks[v.0].last() != Some(&latch_idx)
            {
                use_blocks[v.0].push(latch_idx);
            }
        }

        f.blocks.push(latch_block);
        dom_proxy.push(dom_proxy[h]);
        loop_stamp.push(cur_stamp);
        touched_stamp.push(0);
        preds.push(Vec::new());

        // Partition predecessors of `h`: outside predecessors stay on `H_guard`,
        // back-edge predecessors redirect to `H_latch`.
        let mut outside_preds = Vec::new();
        let mut back_preds = Vec::new();
        for p in std::mem::take(&mut preds[h]) {
            if loop_stamp[p] == cur_stamp {
                for j in jumps_mut(&mut f.blocks[p].end) {
                    if j.block == h {
                        j.block = latch_idx;
                    }
                }
                back_preds.push(p);
            } else {
                outside_preds.push(p);
            }
        }
        let single_jump_latch = back_preds.len() == 1
            && matches!(&f.blocks[back_preds[0]].end, End::Jump(j) if j.block == latch_idx);
        let max_body = loops[i].body.iter().copied().max().unwrap_or(h);
        if !single_jump_latch {
            place_after.push((latch_idx, max_body));
        }

        preds[h] = outside_preds;
        preds[latch_idx] = back_preds;
        preds[b_in].push(latch_idx);
        preds[e_out].push(latch_idx);

        // Add `latch_idx` to this loop and every enclosing outer loop.
        loops[i].body.push(latch_idx);
        let mut cur_parent = parent_loop[i];
        while let Some(outer) = cur_parent {
            loops[outer].body.push(latch_idx);
            cur_parent = parent_loop[outer];
        }

        // Update all other predecessors of `e_out` with arguments for `exit_vals`.
        if !exit_vals.is_empty() {
            for &p in &preds[e_out] {
                if p == h || p == latch_idx {
                    continue;
                }
                let use_body = loop_stamp[p] == cur_stamp || dominates(b_in, p, &dom_proxy);
                for j in jumps_mut(&mut f.blocks[p].end) {
                    if j.block == e_out {
                        for &(vi, ev) in &exit_vals {
                            j.args.push(if use_body { body_map[vi] } else { ev });
                        }
                    }
                }
            }
        }

        // Rename uses of `v_h` in all touched blocks outside `h` and `latch_idx`.
        for &u in &touched_blocks {
            if u == h || u == latch_idx {
                continue;
            }
            let use_body = loop_stamp[u] == cur_stamp || dominates(b_in, u, &dom_proxy);
            let rename_v = |v: Value| -> Value {
                match in_v_h.get(&v) {
                    Some(&vi) => {
                        if use_body {
                            body_map[vi]
                        } else {
                            exit_map[vi]
                        }
                    }
                    None => v,
                }
            };
            for inst in &mut f.blocks[u].instructions {
                inst.op.rename(&rename_v);
            }
            graph::rename_end(&mut f.blocks[u].end, &rename_v);
        }

        rotated = true;
    }

    // Place any surviving multi-latch `H_latch` blocks immediately after the
    // last block of their loop so the last latch falls through to `H_latch`
    // and `H_latch` falls through to `Exit`.
    if !place_after.is_empty() {
        reorder_latches(f, &place_after);
    }

    rotated
}

/// Moves each `(latch_idx, after_block)` immediately after `after_block` in
/// `f.blocks`, keeping block 0 at index 0 and remapping all jump targets.
fn reorder_latches(f: &mut Function, place_after: &[(usize, usize)]) {
    let n = f.blocks.len();
    let mut is_moved = vec![false; n];
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(latch, after) in place_after {
        if latch < n && after < n && !is_moved[latch] {
            is_moved[latch] = true;
            buckets[after].push(latch);
        }
    }
    let mut new_order = Vec::with_capacity(n);
    let mut stack = Vec::new();
    for (b, &moved) in is_moved.iter().enumerate() {
        if !moved {
            stack.push(b);
            while let Some(cur) = stack.pop() {
                new_order.push(cur);
                for &latch in buckets[cur].iter().rev() {
                    stack.push(latch);
                }
            }
        }
    }
    debug_assert_eq!(new_order.len(), n);
    let mut old_to_new = vec![0usize; n];
    for (new_idx, &old_idx) in new_order.iter().enumerate() {
        old_to_new[old_idx] = new_idx;
    }
    let mut old_blocks: Vec<Option<Block>> = f.blocks.drain(..).map(Some).collect();
    f.blocks = new_order
        .into_iter()
        .map(|old_idx| old_blocks[old_idx].take().unwrap())
        .collect();
    for block in &mut f.blocks {
        for j in jumps_mut(&mut block.end) {
            j.block = old_to_new[j.block];
        }
    }
}
