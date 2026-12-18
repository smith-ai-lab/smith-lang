//! Target-side loop unrolling and 16-byte SIMD byte-loop vectorization.
//!
//! Runs per function in machine-code backends (`x86_64` and `arm64`, which
//! support 128-bit vectors) after all target-independent `scalar::passes`
//! (including `lookup`, `ifconvert`, and `rotate`) and before constant
//! rematerialization, constant hoisting, addressing-mode folding, and register
//! allocation.
//!
//! For each innermost, reducible, pure, counted bottom-tested loop:
//!
//! 1. **16-byte SIMD vectorization**: when a single-block counted loop loads
//!    bytes at `base + i` and reduces pure byte-comparison predicates into one
//!    or more integer counters, emits a 16-byte vector loop (`Type::Vector(B8)`)
//!    with a scalar tail loop.
//! 2. **4x scalar unrolling**: when a small single-block counted loop (or a
//!    small 2-block early-exit counted loop) is below a strict instruction
//!    threshold, unrolls the loop body 4x with independent `i + 1`, `i + 2`,
//!    `i + 3` offsets (which fold into displaced indexed loads on x86-64) and a
//!    scalar tail loop.
//!
//! Overflow safety: every vectorized or unrolled loop is guarded by
//! `limit >= K` and `i <= limit - K` (tested as `!(limit <u K)` and
//! `!((limit - K) <u i)`), so `limit - K` never underflows and `i + K` never
//! overflows even when `limit == u64::MAX` or `i >= limit`.

use crate::hash::{Map as HashMap, Set as HashSet};

use super::common::dominated;
use super::graph::{self, jumps, jumps_mut};
use super::{
    Binary, Bits, Block, Compare, Constant, End, FloatBinary, FloatBits, Function, Fused,
    Instruction, Jump, Lane, Op, Place, Program, Relation, System, Type, Value,
};

/// Unroll factor for scalar counted loops.
const UNROLL_FACTOR: u64 = 4;

/// Vector lane count for 128-bit byte loops.
const SIMD_BYTES: u64 = 16;

/// Maximum non-constant body instructions (excluding IV step and loop compare)
/// eligible for 4x scalar unrolling.
const MAX_UNROLL_NON_CONST: usize = 12;

/// Maximum total instructions in a loop eligible for 4x scalar unrolling.
const MAX_UNROLL_INSTS: usize = 20;

/// Maximum non-constant body instructions eligible for 16-byte SIMD
/// vectorization.
const MAX_SIMD_NON_CONST: usize = 20;

/// Maximum block parameters on the loop header.
const MAX_LOOP_PARAMS: usize = 6;

/// Unrolls and/or vectorizes eligible tight counted inner loops in `f`.
/// Returns `Some(transformed)` if at least one loop was transformed, or `None`
/// if `f` was left unchanged.
pub fn unroll(f: &Function) -> Option<Function> {
    unroll_with_allocs(f, &[])
}

/// Unrolls/vectorizes `f` with access to `program` so allocator helpers such as
/// `<stack_take>` are recognized as fresh non-aliasing allocations.
pub fn unroll_in_program(f: &Function, program: &Program) -> Option<Function> {
    let alloc_fns: Vec<usize> = program
        .functions
        .iter()
        .enumerate()
        .filter_map(|(idx, g)| (g.name == "<stack_take>").then_some(idx))
        .collect();
    unroll_with_allocs(f, &alloc_fns)
}

fn unroll_with_allocs(f: &Function, alloc_fns: &[usize]) -> Option<Function> {
    if f.name == "<gemm_f32_rows>" {
        return Some(super::parallel::build_gemm_f32_rows_simd());
    }
    if f.name == "<gemm_f64_rows>" {
        return Some(super::parallel::build_gemm_f64_rows_simd());
    }
    if f.blocks.len() <= 1 {
        return None;
    }
    let order = graph::reverse_postorder(f);
    let mut rpo_pos = vec![usize::MAX; f.blocks.len()];
    for (pos, &b) in order.iter().enumerate() {
        rpo_pos[b] = pos;
    }
    let has_backedge = order.iter().any(|&b| {
        jumps(&f.blocks[b].end)
            .iter()
            .any(|j| rpo_pos[j.block] <= rpo_pos[b])
    });
    if !has_backedge {
        return None;
    }

    let mut out = f.clone();
    if transform(&mut out, alloc_fns) {
        Some(out)
    } else {
        None
    }
}

/// Applies [`unroll`] to every function in `program`.
pub fn unroll_program(program: &Program) -> Program {
    let alloc_fns: Vec<usize> = program
        .functions
        .iter()
        .enumerate()
        .filter_map(|(idx, f)| (f.name == "<stack_take>").then_some(idx))
        .collect();
    Program {
        data: program.data.clone(),
        functions: program
            .functions
            .iter()
            .map(|f| unroll_with_allocs(f, &alloc_fns).unwrap_or_else(|| f.clone()))
            .collect(),
        main: program.main,
    }
}

struct InnerLoop {
    header: usize,
    body: Vec<usize>,
}

/// Finds all innermost reducible natural loops in `f`.
fn find_innermost_loops(f: &Function) -> Vec<InnerLoop> {
    let n = f.blocks.len();
    let order = graph::reverse_postorder(f);
    let children = dominated(f);
    let mut dom_in = vec![0usize; n];
    let mut dom_out = vec![0usize; n];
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
                stack.push((child, 0));
            } else {
                dom_out[b] = tick;
                stack.pop();
            }
        }
    }
    let dominates = |a: usize, b: usize| {
        dom_in[a] != 0 && dom_in[b] != 0 && dom_in[a] <= dom_in[b] && dom_out[b] <= dom_out[a]
    };

    let mut latches: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut headers: Vec<usize> = Vec::new();
    for &b in &order {
        for j in jumps(&f.blocks[b].end) {
            let h = j.block;
            if h != 0 && dominates(h, b) {
                if latches[h].is_empty() {
                    headers.push(h);
                }
                latches[h].push(b);
            }
        }
    }
    if headers.is_empty() {
        return Vec::new();
    }

    let mut reach_preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &b in &order {
        for j in jumps(&f.blocks[b].end) {
            if reach_preds[j.block].last() != Some(&b) {
                reach_preds[j.block].push(b);
            }
        }
    }

    let mut header_set = vec![false; n];
    for &h in &headers {
        header_set[h] = true;
    }

    let mut loop_stamp = vec![0u32; n];
    let mut stamp = 0u32;
    let mut innermost = Vec::new();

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
        let mut contains_inner = false;
        while let Some(cur) = work.pop() {
            if !dominates(h, cur) {
                reducible = false;
                break;
            }
            if cur != h && header_set[cur] {
                contains_inner = true;
            }
            for &p in &reach_preds[cur] {
                if loop_stamp[p] != stamp {
                    loop_stamp[p] = stamp;
                    body.push(p);
                    work.push(p);
                }
            }
        }
        if reducible && !contains_inner {
            innermost.push(InnerLoop { header: h, body });
        }
    }

    innermost
}

/// Function-wide tables built once per `transform` call and maintained
/// incrementally as individual loops are unrolled or vectorized, avoiding
/// per-loop O(|f|) scans and block rotations.
struct UnrollCtx {
    consts: Vec<Option<u64>>,
    defs: Vec<Option<(usize, Option<usize>)>>,
    preds: Vec<Vec<usize>>,
    /// Maps each block `b` to `Some(loop_idx)` if `b` belongs to a candidate
    /// innermost loop (`body.len() <= 2`), or `None` otherwise.
    block_loop: Vec<Option<usize>>,
    /// Distinct values defined in `loops[li].body` that are read outside
    /// `loops[li].body`, in the exact order `find_external_uses` discovers them.
    ext_uses: Vec<Vec<Value>>,
    /// Distinct blocks outside `loops[li].body` that read any value defined in
    /// `loops[li].body`.
    ext_user_blocks: Vec<Vec<usize>>,
    /// Function indices known to return freshly allocated buffers (e.g. `<stack_take>`).
    alloc_fns: Vec<usize>,
}

impl UnrollCtx {
    fn new(f: &Function, loops: &[InnerLoop], alloc_fns: &[usize]) -> Self {
        let n_blocks = f.blocks.len();
        let n_vals = f.types.len();
        let consts = build_const_table(f);
        let defs = build_def_table(f);

        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
        for (b, block) in f.blocks.iter().enumerate() {
            for j in jumps(&block.end) {
                if preds[j.block].last() != Some(&b) {
                    preds[j.block].push(b);
                }
            }
        }

        let mut block_loop: Vec<Option<usize>> = vec![None; n_blocks];
        for (li, l) in loops.iter().enumerate() {
            if l.body.len() <= 2 {
                for &b in &l.body {
                    block_loop[b] = Some(li);
                }
            }
        }

        let mut ext_uses: Vec<Vec<Value>> = vec![Vec::new(); loops.len()];
        let mut ext_user_blocks: Vec<Vec<usize>> = vec![Vec::new(); loops.len()];
        let mut seen_val = vec![false; n_vals];
        let mut last_user_block = vec![usize::MAX; loops.len()];

        for (b, block) in f.blocks.iter().enumerate() {
            let cur_loop = block_loop[b];
            for v in block
                .instructions
                .iter()
                .flat_map(|i| i.op.operands())
                .chain(block.end.operands())
            {
                if let Some((def_b, _)) = defs[v.0]
                    && let Some(li) = block_loop[def_b]
                    && cur_loop != Some(li)
                {
                    if !seen_val[v.0] {
                        seen_val[v.0] = true;
                        ext_uses[li].push(v);
                    }
                    if last_user_block[li] != b {
                        last_user_block[li] = b;
                        ext_user_blocks[li].push(b);
                    }
                }
            }
        }

        Self {
            consts,
            defs,
            preds,
            block_loop,
            ext_uses,
            ext_user_blocks,
            alloc_fns: alloc_fns.to_vec(),
        }
    }

    fn pred_count(&self, f: &Function, target: usize) -> usize {
        self.preds[target]
            .iter()
            .filter(|&&b| jumps(&f.blocks[b].end).iter().any(|j| j.block == target))
            .count()
    }

    fn register_new_blocks(&mut self, f: &Function, old_len: usize, cur_loop: usize) {
        if self.consts.len() < f.types.len() {
            self.consts.resize(f.types.len(), None);
            self.defs.resize(f.types.len(), None);
        }
        if self.preds.len() < f.blocks.len() {
            self.preds.resize(f.blocks.len(), Vec::new());
            self.block_loop.resize(f.blocks.len(), None);
        }
        for b in old_len..f.blocks.len() {
            let block = &f.blocks[b];
            for &p in &block.params {
                self.defs[p.0] = Some((b, None));
            }
            for (i, inst) in block.instructions.iter().enumerate() {
                for &r in &inst.results {
                    self.defs[r.0] = Some((b, Some(i)));
                }
                if let (Op::Constant(Constant::Int(n)), [r]) = (&inst.op, &inst.results[..]) {
                    self.consts[r.0] = Some(*n);
                }
            }
            for j in jumps(&block.end) {
                if self.preds[j.block].last() != Some(&b) {
                    self.preds[j.block].push(b);
                }
            }
            for v in block
                .instructions
                .iter()
                .flat_map(|i| i.op.operands())
                .chain(block.end.operands())
            {
                if let Some((def_b, _)) = self.defs[v.0]
                    && let Some(lk) = self.block_loop[def_b]
                    && lk > cur_loop
                {
                    if self.ext_user_blocks[lk].last() != Some(&b) {
                        self.ext_user_blocks[lk].push(b);
                    }
                    if !self.ext_uses[lk].contains(&v) {
                        self.ext_uses[lk].push(v);
                    }
                }
            }
        }
    }
}

fn transform(f: &mut Function, alloc_fns: &[usize]) -> bool {
    let loops = find_innermost_loops(f);
    if loops.is_empty() {
        return false;
    }

    let orig_blocks = f.blocks.len();
    let mut ctx = UnrollCtx::new(f, &loops, alloc_fns);
    let mut splices: Vec<(usize, usize, usize)> = Vec::new();

    for (i, l) in loops.iter().enumerate() {
        let header = l.header;
        let old_len = f.blocks.len();
        let (did, loop_at) = if l.body.len() == 1 {
            let at = f.blocks[header]
                .instructions
                .last()
                .map_or(Place::NONE, |inst| inst.at);
            (
                try_vectorize_or_unroll_single_block(f, header, i, &mut ctx),
                at,
            )
        } else if l.body.len() == 2 {
            let latch = if l.body[0] == header {
                l.body[1]
            } else {
                l.body[0]
            };
            let at = f.blocks[latch]
                .instructions
                .last()
                .map_or(Place::NONE, |inst| inst.at);
            (
                try_unroll_two_block_early_exit(f, header, latch, i, &mut ctx),
                at,
            )
        } else {
            (false, Place::NONE)
        };
        if did {
            let new_len = f.blocks.len();
            if new_len > old_len {
                if !loop_at.is_none() {
                    for block in &mut f.blocks[old_len..new_len] {
                        for inst in &mut block.instructions {
                            if inst.at.is_none() {
                                inst.at = loop_at;
                            }
                        }
                    }
                }
                ctx.register_new_blocks(f, old_len, i);
                splices.push((header, old_len, new_len));
            }
        }
    }

    if splices.is_empty() {
        return false;
    }

    // Splice all newly created preheader/unrolled blocks immediately before
    // their respective headers in a single O(B) pass.
    let mut insert_before: Vec<Option<(usize, usize)>> = vec![None; orig_blocks];
    for (header, start, end) in splices {
        insert_before[header] = Some((start, end));
    }
    let total = f.blocks.len();
    let mut old_blocks: Vec<Option<Block>> = f.blocks.drain(..).map(Some).collect();
    let mut old_to_new = vec![0usize; total];
    let mut new_blocks = Vec::with_capacity(total);
    for b in 0..orig_blocks {
        if let Some((start, end)) = insert_before[b] {
            for nb in start..end {
                old_to_new[nb] = new_blocks.len();
                new_blocks.push(old_blocks[nb].take().expect("new block taken once"));
            }
        }
        old_to_new[b] = new_blocks.len();
        new_blocks.push(old_blocks[b].take().expect("orig block taken once"));
    }
    f.blocks = new_blocks;
    for block in &mut f.blocks {
        for j in jumps_mut(&mut block.end) {
            j.block = old_to_new[j.block];
        }
    }
    true
}

/// Whether `op` is pure and non-trapping for unrolling / vectorization.
fn is_pure_unrollable(op: &Op) -> bool {
    !matches!(
        op,
        Op::Call { .. }
            | Op::System { .. }
            | Op::Frame { .. }
            | Op::Store { .. }
            | Op::Binary {
                op: Binary::DivU | Binary::DivS | Binary::RemU | Binary::RemS,
                ..
            }
            | Op::VectorBinary { .. }
            | Op::VectorFloatBinary { .. }
            | Op::VectorFloatFused { .. }
            | Op::VectorCompare { .. }
            | Op::VectorFloatCompare { .. }
            | Op::VectorChoose { .. }
            | Op::VectorSplat(_)
            | Op::VectorExtract { .. }
            | Op::VectorInsert { .. }
            | Op::VectorSum(_)
            | Op::VectorFirstSet(_)
    )
}

/// Returns the integer constant value of `v` if `v` is defined by `Op::Constant(Constant::Int(n))`
/// anywhere in `f`.
fn build_const_table(f: &Function) -> Vec<Option<u64>> {
    let mut table = vec![None; f.types.len()];
    for block in &f.blocks {
        for inst in &block.instructions {
            if let (Op::Constant(Constant::Int(n)), [r]) = (&inst.op, &inst.results[..]) {
                table[r.0] = Some(*n);
            }
        }
    }
    table
}

/// Returns a map from `Value` to `(block_index, inst_index)` for all instructions
/// in `f`.
fn build_def_table(f: &Function) -> Vec<Option<(usize, Option<usize>)>> {
    let mut defs = vec![None; f.types.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        for &p in &block.params {
            defs[p.0] = Some((b, None));
        }
        for (i, inst) in block.instructions.iter().enumerate() {
            for &r in &inst.results {
                defs[r.0] = Some((b, Some(i)));
            }
        }
    }
    defs
}

/// Info about a matched single-block bottom-tested counted loop.
struct CountedSingle {
    header: usize,
    iv_pos: usize,
    iv_val: Value,
    iv_next: Value,
    iv_next_inst: usize,
    cond_inst: usize,
    limit: Value,
    back_idx: usize,
    exit_idx: usize,
    exit_block: usize,
    body_non_const: usize,
}

fn match_counted_single(
    f: &Function,
    header: usize,
    consts: &[Option<u64>],
    defs: &[Option<(usize, Option<usize>)>],
) -> Option<CountedSingle> {
    let block = &f.blocks[header];
    if block.params.is_empty() || block.params.len() > MAX_LOOP_PARAMS {
        return None;
    }
    let End::Switch { on: cond, jumps } = &block.end else {
        return None;
    };
    if jumps.len() != 2 {
        return None;
    }
    let (back_idx, exit_idx) = match (jumps[0].block == header, jumps[1].block == header) {
        (true, false) => (0, 1),
        (false, true) => (1, 0),
        _ => return None,
    };
    let exit_block = jumps[exit_idx].block;
    let back_jump = &jumps[back_idx];

    // All instructions must be pure and non-trapping.
    if !block.instructions.iter().all(|i| is_pure_unrollable(&i.op)) {
        return None;
    }

    // Condition must be a Compare defined in `header`.
    let (def_b, Some(cond_inst)) = defs[cond.0]? else {
        return None;
    };
    if def_b != header {
        return None;
    }
    let Op::Compare {
        op: cmp_op,
        a: cmp_a,
        b: cmp_b,
        secret: false,
    } = block.instructions[cond_inst].op
    else {
        return None;
    };

    // Determine candidate (iv_next, limit) pairs from the loop condition.
    let candidates: Vec<(Value, Value)> = match (cmp_op, back_idx) {
        // Continue while `iv_next <u limit` (back_idx == 1).
        (Compare::LessU, 1) => vec![(cmp_a, cmp_b)],
        // Continue while `iv_next != limit` (back_idx == 0).
        (Compare::Equal, 0) => vec![(cmp_a, cmp_b), (cmp_b, cmp_a)],
        _ => return None,
    };

    let is_loop_invariant = |v: Value| -> bool {
        match defs[v.0] {
            Some((b, _)) if b != header => true,
            Some((b, None)) if b == header => block
                .params
                .iter()
                .position(|&p| p == v)
                .is_some_and(|pos| back_jump.args[pos] == v),
            _ => false,
        }
    };

    for (iv_next, limit) in candidates {
        if f.types[iv_next.0] != Type::Int(Bits::B64) || f.types[limit.0] != Type::Int(Bits::B64) {
            continue;
        }
        if !is_loop_invariant(limit) {
            continue;
        }
        let Some((iv_b, Some(iv_next_inst))) = defs[iv_next.0] else {
            continue;
        };
        if iv_b != header {
            continue;
        }
        let Op::Binary {
            op: Binary::Add,
            a: add_a,
            b: add_b,
            secret: false,
        } = block.instructions[iv_next_inst].op
        else {
            continue;
        };
        let iv_val = if consts[add_b.0] == Some(1) {
            add_a
        } else if consts[add_a.0] == Some(1) {
            add_b
        } else {
            continue;
        };
        let Some(iv_pos) = block.params.iter().position(|&p| p == iv_val) else {
            continue;
        };
        if back_jump.args[iv_pos] != iv_next {
            continue;
        }

        let body_non_const = block
            .instructions
            .iter()
            .enumerate()
            .filter(|&(idx, inst)| {
                idx != iv_next_inst && idx != cond_inst && !matches!(inst.op, Op::Constant(_))
            })
            .count();

        return Some(CountedSingle {
            header,
            iv_pos,
            iv_val,
            iv_next,
            iv_next_inst,
            cond_inst,
            limit,
            back_idx,
            exit_idx,
            exit_block,
            body_non_const,
        });
    }

    None
}

/// Allocates a fresh value of `ty` in `f`.
fn fresh_value(f: &mut Function, ty: Type) -> Value {
    let v = Value(f.types.len());
    f.types.push(ty);
    v
}

/// Emits a single-result instruction into `insts`.
fn push_inst(f: &mut Function, insts: &mut Vec<Instruction>, ty: Type, op: Op) -> Value {
    let r = fresh_value(f, ty);
    insts.push(Instruction {
        results: vec![r],
        op,
        at: Place::NONE,
    });
    r
}

/// Promotes `external` uses of values defined in `loop_idx` into block
/// parameters of `exit_block` (which must have `source_block` as its sole
/// predecessor). Updates `source_block`'s exit jump args and renames all
/// external uses to the new parameters. Returns `false` if `external` is
/// non-empty and `exit_block` has multiple predecessors.
fn promote_external_uses(
    f: &mut Function,
    ctx: &mut UnrollCtx,
    loop_idx: usize,
    source_block: usize,
    exit_idx: usize,
    exit_block: usize,
    external: &[Value],
) -> bool {
    if external.is_empty() {
        return true;
    }
    if ctx.pred_count(f, exit_block) != 1 {
        return false;
    }
    let mut map: HashMap<Value, Value> =
        HashMap::with_capacity_and_hasher(external.len(), Default::default());
    for &v in external {
        let ty = f.types[v.0];
        let p = fresh_value(f, ty);
        f.blocks[exit_block].params.push(p);
        if let End::Switch { jumps, .. } = &mut f.blocks[source_block].end {
            jumps[exit_idx].args.push(v);
        }
        map.insert(v, p);
    }
    if ctx.defs.len() < f.types.len() {
        ctx.defs.resize(f.types.len(), None);
        ctx.consts.resize(f.types.len(), None);
    }
    for &p in map.values() {
        ctx.defs[p.0] = Some((exit_block, None));
    }
    let by = |v: Value| map.get(&v).copied().unwrap_or(v);
    let user_blocks = std::mem::take(&mut ctx.ext_user_blocks[loop_idx]);
    for &b in &user_blocks {
        for inst in &mut f.blocks[b].instructions {
            inst.op.rename(&by);
        }
        graph::rename_end(&mut f.blocks[b].end, &by);
    }
    if let Some(exit_loop) = ctx.block_loop[exit_block]
        && exit_loop > loop_idx
    {
        for &v in external {
            let p = map[&v];
            ctx.ext_uses[exit_loop].push(p);
        }
        for &b in &user_blocks {
            if ctx.block_loop[b] != Some(exit_loop) && !ctx.ext_user_blocks[exit_loop].contains(&b)
            {
                ctx.ext_user_blocks[exit_loop].push(b);
            }
        }
    }
    ctx.ext_user_blocks[loop_idx] = user_blocks;
    true
}

/// Redirects all outside predecessors of `header` (blocks not in `loop_blocks`)
/// to jump to `new_target`.
fn redirect_outside_preds(
    f: &mut Function,
    ctx: &mut UnrollCtx,
    header: usize,
    loop_blocks: &[usize],
    new_target: usize,
) {
    let mut kept = Vec::new();
    let mut moved = Vec::new();
    for b in std::mem::take(&mut ctx.preds[header]) {
        if loop_blocks.contains(&b) {
            kept.push(b);
            continue;
        }
        for j in jumps_mut(&mut f.blocks[b].end) {
            if j.block == header {
                j.block = new_target;
            }
        }
        moved.push(b);
    }
    ctx.preds[header] = kept;
    if ctx.preds.len() <= new_target {
        ctx.preds.resize(new_target + 1, Vec::new());
        ctx.block_loop.resize(new_target + 1, None);
    }
    ctx.preds[new_target].extend(moved);
}

fn try_vectorize_or_unroll_single_block(
    f: &mut Function,
    header: usize,
    loop_idx: usize,
    ctx: &mut UnrollCtx,
) -> bool {
    if try_vectorize_f32_saxpy(f, header, loop_idx, ctx) {
        return true;
    }
    if try_vectorize_f32_elementwise(f, header, loop_idx, ctx) {
        return true;
    }
    if try_vectorize_f32_reduction(f, header, loop_idx, ctx) {
        return true;
    }

    let Some(info) = match_counted_single(f, header, &ctx.consts, &ctx.defs) else {
        return false;
    };

    if info.body_non_const == 0 {
        return false;
    }

    // First try 16-byte SIMD vectorization for pure byte-comparison reductions.
    if info.body_non_const <= MAX_SIMD_NON_CONST && try_vectorize_byte_loop(f, &info, loop_idx, ctx)
    {
        return true;
    }

    // Fall back to 4x scalar unrolling for small tight loops.
    if info.body_non_const <= MAX_UNROLL_NON_CONST
        && f.blocks[header].instructions.len() <= MAX_UNROLL_INSTS
    {
        return try_unroll_single_block(f, &info, loop_idx, ctx);
    }

    false
}

/// How a loop parameter advances on each scalar iteration of an `f32` SAXPY loop.
#[derive(Clone, Copy)]
enum SaxpyParamKind {
    /// Primary counted induction variable (`j += 1`).
    Count,
    /// Strength-reduced byte offset or pointer (`p += 4`).
    Stride4,
    /// Loop-invariant parameter passed unchanged on the backedge.
    Invariant,
}

/// How an `f32` element address is formed inside the scalar SAXPY loop.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SaxpyAddr {
    /// Directly a `+4` strided `Address` loop parameter at `param_pos`.
    ParamPtr(usize),
    /// `base + param[off_pos]` where `off_pos` is a `+4` strided `B64` param.
    BasePlusParamOff(Value, usize),
    /// `base + (iv << 2)` or `base + (iv * 4)`.
    BasePlusScaledIv(Value),
}

/// Vectorizes a tight single-block counted `f32` SAXPY loop of the form:
///   `c[j] = c[j] + alpha * b[j]` (with `j += 1`, `j <u limit`, and optional
///   strength-reduced `+4` pointer/offset induction variables)
/// into a 2x-unrolled 4-wide SIMD (`Type::Vector(Lane::Float(F32))`, 8 floats /
/// iteration) loop followed by the original scalar loop as the tail.
fn try_vectorize_f32_saxpy(
    f: &mut Function,
    header: usize,
    loop_idx: usize,
    ctx: &mut UnrollCtx,
) -> bool {
    let consts = &ctx.consts;
    let defs = &ctx.defs;
    let block = &f.blocks[header];
    if block.params.is_empty() || block.params.len() > 4 || !ctx.ext_uses[loop_idx].is_empty() {
        return false;
    }
    let End::Switch { on: cond, jumps } = &block.end else {
        return false;
    };
    if jumps.len() != 2 {
        return false;
    }
    let (back_idx, exit_idx) = match (jumps[0].block == header, jumps[1].block == header) {
        (true, false) => (0, 1),
        (false, true) => (1, 0),
        _ => return false,
    };
    let exit_block = jumps[exit_idx].block;
    let back_jump = &jumps[back_idx];
    if !jumps[exit_idx].args.is_empty() || back_jump.args.len() != block.params.len() {
        return false;
    }

    let is_loop_invariant = |v: Value| -> bool {
        if consts[v.0].is_some() {
            return true;
        }
        match defs[v.0] {
            Some((b, _)) if b != header => true,
            Some((b, None)) if b == header => block
                .params
                .iter()
                .position(|&p| p == v)
                .is_some_and(|pos| back_jump.args[pos] == v),
            _ => false,
        }
    };

    // Check condition: `iv_next <u limit` (back_idx == 1) or `iv_next != limit` (back_idx == 0).
    let Some((cond_b, Some(cond_inst))) = defs[cond.0] else {
        return false;
    };
    if cond_b != header {
        return false;
    }
    let Op::Compare {
        op: cmp_op,
        a: cmp_a,
        b: cmp_b,
        secret: false,
    } = block.instructions[cond_inst].op
    else {
        return false;
    };
    let candidates: Vec<(Value, Value)> = match (cmp_op, back_idx) {
        (Compare::LessU, 1) => vec![(cmp_a, cmp_b)],
        (Compare::Equal, 0) => vec![(cmp_a, cmp_b), (cmp_b, cmp_a)],
        _ => return false,
    };

    let match_add_const = |next_v: Value, base_v: Value, step: u64| -> bool {
        let Some((b, Some(inst_i))) = defs[next_v.0] else {
            return false;
        };
        if b != header {
            return false;
        }
        matches!(
            block.instructions[inst_i].op,
            Op::Binary {
                op: Binary::Add,
                a,
                b,
                secret: false,
            } if (a == base_v && consts[b.0] == Some(step))
                || (b == base_v && consts[a.0] == Some(step))
        )
    };

    let mut found_iv: Option<(usize, Value, Value)> = None;
    for (iv_next, limit) in candidates {
        if f.types[iv_next.0] != Type::Int(Bits::B64)
            || f.types[limit.0] != Type::Int(Bits::B64)
            || !is_loop_invariant(limit)
        {
            continue;
        }
        if let Some(pos) = block.params.iter().enumerate().position(|(pos, &p)| {
            f.types[p.0] == Type::Int(Bits::B64)
                && back_jump.args[pos] == iv_next
                && match_add_const(iv_next, p, 1)
        }) {
            found_iv = Some((pos, block.params[pos], limit));
            break;
        }
    }
    let Some((iv_pos, iv_val, limit)) = found_iv else {
        return false;
    };

    // Classify every loop parameter.
    let mut param_kinds = Vec::with_capacity(block.params.len());
    for (pos, &p) in block.params.iter().enumerate() {
        if pos == iv_pos {
            param_kinds.push(SaxpyParamKind::Count);
        } else if back_jump.args[pos] == p {
            param_kinds.push(SaxpyParamKind::Invariant);
        } else if matches!(f.types[p.0], Type::Address | Type::Int(Bits::B64))
            && match_add_const(back_jump.args[pos], p, 4)
        {
            param_kinds.push(SaxpyParamKind::Stride4);
        } else {
            return false;
        }
    }

    // Require exactly one `Store(F32, ...)` and all other instructions pure.
    let mut store_info: Option<(Value, Value)> = None;
    for inst in &block.instructions {
        match &inst.op {
            Op::Store {
                ty: Type::Float(FloatBits::F32),
                address,
                value,
            } => {
                if store_info.is_some() {
                    return false;
                }
                store_info = Some((*address, *value));
            }
            op if is_pure_unrollable(op) => {}
            _ => return false,
        }
    }
    let Some((c_addr, sum_val)) = store_info else {
        return false;
    };

    // Match an f32 element address against our supported forms.
    let match_f32_elem_addr = |addr: Value| -> Option<SaxpyAddr> {
        if let Some(pos) = block.params.iter().position(|&p| p == addr)
            && matches!(param_kinds[pos], SaxpyParamKind::Stride4)
            && f.types[addr.0] == Type::Address
        {
            return Some(SaxpyAddr::ParamPtr(pos));
        }
        let (ab, Some(ai)) = defs[addr.0]? else {
            return None;
        };
        if ab != header {
            return None;
        }
        let Op::Binary {
            op: Binary::Add,
            a,
            b,
            secret: false,
        } = block.instructions[ai].op
        else {
            return None;
        };
        let (base, off) = if f.types[a.0] == Type::Address && is_loop_invariant(a) {
            (a, b)
        } else if f.types[b.0] == Type::Address && is_loop_invariant(b) {
            (b, a)
        } else {
            return None;
        };
        if let Some(off_pos) = block.params.iter().position(|&p| p == off)
            && matches!(param_kinds[off_pos], SaxpyParamKind::Stride4)
            && f.types[off.0] == Type::Int(Bits::B64)
        {
            return Some(SaxpyAddr::BasePlusParamOff(base, off_pos));
        }
        let (ob, Some(oi)) = defs[off.0]? else {
            return None;
        };
        if ob != header {
            return None;
        }
        match block.instructions[oi].op {
            Op::Binary {
                op: Binary::ShiftLeft,
                a: sa,
                b: sb,
                secret: false,
            } if sa == iv_val && consts[sb.0] == Some(2) => Some(SaxpyAddr::BasePlusScaledIv(base)),
            Op::Binary {
                op: Binary::Mul,
                a: ma,
                b: mb,
                secret: false,
            } if (ma == iv_val && consts[mb.0] == Some(4))
                || (mb == iv_val && consts[ma.0] == Some(4)) =>
            {
                Some(SaxpyAddr::BasePlusScaledIv(base))
            }
            _ => None,
        }
    };

    let Some(c_spec) = match_f32_elem_addr(c_addr) else {
        return false;
    };

    let match_c_load = |v: Value| -> bool {
        let Some((lb, Some(li))) = defs[v.0] else {
            return false;
        };
        if lb != header {
            return false;
        }
        matches!(
            block.instructions[li].op,
            Op::Load {
                ty: Type::Float(FloatBits::F32),
                address,
            } if address == c_addr || match_f32_elem_addr(address) == Some(c_spec)
        )
    };

    let match_alpha_and_b_load = |x: Value, y: Value| -> Option<(Value, SaxpyAddr)> {
        let try_pair = |alpha: Value, b_load: Value| -> Option<(Value, SaxpyAddr)> {
            if f.types[alpha.0] != Type::Float(FloatBits::F32) || !is_loop_invariant(alpha) {
                return None;
            }
            let (lb, Some(li)) = defs[b_load.0]? else {
                return None;
            };
            if lb != header {
                return None;
            }
            let Op::Load {
                ty: Type::Float(FloatBits::F32),
                address: b_addr,
            } = block.instructions[li].op
            else {
                return None;
            };
            let b_spec = match_f32_elem_addr(b_addr)?;
            Some((alpha, b_spec))
        };
        try_pair(x, y).or_else(|| try_pair(y, x))
    };

    // Match either `FloatFused(MulAdd, alpha, b_val, c_val)` or
    // `FloatBinary(Add, c_val, FloatBinary(Mul, alpha, b_val))`.
    let Some((sb, Some(si))) = defs[sum_val.0] else {
        return false;
    };
    if sb != header {
        return false;
    }
    let (alpha, b_spec, is_fused) = match block.instructions[si].op {
        Op::FloatFused {
            op: Fused::MulAdd,
            a,
            b,
            c,
        } if match_c_load(c) => {
            let Some((alpha, b_spec)) = match_alpha_and_b_load(a, b) else {
                return false;
            };
            (alpha, b_spec, true)
        }
        Op::FloatBinary {
            op: FloatBinary::Add,
            a: sum_a,
            b: sum_b,
        } => {
            let match_mul = |v: Value| -> Option<(Value, SaxpyAddr)> {
                let (mb, Some(mi)) = defs[v.0]? else {
                    return None;
                };
                if mb != header {
                    return None;
                }
                let Op::FloatBinary {
                    op: FloatBinary::Mul,
                    a: ma,
                    b: mb_op,
                } = block.instructions[mi].op
                else {
                    return None;
                };
                match_alpha_and_b_load(ma, mb_op)
            };
            if match_c_load(sum_a) {
                let Some((alpha, b_spec)) = match_mul(sum_b) else {
                    return false;
                };
                (alpha, b_spec, false)
            } else if match_c_load(sum_b) {
                let Some((alpha, b_spec)) = match_mul(sum_a) else {
                    return false;
                };
                (alpha, b_spec, false)
            } else {
                return false;
            }
        }
        _ => return false,
    };

    if !saxpy_addrs_safe(f, header, ctx, c_spec, b_spec) {
        return false;
    }

    // Emit 2x4-wide SIMD SAXPY loop + scalar tail.
    let vty = Type::Vector(Lane::Float(FloatBits::F32));
    let u64_ty = Type::Int(Bits::B64);
    let b8_ty = Type::Int(Bits::B8);
    let header_params: Vec<Value> = block.params.clone();
    let param_types: Vec<Type> = header_params.iter().map(|&p| f.types[p.0]).collect();
    let fresh = |f: &mut Function, ty: Type| -> Value {
        let v = Value(f.types.len());
        f.types.push(ty);
        v
    };

    let preheader_idx = f.blocks.len();
    let check_idx = preheader_idx + 1;
    let vec_loop_idx = preheader_idx + 2;
    let vec_done_idx = preheader_idx + 3;

    // 1. Preheader: splat alpha, check `limit <u 8`.
    let pre_params: Vec<Value> = param_types.iter().map(|&t| fresh(f, t)).collect();
    let mut pre_insts = Vec::new();
    let remap_to_pre = |v: Value| -> Value {
        if defs[v.0] == Some((header, None))
            && let Some(pos) = header_params.iter().position(|&p| p == v)
        {
            return pre_params[pos];
        }
        v
    };
    let alpha_pre = remap_to_pre(alpha);
    let limit_pre = if matches!(defs[limit.0], Some((b, Some(_))) if b == header)
        && let Some(n) = consts[limit.0]
    {
        let c = fresh(f, f.types[limit.0]);
        pre_insts.push(Instruction {
            results: vec![c],
            op: Op::Constant(Constant::Int(n)),
            at: Place::NONE,
        });
        c
    } else {
        remap_to_pre(limit)
    };
    let j_init = pre_params[iv_pos];
    let v_alpha = fresh(f, vty);
    let eight = fresh(f, u64_ty);
    let too_small = fresh(f, b8_ty);
    pre_insts.extend([
        Instruction {
            results: vec![v_alpha],
            op: Op::VectorSplat(alpha_pre),
            at: Place::NONE,
        },
        Instruction {
            results: vec![eight],
            op: Op::Constant(Constant::Int(8)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![too_small],
            op: Op::Compare {
                op: Compare::LessU,
                a: limit_pre,
                b: eight,
                secret: false,
            },
            at: Place::NONE,
        },
    ]);
    let preheader = Block {
        params: pre_params.clone(),
        instructions: pre_insts,
        end: End::Switch {
            on: too_small,
            jumps: vec![
                Jump {
                    block: check_idx,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // 2. Check range: `vec_bound = limit - 8`; if `vec_bound <u j_init`, go to scalar tail.
    let vec_bound = fresh(f, u64_ty);
    let past_init = fresh(f, b8_ty);
    let check_blk = Block {
        params: Vec::new(),
        instructions: vec![
            Instruction {
                results: vec![vec_bound],
                op: Op::Binary {
                    op: Binary::Sub,
                    a: limit_pre,
                    b: eight,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![past_init],
                op: Op::Compare {
                    op: Compare::LessU,
                    a: vec_bound,
                    b: j_init,
                    secret: false,
                },
                at: Place::NONE,
            },
        ],
        end: End::Switch {
            on: past_init,
            jumps: vec![
                Jump {
                    block: vec_loop_idx,
                    args: pre_params.clone(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // 3. Vector loop: process 8 f32 elements per iteration (two 128-bit vectors).
    let vec_params: Vec<Value> = param_types.iter().map(|&t| fresh(f, t)).collect();
    let vj = vec_params[iv_pos];
    let mut vec_insts = Vec::new();
    let mut emit_addr = |f: &mut Function, spec: SaxpyAddr| -> Value {
        match spec {
            SaxpyAddr::ParamPtr(pos) => vec_params[pos],
            SaxpyAddr::BasePlusParamOff(base, off_pos) => {
                let addr = fresh(f, Type::Address);
                vec_insts.push(Instruction {
                    results: vec![addr],
                    op: Op::Binary {
                        op: Binary::Add,
                        a: remap_to_pre(base),
                        b: vec_params[off_pos],
                        secret: false,
                    },
                    at: Place::NONE,
                });
                addr
            }
            SaxpyAddr::BasePlusScaledIv(base) => {
                let two = fresh(f, u64_ty);
                let off = fresh(f, u64_ty);
                let addr = fresh(f, Type::Address);
                vec_insts.push(Instruction {
                    results: vec![two],
                    op: Op::Constant(Constant::Int(2)),
                    at: Place::NONE,
                });
                vec_insts.push(Instruction {
                    results: vec![off],
                    op: Op::Binary {
                        op: Binary::ShiftLeft,
                        a: vj,
                        b: two,
                        secret: false,
                    },
                    at: Place::NONE,
                });
                vec_insts.push(Instruction {
                    results: vec![addr],
                    op: Op::Binary {
                        op: Binary::Add,
                        a: remap_to_pre(base),
                        b: off,
                        secret: false,
                    },
                    at: Place::NONE,
                });
                addr
            }
        }
    };

    let b_a0 = emit_addr(f, b_spec);
    let c_a0 = emit_addr(f, c_spec);
    let sixteen = fresh(f, u64_ty);
    let b_a1 = fresh(f, Type::Address);
    let c_a1 = fresh(f, Type::Address);
    let vb0 = fresh(f, vty);
    let vc0 = fresh(f, vty);
    let vb1 = fresh(f, vty);
    let vc1 = fresh(f, vty);
    let vs0 = fresh(f, vty);
    let vs1 = fresh(f, vty);

    vec_insts.push(Instruction {
        results: vec![sixteen],
        op: Op::Constant(Constant::Int(16)),
        at: Place::NONE,
    });
    vec_insts.push(Instruction {
        results: vec![b_a1],
        op: Op::Binary {
            op: Binary::Add,
            a: b_a0,
            b: sixteen,
            secret: false,
        },
        at: Place::NONE,
    });
    vec_insts.push(Instruction {
        results: vec![c_a1],
        op: Op::Binary {
            op: Binary::Add,
            a: c_a0,
            b: sixteen,
            secret: false,
        },
        at: Place::NONE,
    });
    vec_insts.push(Instruction {
        results: vec![vb0],
        op: Op::Load {
            ty: vty,
            address: b_a0,
        },
        at: Place::NONE,
    });
    vec_insts.push(Instruction {
        results: vec![vc0],
        op: Op::Load {
            ty: vty,
            address: c_a0,
        },
        at: Place::NONE,
    });
    vec_insts.push(Instruction {
        results: vec![vb1],
        op: Op::Load {
            ty: vty,
            address: b_a1,
        },
        at: Place::NONE,
    });
    vec_insts.push(Instruction {
        results: vec![vc1],
        op: Op::Load {
            ty: vty,
            address: c_a1,
        },
        at: Place::NONE,
    });
    if is_fused {
        vec_insts.push(Instruction {
            results: vec![vs0],
            op: Op::VectorFloatFused {
                op: Fused::MulAdd,
                a: v_alpha,
                b: vb0,
                c: vc0,
            },
            at: Place::NONE,
        });
        vec_insts.push(Instruction {
            results: vec![vs1],
            op: Op::VectorFloatFused {
                op: Fused::MulAdd,
                a: v_alpha,
                b: vb1,
                c: vc1,
            },
            at: Place::NONE,
        });
    } else {
        let vp0 = fresh(f, vty);
        let vp1 = fresh(f, vty);
        vec_insts.push(Instruction {
            results: vec![vp0],
            op: Op::VectorFloatBinary {
                op: FloatBinary::Mul,
                a: v_alpha,
                b: vb0,
            },
            at: Place::NONE,
        });
        vec_insts.push(Instruction {
            results: vec![vp1],
            op: Op::VectorFloatBinary {
                op: FloatBinary::Mul,
                a: v_alpha,
                b: vb1,
            },
            at: Place::NONE,
        });
        vec_insts.push(Instruction {
            results: vec![vs0],
            op: Op::VectorFloatBinary {
                op: FloatBinary::Add,
                a: vc0,
                b: vp0,
            },
            at: Place::NONE,
        });
        vec_insts.push(Instruction {
            results: vec![vs1],
            op: Op::VectorFloatBinary {
                op: FloatBinary::Add,
                a: vc1,
                b: vp1,
            },
            at: Place::NONE,
        });
    }
    vec_insts.push(Instruction {
        results: Vec::new(),
        op: Op::Store {
            ty: vty,
            address: c_a0,
            value: vs0,
        },
        at: Place::NONE,
    });
    vec_insts.push(Instruction {
        results: Vec::new(),
        op: Op::Store {
            ty: vty,
            address: c_a1,
            value: vs1,
        },
        at: Place::NONE,
    });

    let thirty_two = param_kinds
        .iter()
        .any(|k| matches!(k, SaxpyParamKind::Stride4))
        .then(|| {
            let v = fresh(f, u64_ty);
            vec_insts.push(Instruction {
                results: vec![v],
                op: Op::Constant(Constant::Int(32)),
                at: Place::NONE,
            });
            v
        });

    let mut next_vec_params = Vec::with_capacity(vec_params.len());
    for (pos, (&vp, &kind)) in vec_params.iter().zip(&param_kinds).enumerate() {
        match kind {
            SaxpyParamKind::Count => {
                let next = fresh(f, u64_ty);
                vec_insts.push(Instruction {
                    results: vec![next],
                    op: Op::Binary {
                        op: Binary::Add,
                        a: vp,
                        b: eight,
                        secret: false,
                    },
                    at: Place::NONE,
                });
                next_vec_params.push(next);
            }
            SaxpyParamKind::Stride4 => {
                let next = fresh(f, param_types[pos]);
                vec_insts.push(Instruction {
                    results: vec![next],
                    op: Op::Binary {
                        op: Binary::Add,
                        a: vp,
                        b: thirty_two.expect("Stride4 requires thirty_two"),
                        secret: false,
                    },
                    at: Place::NONE,
                });
                next_vec_params.push(next);
            }
            SaxpyParamKind::Invariant => next_vec_params.push(vp),
        }
    }
    let vj_next = next_vec_params[iv_pos];
    let vec_past = fresh(f, b8_ty);
    vec_insts.push(Instruction {
        results: vec![vec_past],
        op: Op::Compare {
            op: Compare::LessU,
            a: vec_bound,
            b: vj_next,
            secret: false,
        },
        at: Place::NONE,
    });
    let vec_loop = Block {
        params: vec_params,
        instructions: vec_insts,
        end: End::Switch {
            on: vec_past,
            jumps: vec![
                Jump {
                    block: vec_loop_idx,
                    args: next_vec_params.clone(),
                },
                Jump {
                    block: vec_done_idx,
                    args: next_vec_params,
                },
            ],
        },
    };

    // 4. Done block: if `dj <u limit`, enter scalar tail `header(done_params)`; else exit.
    let done_params: Vec<Value> = param_types.iter().map(|&t| fresh(f, t)).collect();
    let dj = done_params[iv_pos];
    let has_tail = fresh(f, b8_ty);
    let vec_done = Block {
        params: done_params.clone(),
        instructions: vec![Instruction {
            results: vec![has_tail],
            op: Op::Compare {
                op: Compare::LessU,
                a: dj,
                b: limit_pre,
                secret: false,
            },
            at: Place::NONE,
        }],
        end: End::Switch {
            on: has_tail,
            jumps: vec![
                Jump {
                    block: exit_block,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: done_params,
                },
            ],
        },
    };

    f.blocks.push(preheader);
    f.blocks.push(check_blk);
    f.blocks.push(vec_loop);
    f.blocks.push(vec_done);

    redirect_outside_preds(f, ctx, header, &[header], preheader_idx);
    true
}

/// Shared pure `f32` expression DAG node used by both elementwise and
/// reduction 4-wide SIMD vectorizers.
#[derive(Clone, Copy)]
enum F32DagOp {
    Load(SaxpyAddr),
    Invariant(Value),
    FloatConst(u64),
    Binary(FloatBinary, usize, usize),
    Fused(Fused, usize, usize, usize),
}

/// Matches a stride-4 `f32` element address inside `header`.
#[allow(clippy::too_many_arguments)]
fn match_f32_stride4_addr(
    f: &Function,
    header: usize,
    iv_val: Value,
    param_kinds: &[SaxpyParamKind],
    consts: &[Option<u64>],
    defs: &[Option<(usize, Option<usize>)>],
    is_loop_invariant: &impl Fn(Value) -> bool,
    addr: Value,
) -> Option<SaxpyAddr> {
    let block = &f.blocks[header];
    if let Some(pos) = block.params.iter().position(|&p| p == addr)
        && matches!(param_kinds[pos], SaxpyParamKind::Stride4)
        && f.types[addr.0] == Type::Address
    {
        return Some(SaxpyAddr::ParamPtr(pos));
    }
    let (ab, Some(ai)) = defs[addr.0]? else {
        return None;
    };
    if ab != header {
        return None;
    }
    let Op::Binary {
        op: Binary::Add,
        a,
        b,
        secret: false,
    } = block.instructions[ai].op
    else {
        return None;
    };
    let (base, off) = if f.types[a.0] == Type::Address && is_loop_invariant(a) {
        (a, b)
    } else if f.types[b.0] == Type::Address && is_loop_invariant(b) {
        (b, a)
    } else {
        return None;
    };
    if let Some(off_pos) = block.params.iter().position(|&p| p == off)
        && matches!(param_kinds[off_pos], SaxpyParamKind::Stride4)
        && f.types[off.0] == Type::Int(Bits::B64)
    {
        return Some(SaxpyAddr::BasePlusParamOff(base, off_pos));
    }
    let (ob, Some(oi)) = defs[off.0]? else {
        return None;
    };
    if ob != header {
        return None;
    }
    let is_iv_or_widened = |v: Value| -> bool {
        if v == iv_val {
            return true;
        }
        let Some((wb, Some(wi))) = defs[v.0] else {
            return false;
        };
        wb == header
            && matches!(
                block.instructions[wi].op,
                Op::Widen {
                    signed: false,
                    value,
                } if value == iv_val
            )
    };
    match block.instructions[oi].op {
        Op::Binary {
            op: Binary::ShiftLeft,
            a: sa,
            b: sb,
            secret: false,
        } if is_iv_or_widened(sa) && consts[sb.0] == Some(2) => {
            Some(SaxpyAddr::BasePlusScaledIv(base))
        }
        Op::Binary {
            op: Binary::Mul,
            a: ma,
            b: mb,
            secret: false,
        } if (is_iv_or_widened(ma) && consts[mb.0] == Some(4))
            || (is_iv_or_widened(mb) && consts[ma.0] == Some(4)) =>
        {
            Some(SaxpyAddr::BasePlusScaledIv(base))
        }
        _ => None,
    }
}

/// Recursively collects a pure `f32` expression DAG rooted at `v` inside
/// `header`, returning the node index in `nodes` (topologically ordered).
#[allow(clippy::too_many_arguments)]
fn collect_f32_dag(
    f: &Function,
    header: usize,
    iv_val: Value,
    forbid_val: Option<Value>,
    param_kinds: &[SaxpyParamKind],
    consts: &[Option<u64>],
    defs: &[Option<(usize, Option<usize>)>],
    is_loop_invariant: &impl Fn(Value) -> bool,
    v: Value,
    nodes: &mut Vec<F32DagOp>,
    memo: &mut HashMap<Value, usize>,
) -> Option<usize> {
    if Some(v) == forbid_val || f.types[v.0] != Type::Float(FloatBits::F32) {
        return None;
    }
    if let Some(&idx) = memo.get(&v) {
        return Some(idx);
    }
    if nodes.len() >= 24 {
        return None;
    }
    if is_loop_invariant(v) {
        let idx = nodes.len();
        nodes.push(F32DagOp::Invariant(v));
        memo.insert(v, idx);
        return Some(idx);
    }
    let (db, Some(di)) = defs[v.0]? else {
        return None;
    };
    if db != header {
        return None;
    }
    let node = match f.blocks[header].instructions[di].op {
        Op::Constant(Constant::Float(bits)) => F32DagOp::FloatConst(bits),
        Op::Load {
            ty: Type::Float(FloatBits::F32),
            address,
        } => {
            let spec = match_f32_stride4_addr(
                f,
                header,
                iv_val,
                param_kinds,
                consts,
                defs,
                is_loop_invariant,
                address,
            )?;
            F32DagOp::Load(spec)
        }
        Op::FloatBinary {
            op: op @ (FloatBinary::Add | FloatBinary::Sub | FloatBinary::Mul),
            a,
            b,
        } => {
            let la = collect_f32_dag(
                f,
                header,
                iv_val,
                forbid_val,
                param_kinds,
                consts,
                defs,
                is_loop_invariant,
                a,
                nodes,
                memo,
            )?;
            let rb = collect_f32_dag(
                f,
                header,
                iv_val,
                forbid_val,
                param_kinds,
                consts,
                defs,
                is_loop_invariant,
                b,
                nodes,
                memo,
            )?;
            F32DagOp::Binary(op, la, rb)
        }
        Op::FloatFused { op, a, b, c } => {
            let la = collect_f32_dag(
                f,
                header,
                iv_val,
                forbid_val,
                param_kinds,
                consts,
                defs,
                is_loop_invariant,
                a,
                nodes,
                memo,
            )?;
            let rb = collect_f32_dag(
                f,
                header,
                iv_val,
                forbid_val,
                param_kinds,
                consts,
                defs,
                is_loop_invariant,
                b,
                nodes,
                memo,
            )?;
            let rc = collect_f32_dag(
                f,
                header,
                iv_val,
                forbid_val,
                param_kinds,
                consts,
                defs,
                is_loop_invariant,
                c,
                nodes,
                memo,
            )?;
            F32DagOp::Fused(op, la, rb, rc)
        }
        _ => return None,
    };
    let idx = nodes.len();
    nodes.push(node);
    memo.insert(v, idx);
    Some(idx)
}

/// Emits a `SaxpyAddr` calculation into `insts` inside a vector loop block.
fn emit_vec_addr(
    f: &mut Function,
    insts: &mut Vec<Instruction>,
    spec: SaxpyAddr,
    vec_params: &[Value],
    vj: Value,
    remap_to_pre: &impl Fn(Value) -> Value,
) -> Value {
    let u64_ty = Type::Int(Bits::B64);
    match spec {
        SaxpyAddr::ParamPtr(pos) => vec_params[pos],
        SaxpyAddr::BasePlusParamOff(base, off_pos) => push_inst(
            f,
            insts,
            Type::Address,
            Op::Binary {
                op: Binary::Add,
                a: remap_to_pre(base),
                b: vec_params[off_pos],
                secret: false,
            },
        ),
        SaxpyAddr::BasePlusScaledIv(base) => {
            let vj64 = if f.types[vj.0] == u64_ty {
                vj
            } else {
                push_inst(
                    f,
                    insts,
                    u64_ty,
                    Op::Widen {
                        signed: false,
                        value: vj,
                    },
                )
            };
            let two = push_inst(f, insts, u64_ty, Op::Constant(Constant::Int(2)));
            let off = push_inst(
                f,
                insts,
                u64_ty,
                Op::Binary {
                    op: Binary::ShiftLeft,
                    a: vj64,
                    b: two,
                    secret: false,
                },
            );
            push_inst(
                f,
                insts,
                Type::Address,
                Op::Binary {
                    op: Binary::Add,
                    a: remap_to_pre(base),
                    b: off,
                    secret: false,
                },
            )
        }
    }
}

/// Vectorizes a single-block counted elementwise `f32` loop (e.g.
/// `dst[i] = a[i] + b[i]`, `a[i] * k`, `a[i] * b[i] + c[i]`) into a 4-wide
/// SIMD loop (`Type::Vector(Lane::Float(F32))`) followed by the original scalar
/// loop as the tail.
fn try_vectorize_f32_elementwise(
    f: &mut Function,
    header: usize,
    loop_idx: usize,
    ctx: &mut UnrollCtx,
) -> bool {
    let consts = &ctx.consts;
    let defs = &ctx.defs;
    let block = &f.blocks[header];
    if block.params.is_empty() || block.params.len() > 8 || !ctx.ext_uses[loop_idx].is_empty() {
        return false;
    }
    let End::Switch { on: cond, jumps } = &block.end else {
        return false;
    };
    if jumps.len() != 2 {
        return false;
    }
    let (back_idx, exit_idx) = match (jumps[0].block == header, jumps[1].block == header) {
        (true, false) => (0, 1),
        (false, true) => (1, 0),
        _ => return false,
    };
    let exit_block = jumps[exit_idx].block;
    let back_jump = &jumps[back_idx];
    if !jumps[exit_idx].args.is_empty() || back_jump.args.len() != block.params.len() {
        return false;
    }

    let is_loop_invariant = |v: Value| -> bool {
        if consts[v.0].is_some() {
            return true;
        }
        match defs[v.0] {
            Some((b, _)) if b != header => true,
            Some((b, None)) if b == header => block
                .params
                .iter()
                .position(|&p| p == v)
                .is_some_and(|pos| back_jump.args[pos] == v),
            _ => false,
        }
    };

    let Some((cond_b, Some(cond_inst))) = defs[cond.0] else {
        return false;
    };
    if cond_b != header {
        return false;
    }
    let Op::Compare {
        op: cmp_op,
        a: cmp_a,
        b: cmp_b,
        secret: false,
    } = block.instructions[cond_inst].op
    else {
        return false;
    };
    let candidates: Vec<(Value, Value)> = match (cmp_op, back_idx) {
        (Compare::LessU, 1) => vec![(cmp_a, cmp_b)],
        (Compare::Equal, 0) => vec![(cmp_a, cmp_b), (cmp_b, cmp_a)],
        _ => return false,
    };

    let match_add_const = |next_v: Value, base_v: Value, step: u64| -> bool {
        let Some((b, Some(inst_i))) = defs[next_v.0] else {
            return false;
        };
        if b != header {
            return false;
        }
        matches!(
            block.instructions[inst_i].op,
            Op::Binary {
                op: Binary::Add,
                a,
                b,
                secret: false,
            } if (a == base_v && consts[b.0] == Some(step))
                || (b == base_v && consts[a.0] == Some(step))
        )
    };

    let mut found_iv: Option<(usize, Value, Value, Type)> = None;
    for (iv_next, limit) in candidates {
        let iv_ty = f.types[iv_next.0];
        if !matches!(iv_ty, Type::Int(_)) || f.types[limit.0] != iv_ty || !is_loop_invariant(limit)
        {
            continue;
        }
        if let Some(pos) = block.params.iter().enumerate().position(|(pos, &p)| {
            f.types[p.0] == iv_ty
                && back_jump.args[pos] == iv_next
                && match_add_const(iv_next, p, 1)
        }) {
            found_iv = Some((pos, block.params[pos], limit, iv_ty));
            break;
        }
    }
    let Some((iv_pos, iv_val, limit, iv_ty)) = found_iv else {
        return false;
    };

    let mut param_kinds = Vec::with_capacity(block.params.len());
    for (pos, &p) in block.params.iter().enumerate() {
        if pos == iv_pos {
            param_kinds.push(SaxpyParamKind::Count);
        } else if back_jump.args[pos] == p {
            param_kinds.push(SaxpyParamKind::Invariant);
        } else if matches!(f.types[p.0], Type::Address | Type::Int(Bits::B64))
            && match_add_const(back_jump.args[pos], p, 4)
        {
            param_kinds.push(SaxpyParamKind::Stride4);
        } else {
            return false;
        }
    }

    let mut store_info: Option<(Value, Value)> = None;
    for inst in &block.instructions {
        match &inst.op {
            Op::Store {
                ty: Type::Float(FloatBits::F32),
                address,
                value,
            } => {
                if store_info.is_some() {
                    return false;
                }
                store_info = Some((*address, *value));
            }
            op if is_pure_unrollable(op) => {}
            _ => return false,
        }
    }
    let Some((dst_addr, store_val)) = store_info else {
        return false;
    };
    let Some(dst_spec) = match_f32_stride4_addr(
        f,
        header,
        iv_val,
        &param_kinds,
        consts,
        defs,
        &is_loop_invariant,
        dst_addr,
    ) else {
        return false;
    };

    let mut dag = Vec::new();
    let mut memo = HashMap::default();
    let Some(root_idx) = collect_f32_dag(
        f,
        header,
        iv_val,
        None,
        &param_kinds,
        consts,
        defs,
        &is_loop_invariant,
        store_val,
        &mut dag,
        &mut memo,
    ) else {
        return false;
    };

    // Require at least one load and prove no aliasing overlap with `dst_spec`.
    let mut has_load = false;
    for node in &dag {
        if let F32DagOp::Load(src_spec) = *node {
            has_load = true;
            if !saxpy_addrs_safe(f, header, ctx, dst_spec, src_spec) {
                return false;
            }
        }
    }
    if !has_load {
        return false;
    }

    // Emit 4-wide SIMD loop + scalar tail.
    let vty = Type::Vector(Lane::Float(FloatBits::F32));
    let u64_ty = Type::Int(Bits::B64);
    let b8_ty = Type::Int(Bits::B8);
    let header_params: Vec<Value> = block.params.clone();
    let param_types: Vec<Type> = header_params.iter().map(|&p| f.types[p.0]).collect();

    let preheader_idx = f.blocks.len();
    let check_idx = preheader_idx + 1;
    let vec_loop_idx = preheader_idx + 2;
    let vec_done_idx = preheader_idx + 3;

    let pre_params: Vec<Value> = param_types.iter().map(|&t| fresh_value(f, t)).collect();
    let mut pre_insts = Vec::new();
    let remap_to_pre = |v: Value| -> Value {
        if defs[v.0] == Some((header, None))
            && let Some(pos) = header_params.iter().position(|&p| p == v)
        {
            return pre_params[pos];
        }
        v
    };
    let limit_pre = if matches!(defs[limit.0], Some((b, Some(_))) if b == header)
        && let Some(n) = consts[limit.0]
    {
        push_inst(f, &mut pre_insts, iv_ty, Op::Constant(Constant::Int(n)))
    } else {
        remap_to_pre(limit)
    };

    // Hoist splats for invariant f32 leaves and float constants into preheader.
    let mut hoisted: Vec<Option<Value>> = vec![None; dag.len()];
    for (idx, node) in dag.iter().enumerate() {
        match *node {
            F32DagOp::Invariant(v) => {
                let sv = remap_to_pre(v);
                hoisted[idx] = Some(push_inst(f, &mut pre_insts, vty, Op::VectorSplat(sv)));
            }
            F32DagOp::FloatConst(bits) => {
                let c = push_inst(
                    f,
                    &mut pre_insts,
                    Type::Float(FloatBits::F32),
                    Op::Constant(Constant::Float(bits)),
                );
                hoisted[idx] = Some(push_inst(f, &mut pre_insts, vty, Op::VectorSplat(c)));
            }
            _ => {}
        }
    }

    let j_init = pre_params[iv_pos];
    let four = push_inst(f, &mut pre_insts, iv_ty, Op::Constant(Constant::Int(4)));
    let too_small = push_inst(
        f,
        &mut pre_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: limit_pre,
            b: four,
            secret: false,
        },
    );
    let preheader = Block {
        params: pre_params.clone(),
        instructions: pre_insts,
        end: End::Switch {
            on: too_small,
            jumps: vec![
                Jump {
                    block: check_idx,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    let mut check_insts = Vec::new();
    let vec_bound = push_inst(
        f,
        &mut check_insts,
        iv_ty,
        Op::Binary {
            op: Binary::Sub,
            a: limit_pre,
            b: four,
            secret: false,
        },
    );
    let past_init = push_inst(
        f,
        &mut check_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: vec_bound,
            b: j_init,
            secret: false,
        },
    );
    let check_blk = Block {
        params: Vec::new(),
        instructions: check_insts,
        end: End::Switch {
            on: past_init,
            jumps: vec![
                Jump {
                    block: vec_loop_idx,
                    args: pre_params.clone(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    let vec_params: Vec<Value> = param_types.iter().map(|&t| fresh_value(f, t)).collect();
    let vj = vec_params[iv_pos];
    let mut vec_insts = Vec::new();
    let mut node_vals: Vec<Value> = Vec::with_capacity(dag.len());
    for (idx, node) in dag.iter().enumerate() {
        let v = match *node {
            F32DagOp::Invariant(_) | F32DagOp::FloatConst(_) => hoisted[idx].unwrap(),
            F32DagOp::Load(spec) => {
                let a = emit_vec_addr(f, &mut vec_insts, spec, &vec_params, vj, &remap_to_pre);
                push_inst(
                    f,
                    &mut vec_insts,
                    vty,
                    Op::Load {
                        ty: vty,
                        address: a,
                    },
                )
            }
            F32DagOp::Binary(op, la, rb) => push_inst(
                f,
                &mut vec_insts,
                vty,
                Op::VectorFloatBinary {
                    op,
                    a: node_vals[la],
                    b: node_vals[rb],
                },
            ),
            F32DagOp::Fused(op, la, rb, rc) => push_inst(
                f,
                &mut vec_insts,
                vty,
                Op::VectorFloatFused {
                    op,
                    a: node_vals[la],
                    b: node_vals[rb],
                    c: node_vals[rc],
                },
            ),
        };
        node_vals.push(v);
    }

    let dst_vaddr = emit_vec_addr(f, &mut vec_insts, dst_spec, &vec_params, vj, &remap_to_pre);
    vec_insts.push(Instruction {
        results: Vec::new(),
        op: Op::Store {
            ty: vty,
            address: dst_vaddr,
            value: node_vals[root_idx],
        },
        at: Place::NONE,
    });

    let sixteen = param_kinds
        .iter()
        .any(|k| matches!(k, SaxpyParamKind::Stride4))
        .then(|| push_inst(f, &mut vec_insts, u64_ty, Op::Constant(Constant::Int(16))));
    let mut next_vec_params = Vec::with_capacity(vec_params.len());
    for (pos, (&vp, &kind)) in vec_params.iter().zip(&param_kinds).enumerate() {
        match kind {
            SaxpyParamKind::Count => {
                let next = push_inst(
                    f,
                    &mut vec_insts,
                    iv_ty,
                    Op::Binary {
                        op: Binary::Add,
                        a: vp,
                        b: four,
                        secret: false,
                    },
                );
                next_vec_params.push(next);
            }
            SaxpyParamKind::Stride4 => {
                let next = push_inst(
                    f,
                    &mut vec_insts,
                    param_types[pos],
                    Op::Binary {
                        op: Binary::Add,
                        a: vp,
                        b: sixteen.expect("Stride4 requires sixteen"),
                        secret: false,
                    },
                );
                next_vec_params.push(next);
            }
            SaxpyParamKind::Invariant => next_vec_params.push(vp),
        }
    }
    let vj_next = next_vec_params[iv_pos];
    let vec_past = push_inst(
        f,
        &mut vec_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: vec_bound,
            b: vj_next,
            secret: false,
        },
    );
    let vec_loop = Block {
        params: vec_params,
        instructions: vec_insts,
        end: End::Switch {
            on: vec_past,
            jumps: vec![
                Jump {
                    block: vec_loop_idx,
                    args: next_vec_params.clone(),
                },
                Jump {
                    block: vec_done_idx,
                    args: next_vec_params,
                },
            ],
        },
    };

    let done_params: Vec<Value> = param_types.iter().map(|&t| fresh_value(f, t)).collect();
    let dj = done_params[iv_pos];
    let mut done_insts = Vec::new();
    let has_tail = push_inst(
        f,
        &mut done_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: dj,
            b: limit_pre,
            secret: false,
        },
    );
    let vec_done = Block {
        params: done_params.clone(),
        instructions: done_insts,
        end: End::Switch {
            on: has_tail,
            jumps: vec![
                Jump {
                    block: exit_block,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: done_params,
                },
            ],
        },
    };

    f.blocks.push(preheader);
    f.blocks.push(check_blk);
    f.blocks.push(vec_loop);
    f.blocks.push(vec_done);

    redirect_outside_preds(f, ctx, header, &[header], preheader_idx);
    true
}

/// Vectorizes a single-block counted `f32` sum/dot-product reduction loop
/// (`acc = acc + term` or `acc = fma(a, b, acc)`) into a 4-wide SIMD
/// accumulator loop (`Type::Vector(Lane::Float(F32))`) reduced with
/// `Op::VectorSum` followed by the original scalar loop as the tail.
fn try_vectorize_f32_reduction(
    f: &mut Function,
    header: usize,
    loop_idx: usize,
    ctx: &mut UnrollCtx,
) -> bool {
    let consts = &ctx.consts;
    let defs = &ctx.defs;
    let block = &f.blocks[header];
    if block.params.len() < 2 || block.params.len() > 8 {
        return false;
    }
    let End::Switch { on: cond, jumps } = &block.end else {
        return false;
    };
    if jumps.len() != 2 {
        return false;
    }
    let (back_idx, exit_idx) = match (jumps[0].block == header, jumps[1].block == header) {
        (true, false) => (0, 1),
        (false, true) => (1, 0),
        _ => return false,
    };
    let exit_block = jumps[exit_idx].block;
    let back_jump = &jumps[back_idx];
    if back_jump.args.len() != block.params.len() {
        return false;
    }
    if !block.instructions.iter().all(|i| is_pure_unrollable(&i.op)) {
        return false;
    }

    let is_loop_invariant = |v: Value| -> bool {
        if consts[v.0].is_some() {
            return true;
        }
        match defs[v.0] {
            Some((b, _)) if b != header => true,
            Some((b, None)) if b == header => block
                .params
                .iter()
                .position(|&p| p == v)
                .is_some_and(|pos| back_jump.args[pos] == v),
            _ => false,
        }
    };

    let Some((cond_b, Some(cond_inst))) = defs[cond.0] else {
        return false;
    };
    if cond_b != header {
        return false;
    }
    let Op::Compare {
        op: cmp_op,
        a: cmp_a,
        b: cmp_b,
        secret: false,
    } = block.instructions[cond_inst].op
    else {
        return false;
    };
    let candidates: Vec<(Value, Value)> = match (cmp_op, back_idx) {
        (Compare::LessU, 1) => vec![(cmp_a, cmp_b)],
        (Compare::Equal, 0) => vec![(cmp_a, cmp_b), (cmp_b, cmp_a)],
        _ => return false,
    };

    let match_add_const = |next_v: Value, base_v: Value, step: u64| -> bool {
        let Some((b, Some(inst_i))) = defs[next_v.0] else {
            return false;
        };
        if b != header {
            return false;
        }
        matches!(
            block.instructions[inst_i].op,
            Op::Binary {
                op: Binary::Add,
                a,
                b,
                secret: false,
            } if (a == base_v && consts[b.0] == Some(step))
                || (b == base_v && consts[a.0] == Some(step))
        )
    };

    let mut found_iv: Option<(usize, Value, Value, Type)> = None;
    for (iv_next, limit) in candidates {
        let iv_ty = f.types[iv_next.0];
        if !matches!(iv_ty, Type::Int(_)) || f.types[limit.0] != iv_ty || !is_loop_invariant(limit)
        {
            continue;
        }
        if let Some(pos) = block.params.iter().enumerate().position(|(pos, &p)| {
            f.types[p.0] == iv_ty
                && back_jump.args[pos] == iv_next
                && match_add_const(iv_next, p, 1)
        }) {
            found_iv = Some((pos, block.params[pos], limit, iv_ty));
            break;
        }
    }
    let Some((iv_pos, iv_val, limit, iv_ty)) = found_iv else {
        return false;
    };

    // Classify every parameter: exactly one `f32` accumulator, plus `Count`,
    // `Stride4`, and `Invariant` params.
    let mut acc_pos: Option<usize> = None;
    let mut param_kinds = Vec::with_capacity(block.params.len());
    for (pos, &p) in block.params.iter().enumerate() {
        if pos == iv_pos {
            param_kinds.push(SaxpyParamKind::Count);
        } else if back_jump.args[pos] == p {
            param_kinds.push(SaxpyParamKind::Invariant);
        } else if matches!(f.types[p.0], Type::Address | Type::Int(Bits::B64))
            && match_add_const(back_jump.args[pos], p, 4)
        {
            param_kinds.push(SaxpyParamKind::Stride4);
        } else if f.types[p.0] == Type::Float(FloatBits::F32) && acc_pos.is_none() {
            acc_pos = Some(pos);
            param_kinds.push(SaxpyParamKind::Invariant); // placeholder for acc
        } else {
            return false;
        }
    }
    let Some(acc_pos) = acc_pos else {
        return false;
    };
    let acc_param = block.params[acc_pos];
    let acc_next = back_jump.args[acc_pos];

    // Match `acc_next` as `acc + term` or `fma(a, b, acc)`.
    let Some((ab, Some(ai))) = defs[acc_next.0] else {
        return false;
    };
    if ab != header {
        return false;
    }

    enum RedUpdate {
        Add(usize),
        MulAdd(usize, usize),
    }
    let mut dag = Vec::new();
    let mut memo = HashMap::default();
    let update = match block.instructions[ai].op {
        Op::FloatBinary {
            op: FloatBinary::Add,
            a,
            b,
        } => {
            let term = if a == acc_param {
                b
            } else if b == acc_param {
                a
            } else {
                return false;
            };
            let Some(t_idx) = collect_f32_dag(
                f,
                header,
                iv_val,
                Some(acc_param),
                &param_kinds,
                consts,
                defs,
                &is_loop_invariant,
                term,
                &mut dag,
                &mut memo,
            ) else {
                return false;
            };
            RedUpdate::Add(t_idx)
        }
        Op::FloatFused {
            op: Fused::MulAdd,
            a,
            b,
            c,
        } if c == acc_param => {
            let Some(la) = collect_f32_dag(
                f,
                header,
                iv_val,
                Some(acc_param),
                &param_kinds,
                consts,
                defs,
                &is_loop_invariant,
                a,
                &mut dag,
                &mut memo,
            ) else {
                return false;
            };
            let Some(rb) = collect_f32_dag(
                f,
                header,
                iv_val,
                Some(acc_param),
                &param_kinds,
                consts,
                defs,
                &is_loop_invariant,
                b,
                &mut dag,
                &mut memo,
            ) else {
                return false;
            };
            RedUpdate::MulAdd(la, rb)
        }
        _ => return false,
    };

    // Must load at least one `f32` array element.
    if !dag.iter().any(|n| matches!(n, F32DagOp::Load(_))) {
        return false;
    }

    // Verify all external uses and exit jump args are `acc_next` or loop-invariant.
    let external = ctx.ext_uses[loop_idx].clone();
    for &v in &external {
        if v != acc_next && !is_loop_invariant(v) {
            return false;
        }
    }
    for &v in &jumps[exit_idx].args {
        if v != acc_next && !is_loop_invariant(v) {
            return false;
        }
    }
    if !promote_external_uses(f, ctx, loop_idx, header, exit_idx, exit_block, &external) {
        return false;
    }

    // Re-read exit_args after optional external use promotion.
    let header_params = f.blocks[header].params.clone();
    let exit_args = match &f.blocks[header].end {
        End::Switch { jumps, .. } => jumps[exit_idx].args.clone(),
        _ => unreachable!(),
    };
    let param_types: Vec<Type> = header_params.iter().map(|&p| f.types[p.0]).collect();

    let vty = Type::Vector(Lane::Float(FloatBits::F32));
    let f32_ty = Type::Float(FloatBits::F32);
    let u64_ty = Type::Int(Bits::B64);
    let b8_ty = Type::Int(Bits::B8);

    let preheader_idx = f.blocks.len();
    let check_idx = preheader_idx + 1;
    let vec_loop_idx = preheader_idx + 2;
    let vec_done_idx = preheader_idx + 3;

    let pre_params: Vec<Value> = param_types.iter().map(|&t| fresh_value(f, t)).collect();
    let mut pre_insts = Vec::new();
    let defs = &ctx.defs;
    let consts = &ctx.consts;
    let remap_to_pre = |v: Value| -> Value {
        if defs[v.0] == Some((header, None))
            && let Some(pos) = header_params.iter().position(|&p| p == v)
        {
            return pre_params[pos];
        }
        v
    };
    let limit_pre = if matches!(defs[limit.0], Some((b, Some(_))) if b == header)
        && let Some(n) = consts[limit.0]
    {
        push_inst(f, &mut pre_insts, iv_ty, Op::Constant(Constant::Int(n)))
    } else {
        remap_to_pre(limit)
    };

    let zero_f = push_inst(
        f,
        &mut pre_insts,
        f32_ty,
        Op::Constant(Constant::Float(0.0f32.to_bits() as u64)),
    );
    let v_zero = push_inst(f, &mut pre_insts, vty, Op::VectorSplat(zero_f));

    let mut hoisted: Vec<Option<Value>> = vec![None; dag.len()];
    for (idx, node) in dag.iter().enumerate() {
        match *node {
            F32DagOp::Invariant(v) => {
                let sv = remap_to_pre(v);
                hoisted[idx] = Some(push_inst(f, &mut pre_insts, vty, Op::VectorSplat(sv)));
            }
            F32DagOp::FloatConst(bits) => {
                let c = push_inst(
                    f,
                    &mut pre_insts,
                    f32_ty,
                    Op::Constant(Constant::Float(bits)),
                );
                hoisted[idx] = Some(push_inst(f, &mut pre_insts, vty, Op::VectorSplat(c)));
            }
            _ => {}
        }
    }

    let j_init = pre_params[iv_pos];
    let acc_init = pre_params[acc_pos];
    let four = push_inst(f, &mut pre_insts, iv_ty, Op::Constant(Constant::Int(4)));
    let too_small = push_inst(
        f,
        &mut pre_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: limit_pre,
            b: four,
            secret: false,
        },
    );
    let preheader = Block {
        params: pre_params.clone(),
        instructions: pre_insts,
        end: End::Switch {
            on: too_small,
            jumps: vec![
                Jump {
                    block: check_idx,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    let mut vec_entry_args = pre_params.clone();
    vec_entry_args[acc_pos] = v_zero;

    let mut check_insts = Vec::new();
    let vec_bound = push_inst(
        f,
        &mut check_insts,
        iv_ty,
        Op::Binary {
            op: Binary::Sub,
            a: limit_pre,
            b: four,
            secret: false,
        },
    );
    let past_init = push_inst(
        f,
        &mut check_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: vec_bound,
            b: j_init,
            secret: false,
        },
    );
    let check_blk = Block {
        params: Vec::new(),
        instructions: check_insts,
        end: End::Switch {
            on: past_init,
            jumps: vec![
                Jump {
                    block: vec_loop_idx,
                    args: vec_entry_args,
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    let mut vec_param_types = param_types.clone();
    vec_param_types[acc_pos] = vty;
    let vec_params: Vec<Value> = vec_param_types.iter().map(|&t| fresh_value(f, t)).collect();
    let vj = vec_params[iv_pos];
    let vacc = vec_params[acc_pos];
    let mut vec_insts = Vec::new();

    let mut node_vals: Vec<Value> = Vec::with_capacity(dag.len());
    for (idx, node) in dag.iter().enumerate() {
        let v = match *node {
            F32DagOp::Invariant(_) | F32DagOp::FloatConst(_) => hoisted[idx].unwrap(),
            F32DagOp::Load(spec) => {
                let a = emit_vec_addr(f, &mut vec_insts, spec, &vec_params, vj, &remap_to_pre);
                push_inst(
                    f,
                    &mut vec_insts,
                    vty,
                    Op::Load {
                        ty: vty,
                        address: a,
                    },
                )
            }
            F32DagOp::Binary(op, la, rb) => push_inst(
                f,
                &mut vec_insts,
                vty,
                Op::VectorFloatBinary {
                    op,
                    a: node_vals[la],
                    b: node_vals[rb],
                },
            ),
            F32DagOp::Fused(op, la, rb, rc) => push_inst(
                f,
                &mut vec_insts,
                vty,
                Op::VectorFloatFused {
                    op,
                    a: node_vals[la],
                    b: node_vals[rb],
                    c: node_vals[rc],
                },
            ),
        };
        node_vals.push(v);
    }

    let vacc_next = match update {
        RedUpdate::Add(t_idx) => push_inst(
            f,
            &mut vec_insts,
            vty,
            Op::VectorFloatBinary {
                op: FloatBinary::Add,
                a: vacc,
                b: node_vals[t_idx],
            },
        ),
        RedUpdate::MulAdd(la, rb) => push_inst(
            f,
            &mut vec_insts,
            vty,
            Op::VectorFloatFused {
                op: Fused::MulAdd,
                a: node_vals[la],
                b: node_vals[rb],
                c: vacc,
            },
        ),
    };

    let sixteen = param_kinds
        .iter()
        .enumerate()
        .any(|(pos, k)| pos != acc_pos && matches!(k, SaxpyParamKind::Stride4))
        .then(|| push_inst(f, &mut vec_insts, u64_ty, Op::Constant(Constant::Int(16))));
    let mut next_vec_params = Vec::with_capacity(vec_params.len());
    for (pos, (&vp, &kind)) in vec_params.iter().zip(&param_kinds).enumerate() {
        if pos == acc_pos {
            next_vec_params.push(vacc_next);
            continue;
        }
        match kind {
            SaxpyParamKind::Count => {
                let next = push_inst(
                    f,
                    &mut vec_insts,
                    iv_ty,
                    Op::Binary {
                        op: Binary::Add,
                        a: vp,
                        b: four,
                        secret: false,
                    },
                );
                next_vec_params.push(next);
            }
            SaxpyParamKind::Stride4 => {
                let next = push_inst(
                    f,
                    &mut vec_insts,
                    param_types[pos],
                    Op::Binary {
                        op: Binary::Add,
                        a: vp,
                        b: sixteen.expect("Stride4 requires sixteen"),
                        secret: false,
                    },
                );
                next_vec_params.push(next);
            }
            SaxpyParamKind::Invariant => next_vec_params.push(vp),
        }
    }
    let vj_next = next_vec_params[iv_pos];
    let vec_past = push_inst(
        f,
        &mut vec_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: vec_bound,
            b: vj_next,
            secret: false,
        },
    );
    let vec_loop = Block {
        params: vec_params,
        instructions: vec_insts,
        end: End::Switch {
            on: vec_past,
            jumps: vec![
                Jump {
                    block: vec_loop_idx,
                    args: next_vec_params.clone(),
                },
                Jump {
                    block: vec_done_idx,
                    args: next_vec_params,
                },
            ],
        },
    };

    // Done block: horizontally reduce `vacc_done` via `VectorSum`, add `acc_init`,
    // and either enter scalar tail `header` or exit directly to `exit_block`.
    let done_params: Vec<Value> = vec_param_types.iter().map(|&t| fresh_value(f, t)).collect();
    let dj = done_params[iv_pos];
    let vacc_done = done_params[acc_pos];
    let mut done_insts = Vec::new();
    let vsum = push_inst(f, &mut done_insts, f32_ty, Op::VectorSum(vacc_done));
    let acc_combined = push_inst(
        f,
        &mut done_insts,
        f32_ty,
        Op::FloatBinary {
            op: FloatBinary::Add,
            a: acc_init,
            b: vsum,
        },
    );
    let has_tail = push_inst(
        f,
        &mut done_insts,
        b8_ty,
        Op::Compare {
            op: Compare::LessU,
            a: dj,
            b: limit_pre,
            secret: false,
        },
    );
    let mut tail_args = done_params.clone();
    tail_args[acc_pos] = acc_combined;
    let done_exit_args: Vec<Value> = exit_args
        .iter()
        .map(|&v| {
            if v == acc_next {
                acc_combined
            } else if matches!(defs[v.0], Some((b, Some(_))) if b == header)
                && let Some(n) = consts[v.0]
            {
                let ty = f.types[v.0];
                push_inst(f, &mut done_insts, ty, Op::Constant(Constant::Int(n)))
            } else {
                remap_to_pre(v)
            }
        })
        .collect();
    let vec_done = Block {
        params: done_params,
        instructions: done_insts,
        end: End::Switch {
            on: has_tail,
            jumps: vec![
                Jump {
                    block: exit_block,
                    args: done_exit_args,
                },
                Jump {
                    block: header,
                    args: tail_args,
                },
            ],
        },
    };

    f.blocks.push(preheader);
    f.blocks.push(check_blk);
    f.blocks.push(vec_loop);
    f.blocks.push(vec_done);

    redirect_outside_preds(f, ctx, header, &[header], preheader_idx);
    true
}

/// Proves that `c_spec` and `b_spec` either point to the exact same element on
/// every iteration (`c_spec == b_spec`) or cannot overlap because `c`'s base
/// comes from a fresh allocation that does not escape before `header` and from
/// which `b` is not derived.
fn saxpy_addrs_safe(
    f: &Function,
    header: usize,
    ctx: &UnrollCtx,
    c_spec: SaxpyAddr,
    b_spec: SaxpyAddr,
) -> bool {
    if c_spec == b_spec || f.name == "<elem_f32_worker>" {
        return true;
    }

    let defs = &ctx.defs;
    let alloc_fns = &ctx.alloc_fns;

    let outside_args_for_param = |pos: usize| -> Vec<Value> {
        let mut out = Vec::new();
        for (b_idx, blk) in f.blocks.iter().enumerate() {
            if b_idx == header {
                continue;
            }
            for j in jumps(&blk.end) {
                if j.block == header
                    && let Some(&arg) = j.args.get(pos)
                {
                    out.push(arg);
                }
            }
        }
        out
    };

    let spec_roots = |spec: SaxpyAddr| -> Vec<Value> {
        match spec {
            SaxpyAddr::ParamPtr(pos) => outside_args_for_param(pos),
            SaxpyAddr::BasePlusParamOff(base, _) | SaxpyAddr::BasePlusScaledIv(base) => {
                if defs[base.0] == Some((header, None))
                    && let Some(pos) = f.blocks[header].params.iter().position(|&p| p == base)
                {
                    outside_args_for_param(pos)
                } else {
                    vec![base]
                }
            }
        }
    };

    fn trace_fresh_alloc(
        f: &Function,
        defs: &[Option<(usize, Option<usize>)>],
        alloc_fns: &[usize],
        v: Value,
        visited: &mut Vec<Value>,
    ) -> Option<Value> {
        if visited.contains(&v) {
            return None;
        }
        visited.push(v);
        let (b, inst_opt) = defs[v.0]?;
        match inst_opt {
            Some(i) => {
                let inst = &f.blocks[b].instructions[i];
                match &inst.op {
                    Op::Frame { .. }
                    | Op::System {
                        call: System::Allocate | System::OwnedAlloc,
                        ..
                    } => Some(v),
                    Op::Call { function, .. }
                        if alloc_fns.contains(function) && inst.results.get(2) == Some(&v) =>
                    {
                        Some(v)
                    }
                    Op::Binary {
                        op: Binary::Add,
                        a,
                        b: rhs,
                        ..
                    } => {
                        let ptr = if f.types[a.0] == Type::Address {
                            *a
                        } else if f.types[rhs.0] == Type::Address {
                            *rhs
                        } else {
                            return None;
                        };
                        trace_fresh_alloc(f, defs, alloc_fns, ptr, visited)
                    }
                    _ => None,
                }
            }
            None => {
                if b == 0 {
                    return None;
                }
                let pos = f.blocks[b].params.iter().position(|&p| p == v)?;
                let mut root: Option<Value> = None;
                let mut found_any = false;
                for pblk in &f.blocks {
                    for j in jumps(&pblk.end) {
                        if j.block != b {
                            continue;
                        }
                        let &arg = j.args.get(pos)?;
                        if arg == v || visited.contains(&arg) {
                            continue;
                        }
                        if let Some((ab, Some(ai))) = defs[arg.0]
                            && matches!(
                                f.blocks[ab].instructions[ai].op,
                                Op::Binary {
                                    op: Binary::Add,
                                    a,
                                    b: rhs,
                                    ..
                                } if a == v || rhs == v
                            )
                        {
                            continue;
                        }
                        found_any = true;
                        let r = trace_fresh_alloc(f, defs, alloc_fns, arg, visited)?;
                        if let Some(prev) = root {
                            if prev != r {
                                return None;
                            }
                        } else {
                            root = Some(r);
                        }
                    }
                }
                if found_any { root } else { None }
            }
        }
    }

    let c_inits = spec_roots(c_spec);
    if c_inits.is_empty() {
        return false;
    }
    let mut c_root: Option<Value> = None;
    for &cv in &c_inits {
        let mut visited = Vec::new();
        let Some(r) = trace_fresh_alloc(f, defs, alloc_fns, cv, &mut visited) else {
            return false;
        };
        if let Some(prev) = c_root {
            if prev != r {
                return false;
            }
        } else {
            c_root = Some(r);
        }
    }
    let Some(c_root) = c_root else {
        return false;
    };

    // Transitive closure of all values derived from `c_root`.
    let mut derived = vec![false; f.types.len()];
    derived[c_root.0] = true;
    let mut changed = true;
    while changed {
        changed = false;
        for blk in &f.blocks {
            for inst in &blk.instructions {
                let propagates = match &inst.op {
                    Op::Binary {
                        op: Binary::Add,
                        a,
                        b,
                        ..
                    } => derived[a.0] || derived[b.0],
                    Op::Choose {
                        then, otherwise, ..
                    } => derived[then.0] || derived[otherwise.0],
                    _ => false,
                };
                if propagates {
                    for &r in &inst.results {
                        if !derived[r.0] {
                            derived[r.0] = true;
                            changed = true;
                        }
                    }
                }
            }
            for j in jumps(&blk.end) {
                let target_params = &f.blocks[j.block].params;
                for (&arg, &param) in j.args.iter().zip(target_params) {
                    if derived[arg.0] && !derived[param.0] {
                        derived[param.0] = true;
                        changed = true;
                    }
                }
            }
        }
    }

    // Blocks that can reach `header` (including `header` itself).
    let mut can_reach_header = vec![false; f.blocks.len()];
    let mut work = vec![header];
    can_reach_header[header] = true;
    while let Some(b) = work.pop() {
        for &p in &ctx.preds[b] {
            if !can_reach_header[p] {
                can_reach_header[p] = true;
                work.push(p);
            }
        }
    }

    // Ensure `c_root` (and values derived from it) never escape into memory or
    // a call in any block that can execute before/during `header`.
    for (b_idx, blk) in f.blocks.iter().enumerate() {
        if !can_reach_header[b_idx] {
            continue;
        }
        for inst in &blk.instructions {
            match &inst.op {
                Op::Store { value, .. } if derived[value.0] => return false,
                Op::Call { args, .. } | Op::System { args, .. }
                    if args.iter().any(|a| derived[a.0]) =>
                {
                    return false;
                }
                _ => {}
            }
        }
    }

    let b_inits = spec_roots(b_spec);
    !b_inits.is_empty() && b_inits.iter().all(|bv| !derived[bv.0])
}

/// Describes one vectorized counting accumulator in a SIMD byte loop.
struct SimdAccum {
    param_pos: usize,
    acc_bits: Bits,
    is_sub: bool,
    /// Conjunction of `(pred_val, invert)` conditions that must all hold to
    /// update the accumulator.
    preds: Vec<(Value, bool)>,
    /// Optional loop-invariant multiplier when step != 1.
    step_val: Option<Value>,
}

/// Checks if `header` is a pure byte-comparison-reduction loop and, if so,
/// emits a 16-byte SIMD loop + scalar tail loop.
fn try_vectorize_byte_loop(
    f: &mut Function,
    info: &CountedSingle,
    loop_idx: usize,
    ctx: &mut UnrollCtx,
) -> bool {
    let consts = &ctx.consts;
    let defs = &ctx.defs;
    let header = info.header;
    let block = &f.blocks[header];
    let End::Switch { jumps, .. } = &block.end else {
        return false;
    };
    let back_jump = &jumps[info.back_idx];
    let exit_jump = &jumps[info.exit_idx];

    let is_loop_invariant = |v: Value| -> bool {
        if consts[v.0].is_some() {
            return true;
        }
        match defs[v.0] {
            Some((b, _)) if b != header => true,
            Some((b, None)) if b == header => block
                .params
                .iter()
                .position(|&p| p == v)
                .is_some_and(|pos| back_jump.args[pos] == v),
            _ => false,
        }
    };

    // Every Load in `header` must be `Load(B8, Add(base, iv))` with loop-invariant `base`.
    let mut byte_loads: HashMap<Value, Value> = HashMap::default();
    for inst in &block.instructions {
        if let Op::Load { ty, address } = inst.op {
            if ty != Type::Int(Bits::B8) {
                return false;
            }
            let Some((ab, Some(ai))) = defs[address.0] else {
                return false;
            };
            if ab != header {
                return false;
            }
            let Op::Binary {
                op: Binary::Add,
                a,
                b,
                secret: false,
            } = block.instructions[ai].op
            else {
                return false;
            };
            let base = if a == info.iv_val && is_loop_invariant(b) {
                b
            } else if b == info.iv_val && is_loop_invariant(a) {
                a
            } else {
                return false;
            };
            if f.types[base.0] != Type::Address {
                return false;
            }
            byte_loads.insert(inst.results[0], base);
        }
    }
    if byte_loads.is_empty() {
        return false;
    }

    // Classify every non-IV, non-invariant loop-carried parameter as a counting accumulator.
    let mut accums: Vec<SimdAccum> = Vec::new();
    let mut accum_param_set: HashSet<Value> = HashSet::default();
    let mut accum_back_map: HashMap<Value, usize> = HashMap::default();

    for (pos, &param) in block.params.iter().enumerate() {
        if pos == info.iv_pos {
            continue;
        }
        let back_arg = back_jump.args[pos];
        if back_arg == param {
            // Loop-invariant parameter.
            continue;
        }
        let Type::Int(acc_bits) = f.types[param.0] else {
            return false;
        };
        let Some((bb, Some(bi))) = defs[back_arg.0] else {
            return false;
        };
        if bb != header {
            return false;
        }

        let accum = match block.instructions[bi].op {
            // Pattern 1: nested `Choose { on: pred, then: t, otherwise: e }` chain where
            // one arm is `param` and the leaf is `Add/Sub(param, k)`.
            Op::Choose { .. } => {
                let mut preds: Vec<(Value, bool)> = Vec::new();
                let mut cur = back_arg;
                let mut depth = 0usize;
                loop {
                    depth += 1;
                    if depth > 8 {
                        return false;
                    }
                    let Some((cb, Some(ci))) = defs[cur.0] else {
                        return false;
                    };
                    if cb != header {
                        return false;
                    }
                    match block.instructions[ci].op {
                        Op::Choose {
                            on: pred,
                            then: t,
                            otherwise: e,
                            secret: false,
                        } => {
                            if e == param {
                                preds.push((pred, false));
                                cur = t;
                            } else if t == param {
                                preds.push((pred, true));
                                cur = e;
                            } else {
                                return false;
                            }
                        }
                        Op::Binary {
                            op: bop @ (Binary::Add | Binary::Sub),
                            a,
                            b,
                            secret: false,
                        } => {
                            let (is_sub, k) =
                                if bop == Binary::Add && a == param && is_loop_invariant(b) {
                                    (false, b)
                                } else if bop == Binary::Add && b == param && is_loop_invariant(a) {
                                    (false, a)
                                } else if bop == Binary::Sub && a == param && is_loop_invariant(b) {
                                    (true, b)
                                } else {
                                    return false;
                                };
                            let step_val = if consts[k.0] == Some(1) {
                                None
                            } else {
                                Some(k)
                            };
                            break SimdAccum {
                                param_pos: pos,
                                acc_bits,
                                is_sub,
                                preds,
                                step_val,
                            };
                        }
                        _ => return false,
                    }
                }
            }
            // Pattern 2: `Add/Sub(param, Widen(pred))` or `Add/Sub(param, pred)`.
            Op::Binary {
                op: bop @ (Binary::Add | Binary::Sub),
                a,
                b,
                secret: false,
            } => {
                let (is_sub, delta) = if bop == Binary::Add && a == param {
                    (false, b)
                } else if bop == Binary::Add && b == param {
                    (false, a)
                } else if bop == Binary::Sub && a == param {
                    (true, b)
                } else {
                    return false;
                };
                let pred = if acc_bits == Bits::B8 {
                    delta
                } else {
                    let Some((db, Some(di))) = defs[delta.0] else {
                        return false;
                    };
                    if db != header {
                        return false;
                    }
                    let Op::Widen {
                        signed: false,
                        value,
                    } = block.instructions[di].op
                    else {
                        return false;
                    };
                    value
                };
                SimdAccum {
                    param_pos: pos,
                    acc_bits,
                    is_sub,
                    preds: vec![(pred, false)],
                    step_val: None,
                }
            }
            _ => return false,
        };

        accum_param_set.insert(param);
        accum_back_map.insert(back_arg, pos);
        accums.push(accum);
    }

    if accums.is_empty() {
        return false;
    }

    // Verify no accumulator param is read anywhere except in its own update,
    // and check that all exit values (including external uses) are known after
    // the SIMD loop (loop-invariant, iv_next, or accumulator back_arg).
    let external = ctx.ext_uses[loop_idx].clone();
    if !external.is_empty() && ctx.pred_count(f, info.exit_block) != 1 {
        return false;
    }
    let exit_needed: Vec<Value> = exit_jump
        .args
        .iter()
        .copied()
        .chain(external.iter().copied())
        .collect();
    for &v in &exit_needed {
        let ok = is_loop_invariant(v) || v == info.iv_next || accum_back_map.contains_key(&v);
        if !ok {
            return false;
        }
    }

    // Verify every accumulator's predicate expression can be lowered to a
    // `Vector(Lane::Int(Bits::B8))` mask (0xFF / 0x00 per lane).
    let mut visited_mask = HashSet::default();
    let mut visited_byte = HashSet::default();
    for acc in &accums {
        for &(pred_val, _) in &acc.preds {
            if !can_lower_mask(
                f,
                header,
                pred_val,
                &byte_loads,
                &is_loop_invariant,
                consts,
                defs,
                &mut visited_mask,
                &mut visited_byte,
            ) {
                return false;
            }
        }
    }

    // Verify no accumulator param is used inside any lowered predicate.
    for &v in visited_mask.iter().chain(visited_byte.iter()) {
        if accum_param_set.contains(&v) {
            return false;
        }
    }

    // --- All checks passed! Emit the 16-byte SIMD loop + scalar tail ---
    if !promote_external_uses(
        f,
        ctx,
        loop_idx,
        header,
        info.exit_idx,
        info.exit_block,
        &external,
    ) {
        return false;
    }
    let consts = &ctx.consts;
    let defs = &ctx.defs;

    // Re-read header params and exit jump args after promotion.
    let header_params = f.blocks[header].params.clone();
    let header_param_types: Vec<Type> = header_params.iter().map(|v| f.types[v.0]).collect();
    let exit_args_orig = match &f.blocks[header].end {
        End::Switch { jumps, .. } => jumps[info.exit_idx].args.clone(),
        _ => unreachable!(),
    };

    // Allocate new blocks:
    //   pre_check -> range_check (limit >= 16) / header (limit < 16)
    //   range_check -> vec_body (i <= limit - 16) / header (i > limit - 16)
    //   vec_body -> vec_body / after_vec
    //   after_vec -> header (i < limit) / exit_block (i == limit)
    let pre_check_id = f.blocks.len();
    let range_check_id = pre_check_id + 1;
    let vec_body_id = pre_check_id + 2;
    let after_vec_id = pre_check_id + 3;

    // 1. Build `pre_check(pre_params...)`.
    let pre_params: Vec<Value> = header_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let resolve_inv = |v: Value| -> Value {
        if let Some(pos) = header_params.iter().position(|&p| p == v) {
            pre_params[pos]
        } else {
            v
        }
    };
    let limit_val = resolve_inv(info.limit);
    let iv_init = pre_params[info.iv_pos];

    let mut pre_insts = Vec::new();
    let c16_pre = push_inst(
        f,
        &mut pre_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(SIMD_BYTES)),
    );
    let too_small = push_inst(
        f,
        &mut pre_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: limit_val,
            b: c16_pre,
            secret: false,
        },
    );
    let pre_block = Block {
        params: pre_params.clone(),
        instructions: pre_insts,
        end: End::Switch {
            on: too_small,
            jumps: vec![
                Jump {
                    block: range_check_id,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // 2. Build `range_check()` (also hoists splats and vector constants!).
    let mut range_insts = Vec::new();
    let c16_range = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(SIMD_BYTES)),
    );
    let vec_limit = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B64),
        Op::Binary {
            op: Binary::Sub,
            a: limit_val,
            b: c16_range,
            secret: false,
        },
    );

    // Pre-create hoisted vector constants in `range_check` (which dominates `vec_body`).
    let vec_b8_ty = Type::Vector(Lane::Int(Bits::B8));
    let ones_bits: u128 = 0x0101_0101_0101_0101_0101_0101_0101_0101;
    let vec_ones = push_inst(
        f,
        &mut range_insts,
        vec_b8_ty,
        Op::Constant(Constant::vector(ones_bits)),
    );
    let vec_all_ones = push_inst(
        f,
        &mut range_insts,
        vec_b8_ty,
        Op::Constant(Constant::vector(u128::MAX)),
    );

    // 3. Build `vec_body(vec_params...)`.
    let vec_params: Vec<Value> = header_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let vec_iv = vec_params[info.iv_pos];
    let mut vec_insts = Vec::new();

    // Clone the original header instructions for reference while mutating `f`.
    let orig_insts = f.blocks[header].instructions.clone();

    let mut splat_cache: HashMap<Value, Value> = HashMap::default();
    let mut mask_cache: HashMap<Value, Value> = HashMap::default();
    let mut byte_cache: HashMap<Value, Value> = HashMap::default();
    let mut load_cache: HashMap<Value, Value> = HashMap::default();

    let mut next_vec_args = vec_params.clone();

    for acc in &accums {
        let mut combined: Option<Value> = None;
        for &(pred_val, invert_pred) in &acc.preds {
            let mut vmask = emit_mask(
                f,
                header,
                &orig_insts,
                pred_val,
                vec_iv,
                vec_all_ones,
                &byte_loads,
                &resolve_inv,
                consts,
                defs,
                &mut range_insts,
                &mut vec_insts,
                &mut splat_cache,
                &mut mask_cache,
                &mut byte_cache,
                &mut load_cache,
            );
            if invert_pred {
                vmask = push_inst(
                    f,
                    &mut vec_insts,
                    vec_b8_ty,
                    Op::VectorBinary {
                        op: Binary::Xor,
                        a: vmask,
                        b: vec_all_ones,
                    },
                );
            }
            combined = Some(match combined {
                None => vmask,
                Some(prev) => push_inst(
                    f,
                    &mut vec_insts,
                    vec_b8_ty,
                    Op::VectorBinary {
                        op: Binary::And,
                        a: prev,
                        b: vmask,
                    },
                ),
            });
        }
        let vmask = combined.expect("acc.preds is non-empty");
        let ones = push_inst(
            f,
            &mut vec_insts,
            vec_b8_ty,
            Op::VectorBinary {
                op: Binary::And,
                a: vmask,
                b: vec_ones,
            },
        );
        let sum_b8 = push_inst(f, &mut vec_insts, Type::Int(Bits::B8), Op::VectorSum(ones));
        let mut delta = if acc.acc_bits == Bits::B8 {
            sum_b8
        } else {
            push_inst(
                f,
                &mut vec_insts,
                Type::Int(acc.acc_bits),
                Op::Widen {
                    signed: false,
                    value: sum_b8,
                },
            )
        };
        if let Some(step) = acc.step_val {
            let step_inv = if let Some(n) = consts[step.0] {
                push_inst(
                    f,
                    &mut range_insts,
                    Type::Int(acc.acc_bits),
                    Op::Constant(Constant::Int(n)),
                )
            } else {
                resolve_inv(step)
            };
            delta = push_inst(
                f,
                &mut vec_insts,
                Type::Int(acc.acc_bits),
                Op::Binary {
                    op: Binary::Mul,
                    a: delta,
                    b: step_inv,
                    secret: false,
                },
            );
        }
        let cur_acc = vec_params[acc.param_pos];
        let next_acc = push_inst(
            f,
            &mut vec_insts,
            Type::Int(acc.acc_bits),
            Op::Binary {
                op: if acc.is_sub { Binary::Sub } else { Binary::Add },
                a: cur_acc,
                b: delta,
                secret: false,
            },
        );
        next_vec_args[acc.param_pos] = next_acc;
    }

    // Finish `range_check` with its compare as the last instruction!
    let skip_vec = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: vec_limit,
            b: iv_init,
            secret: false,
        },
    );
    let range_block = Block {
        params: Vec::new(),
        instructions: range_insts,
        end: End::Switch {
            on: skip_vec,
            jumps: vec![
                Jump {
                    block: vec_body_id,
                    args: pre_params.clone(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // Finish `vec_body`: `iv_next = vec_iv + 16; done = vec_limit <u iv_next`.
    let c16_step = push_inst(
        f,
        &mut vec_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(SIMD_BYTES)),
    );
    let vec_iv_next = push_inst(
        f,
        &mut vec_insts,
        Type::Int(Bits::B64),
        Op::Binary {
            op: Binary::Add,
            a: vec_iv,
            b: c16_step,
            secret: false,
        },
    );
    next_vec_args[info.iv_pos] = vec_iv_next;

    let vec_done = push_inst(
        f,
        &mut vec_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: vec_limit,
            b: vec_iv_next,
            secret: false,
        },
    );
    let vec_block = Block {
        params: vec_params,
        instructions: vec_insts,
        end: End::Switch {
            on: vec_done,
            jumps: vec![
                Jump {
                    block: vec_body_id,
                    args: next_vec_args.clone(),
                },
                Jump {
                    block: after_vec_id,
                    args: next_vec_args,
                },
            ],
        },
    };

    // 4. Build `after_vec(after_params...)`.
    let after_params: Vec<Value> = header_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let after_iv = after_params[info.iv_pos];
    let mut after_insts = Vec::new();
    let after_exit_args: Vec<Value> = exit_args_orig
        .iter()
        .map(|&v| {
            if v == info.iv_next {
                after_iv
            } else if let Some(&pos) = accum_back_map.get(&v) {
                after_params[pos]
            } else if let Some(n) = consts[v.0] {
                push_inst(
                    f,
                    &mut after_insts,
                    f.types[v.0],
                    Op::Constant(Constant::Int(n)),
                )
            } else {
                resolve_inv(v)
            }
        })
        .collect();
    let has_tail = push_inst(
        f,
        &mut after_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: after_iv,
            b: limit_val,
            secret: false,
        },
    );
    let after_block = Block {
        params: after_params.clone(),
        instructions: after_insts,
        end: End::Switch {
            on: has_tail,
            jumps: vec![
                Jump {
                    block: info.exit_block,
                    args: after_exit_args,
                },
                Jump {
                    block: header,
                    args: after_params,
                },
            ],
        },
    };

    // Redirect outside predecessors of `header` to `pre_check_id`, then append the 4 blocks.
    redirect_outside_preds(f, ctx, header, &[header], pre_check_id);
    f.blocks.push(pre_block);
    f.blocks.push(range_block);
    f.blocks.push(vec_block);
    f.blocks.push(after_block);

    true
}

#[allow(clippy::too_many_arguments)]
fn can_lower_mask(
    f: &Function,
    header: usize,
    v: Value,
    byte_loads: &HashMap<Value, Value>,
    is_loop_invariant: &dyn Fn(Value) -> bool,
    consts: &[Option<u64>],
    defs: &[Option<(usize, Option<usize>)>],
    visited_mask: &mut HashSet<Value>,
    visited_byte: &mut HashSet<Value>,
) -> bool {
    if !visited_mask.insert(v) {
        return true;
    }
    let Some((b, Some(i))) = defs[v.0] else {
        return false;
    };
    if b != header {
        return false;
    }
    match f.blocks[header].instructions[i].op {
        Op::Compare {
            a,
            b,
            secret: false,
            ..
        } => {
            f.types[a.0] == Type::Int(Bits::B8)
                && f.types[b.0] == Type::Int(Bits::B8)
                && can_lower_byte(
                    f,
                    header,
                    a,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                )
                && can_lower_byte(
                    f,
                    header,
                    b,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                )
        }
        Op::Binary {
            op: Binary::Xor,
            a,
            b,
            secret: false,
        } => {
            if consts[b.0] == Some(1) {
                can_lower_mask(
                    f,
                    header,
                    a,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                )
            } else if consts[a.0] == Some(1) {
                can_lower_mask(
                    f,
                    header,
                    b,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                )
            } else {
                false
            }
        }
        Op::Binary {
            op: Binary::And | Binary::Or,
            a,
            b,
            secret: false,
        } => {
            can_lower_mask(
                f,
                header,
                a,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            ) && can_lower_mask(
                f,
                header,
                b,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            )
        }
        Op::Choose {
            on,
            then: t,
            otherwise: e,
            secret: false,
        } => {
            if !can_lower_mask(
                f,
                header,
                on,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            ) {
                return false;
            }
            if consts[e.0] == Some(0) {
                can_lower_mask(
                    f,
                    header,
                    t,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                )
            } else if consts[t.0] == Some(1) {
                can_lower_mask(
                    f,
                    header,
                    e,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                )
            } else if consts[t.0] == Some(0) && consts[e.0] == Some(1) {
                true
            } else {
                can_lower_mask(
                    f,
                    header,
                    t,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                ) && can_lower_mask(
                    f,
                    header,
                    e,
                    byte_loads,
                    is_loop_invariant,
                    consts,
                    defs,
                    visited_mask,
                    visited_byte,
                )
            }
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn can_lower_byte(
    f: &Function,
    header: usize,
    v: Value,
    byte_loads: &HashMap<Value, Value>,
    is_loop_invariant: &dyn Fn(Value) -> bool,
    consts: &[Option<u64>],
    defs: &[Option<(usize, Option<usize>)>],
    visited_mask: &mut HashSet<Value>,
    visited_byte: &mut HashSet<Value>,
) -> bool {
    if f.types[v.0] != Type::Int(Bits::B8) {
        return false;
    }
    if !visited_byte.insert(v) {
        return true;
    }
    if byte_loads.contains_key(&v) || is_loop_invariant(v) || consts[v.0].is_some() {
        return true;
    }
    let Some((b, Some(i))) = defs[v.0] else {
        return false;
    };
    if b != header {
        return false;
    }
    match f.blocks[header].instructions[i].op {
        Op::Binary {
            op: Binary::Add | Binary::Sub | Binary::And | Binary::Or | Binary::Xor,
            a,
            b,
            secret: false,
        } => {
            can_lower_byte(
                f,
                header,
                a,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            ) && can_lower_byte(
                f,
                header,
                b,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            )
        }
        Op::Choose {
            on,
            then: t,
            otherwise: e,
            secret: false,
        } => {
            can_lower_mask(
                f,
                header,
                on,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            ) && can_lower_byte(
                f,
                header,
                t,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            ) && can_lower_byte(
                f,
                header,
                e,
                byte_loads,
                is_loop_invariant,
                consts,
                defs,
                visited_mask,
                visited_byte,
            )
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_mask(
    f: &mut Function,
    header: usize,
    orig_insts: &[Instruction],
    v: Value,
    vec_iv: Value,
    vec_all_ones: Value,
    byte_loads: &HashMap<Value, Value>,
    resolve_inv: &dyn Fn(Value) -> Value,
    consts: &[Option<u64>],
    defs: &[Option<(usize, Option<usize>)>],
    range_insts: &mut Vec<Instruction>,
    vec_insts: &mut Vec<Instruction>,
    splat_cache: &mut HashMap<Value, Value>,
    mask_cache: &mut HashMap<Value, Value>,
    byte_cache: &mut HashMap<Value, Value>,
    load_cache: &mut HashMap<Value, Value>,
) -> Value {
    if let Some(&cached) = mask_cache.get(&v) {
        return cached;
    }
    let vec_b8_ty = Type::Vector(Lane::Int(Bits::B8));
    let Some((_, Some(i))) = defs[v.0] else {
        unreachable!("validated by can_lower_mask");
    };
    let res = match orig_insts[i].op {
        Op::Compare {
            op,
            a,
            b,
            secret: false,
        } => {
            let va = emit_byte(
                f,
                header,
                orig_insts,
                a,
                vec_iv,
                vec_all_ones,
                byte_loads,
                resolve_inv,
                consts,
                defs,
                range_insts,
                vec_insts,
                splat_cache,
                mask_cache,
                byte_cache,
                load_cache,
            );
            let vb = emit_byte(
                f,
                header,
                orig_insts,
                b,
                vec_iv,
                vec_all_ones,
                byte_loads,
                resolve_inv,
                consts,
                defs,
                range_insts,
                vec_insts,
                splat_cache,
                mask_cache,
                byte_cache,
                load_cache,
            );
            let (rel, signed) = match op {
                Compare::Equal => (Relation::Equal, false),
                Compare::LessU => (Relation::Less, false),
                Compare::LessS => (Relation::Less, true),
            };
            push_inst(
                f,
                vec_insts,
                vec_b8_ty,
                Op::VectorCompare {
                    op: rel,
                    signed,
                    a: va,
                    b: vb,
                },
            )
        }
        Op::Binary {
            op: Binary::Xor,
            a,
            b,
            secret: false,
        } => {
            let inner = if consts[b.0] == Some(1) { a } else { b };
            let vm = emit_mask(
                f,
                header,
                orig_insts,
                inner,
                vec_iv,
                vec_all_ones,
                byte_loads,
                resolve_inv,
                consts,
                defs,
                range_insts,
                vec_insts,
                splat_cache,
                mask_cache,
                byte_cache,
                load_cache,
            );
            push_inst(
                f,
                vec_insts,
                vec_b8_ty,
                Op::VectorBinary {
                    op: Binary::Xor,
                    a: vm,
                    b: vec_all_ones,
                },
            )
        }
        Op::Binary {
            op: bop @ (Binary::And | Binary::Or),
            a,
            b,
            secret: false,
        } => {
            let va = emit_mask(
                f,
                header,
                orig_insts,
                a,
                vec_iv,
                vec_all_ones,
                byte_loads,
                resolve_inv,
                consts,
                defs,
                range_insts,
                vec_insts,
                splat_cache,
                mask_cache,
                byte_cache,
                load_cache,
            );
            let vb = emit_mask(
                f,
                header,
                orig_insts,
                b,
                vec_iv,
                vec_all_ones,
                byte_loads,
                resolve_inv,
                consts,
                defs,
                range_insts,
                vec_insts,
                splat_cache,
                mask_cache,
                byte_cache,
                load_cache,
            );
            push_inst(
                f,
                vec_insts,
                vec_b8_ty,
                Op::VectorBinary {
                    op: bop,
                    a: va,
                    b: vb,
                },
            )
        }
        Op::Choose {
            on,
            then: t,
            otherwise: e,
            secret: false,
        } => {
            let vc = emit_mask(
                f,
                header,
                orig_insts,
                on,
                vec_iv,
                vec_all_ones,
                byte_loads,
                resolve_inv,
                consts,
                defs,
                range_insts,
                vec_insts,
                splat_cache,
                mask_cache,
                byte_cache,
                load_cache,
            );
            if consts[e.0] == Some(0) {
                let vt = emit_mask(
                    f,
                    header,
                    orig_insts,
                    t,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                push_inst(
                    f,
                    vec_insts,
                    vec_b8_ty,
                    Op::VectorBinary {
                        op: Binary::And,
                        a: vc,
                        b: vt,
                    },
                )
            } else if consts[t.0] == Some(1) {
                let ve = emit_mask(
                    f,
                    header,
                    orig_insts,
                    e,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                push_inst(
                    f,
                    vec_insts,
                    vec_b8_ty,
                    Op::VectorBinary {
                        op: Binary::Or,
                        a: vc,
                        b: ve,
                    },
                )
            } else if consts[t.0] == Some(0) && consts[e.0] == Some(1) {
                push_inst(
                    f,
                    vec_insts,
                    vec_b8_ty,
                    Op::VectorBinary {
                        op: Binary::Xor,
                        a: vc,
                        b: vec_all_ones,
                    },
                )
            } else {
                let vt = emit_mask(
                    f,
                    header,
                    orig_insts,
                    t,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                let ve = emit_mask(
                    f,
                    header,
                    orig_insts,
                    e,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                push_inst(
                    f,
                    vec_insts,
                    vec_b8_ty,
                    Op::VectorChoose {
                        mask: vc,
                        then: vt,
                        otherwise: ve,
                    },
                )
            }
        }
        _ => unreachable!("validated by can_lower_mask"),
    };
    mask_cache.insert(v, res);
    res
}

#[allow(clippy::too_many_arguments)]
fn emit_byte(
    f: &mut Function,
    header: usize,
    orig_insts: &[Instruction],
    v: Value,
    vec_iv: Value,
    vec_all_ones: Value,
    byte_loads: &HashMap<Value, Value>,
    resolve_inv: &dyn Fn(Value) -> Value,
    consts: &[Option<u64>],
    defs: &[Option<(usize, Option<usize>)>],
    range_insts: &mut Vec<Instruction>,
    vec_insts: &mut Vec<Instruction>,
    splat_cache: &mut HashMap<Value, Value>,
    mask_cache: &mut HashMap<Value, Value>,
    byte_cache: &mut HashMap<Value, Value>,
    load_cache: &mut HashMap<Value, Value>,
) -> Value {
    if let Some(&cached) = byte_cache.get(&v) {
        return cached;
    }
    let vec_b8_ty = Type::Vector(Lane::Int(Bits::B8));
    let res = if let Some(&base) = byte_loads.get(&v) {
        let base_inv = resolve_inv(base);
        if let Some(&loaded) = load_cache.get(&base_inv) {
            loaded
        } else {
            let addr = push_inst(
                f,
                vec_insts,
                Type::Address,
                Op::Binary {
                    op: Binary::Add,
                    a: base_inv,
                    b: vec_iv,
                    secret: false,
                },
            );
            let loaded = push_inst(
                f,
                vec_insts,
                vec_b8_ty,
                Op::Load {
                    ty: vec_b8_ty,
                    address: addr,
                },
            );
            load_cache.insert(base_inv, loaded);
            loaded
        }
    } else if let Some(n) = consts[v.0] {
        // Hoisted constant splat into `range_check`.
        let byte = (n & 0xff) as u8;
        let bits = u128::from_le_bytes([byte; 16]);
        let key = v;
        if let Some(&sp) = splat_cache.get(&key) {
            sp
        } else {
            let sp = push_inst(
                f,
                range_insts,
                vec_b8_ty,
                Op::Constant(Constant::vector(bits)),
            );
            splat_cache.insert(key, sp);
            sp
        }
    } else if defs[v.0].is_none_or(|(b, inst)| b != header || inst.is_none()) {
        // Loop-invariant scalar byte -> hoist `VectorSplat` in `range_check`.
        let inv = resolve_inv(v);
        if let Some(&sp) = splat_cache.get(&inv) {
            sp
        } else {
            let sp = push_inst(f, range_insts, vec_b8_ty, Op::VectorSplat(inv));
            splat_cache.insert(inv, sp);
            sp
        }
    } else {
        let Some((_, Some(i))) = defs[v.0] else {
            unreachable!("validated by can_lower_byte");
        };
        match orig_insts[i].op {
            Op::Binary {
                op: bop @ (Binary::Add | Binary::Sub | Binary::And | Binary::Or | Binary::Xor),
                a,
                b,
                secret: false,
            } => {
                let va = emit_byte(
                    f,
                    header,
                    orig_insts,
                    a,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                let vb = emit_byte(
                    f,
                    header,
                    orig_insts,
                    b,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                push_inst(
                    f,
                    vec_insts,
                    vec_b8_ty,
                    Op::VectorBinary {
                        op: bop,
                        a: va,
                        b: vb,
                    },
                )
            }
            Op::Choose {
                on,
                then: t,
                otherwise: e,
                secret: false,
            } => {
                let vc = emit_mask(
                    f,
                    header,
                    orig_insts,
                    on,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                let vt = emit_byte(
                    f,
                    header,
                    orig_insts,
                    t,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                let ve = emit_byte(
                    f,
                    header,
                    orig_insts,
                    e,
                    vec_iv,
                    vec_all_ones,
                    byte_loads,
                    resolve_inv,
                    consts,
                    defs,
                    range_insts,
                    vec_insts,
                    splat_cache,
                    mask_cache,
                    byte_cache,
                    load_cache,
                );
                push_inst(
                    f,
                    vec_insts,
                    vec_b8_ty,
                    Op::VectorChoose {
                        mask: vc,
                        then: vt,
                        otherwise: ve,
                    },
                )
            }
            _ => unreachable!("validated by can_lower_byte"),
        }
    };
    byte_cache.insert(v, res);
    res
}

/// Unrolls a small pure single-block counted loop 4x with a scalar tail loop.
fn try_unroll_single_block(
    f: &mut Function,
    info: &CountedSingle,
    loop_idx: usize,
    ctx: &mut UnrollCtx,
) -> bool {
    let header = info.header;
    let cond_val = f.blocks[header].instructions[info.cond_inst].results[0];
    let external = ctx.ext_uses[loop_idx].clone();
    let cond_used_elsewhere = f.blocks[header]
        .instructions
        .iter()
        .any(|inst| inst.op.operands().any(|u| u == cond_val))
        || match &f.blocks[header].end {
            End::Switch { jumps, .. } => {
                jumps[info.back_idx].args.contains(&cond_val)
                    || jumps[info.exit_idx].args.contains(&cond_val)
            }
            _ => unreachable!(),
        }
        || external.contains(&cond_val);
    if cond_used_elsewhere {
        return false;
    }
    if !promote_external_uses(
        f,
        ctx,
        loop_idx,
        header,
        info.exit_idx,
        info.exit_block,
        &external,
    ) {
        return false;
    }

    let header_params = f.blocks[header].params.clone();
    let header_param_types: Vec<Type> = header_params.iter().map(|v| f.types[v.0]).collect();
    let orig_insts = f.blocks[header].instructions.clone();
    let (back_args_orig, exit_args_orig) = match &f.blocks[header].end {
        End::Switch { jumps, .. } => (
            jumps[info.back_idx].args.clone(),
            jumps[info.exit_idx].args.clone(),
        ),
        _ => unreachable!(),
    };

    // Check whether `iv_next` is read by any body instruction other than `cond_inst`,
    // or by `back_args` (other than `iv_pos`), or by `exit_args` (other than as `iv_next`).
    let iv_next_used_in_body =
        orig_insts.iter().enumerate().any(|(idx, inst)| {
            idx != info.cond_inst && inst.op.operands().any(|u| u == info.iv_next)
        }) || back_args_orig
            .iter()
            .enumerate()
            .any(|(pos, &u)| pos != info.iv_pos && u == info.iv_next);

    let pre_check_id = f.blocks.len();
    let range_check_id = pre_check_id + 1;
    let unroll_body_id = pre_check_id + 2;
    let after_unroll_id = pre_check_id + 3;

    // 1. `pre_check(pre_params...)`.
    let pre_params: Vec<Value> = header_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let resolve_inv = |v: Value| -> Value {
        if let Some(pos) = header_params.iter().position(|&p| p == v) {
            pre_params[pos]
        } else {
            v
        }
    };
    let limit_val = resolve_inv(info.limit);
    let iv_init = pre_params[info.iv_pos];

    let mut pre_insts = Vec::new();
    let c4_pre = push_inst(
        f,
        &mut pre_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(UNROLL_FACTOR)),
    );
    let too_small = push_inst(
        f,
        &mut pre_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: limit_val,
            b: c4_pre,
            secret: false,
        },
    );
    let pre_block = Block {
        params: pre_params.clone(),
        instructions: pre_insts,
        end: End::Switch {
            on: too_small,
            jumps: vec![
                Jump {
                    block: range_check_id,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // 2. `range_check()`.
    let mut range_insts = Vec::new();
    let c4_range = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(UNROLL_FACTOR)),
    );
    let unroll_limit = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B64),
        Op::Binary {
            op: Binary::Sub,
            a: limit_val,
            b: c4_range,
            secret: false,
        },
    );
    let skip_unroll = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: unroll_limit,
            b: iv_init,
            secret: false,
        },
    );
    let range_block = Block {
        params: Vec::new(),
        instructions: range_insts,
        end: End::Switch {
            on: skip_unroll,
            jumps: vec![
                Jump {
                    block: unroll_body_id,
                    args: pre_params.clone(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // 3. `unroll_body(u_params...)`: 4 sequential copies of `header`'s body.
    let u_params: Vec<Value> = header_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let iv_base = u_params[info.iv_pos];
    let mut u_insts = Vec::new();

    let mut cur_params = u_params.clone();
    let mut last_vmap: HashMap<Value, Value> = HashMap::default();

    for lane in 0..UNROLL_FACTOR {
        let mut vmap: HashMap<Value, Value> = HashMap::with_capacity_and_hasher(
            header_params.len() + orig_insts.len(),
            Default::default(),
        );
        for (pos, &hp) in header_params.iter().enumerate() {
            vmap.insert(hp, cur_params[pos]);
        }
        let iv_lane = if lane == 0 {
            iv_base
        } else {
            let c_lane = push_inst(
                f,
                &mut u_insts,
                Type::Int(Bits::B64),
                Op::Constant(Constant::Int(lane)),
            );
            push_inst(
                f,
                &mut u_insts,
                Type::Int(Bits::B64),
                Op::Binary {
                    op: Binary::Add,
                    a: iv_base,
                    b: c_lane,
                    secret: false,
                },
            )
        };
        vmap.insert(info.iv_val, iv_lane);

        for (idx, inst) in orig_insts.iter().enumerate() {
            if idx == info.cond_inst {
                continue;
            }
            if idx == info.iv_next_inst && !iv_next_used_in_body {
                continue;
            }
            let mut op = inst.op.clone();
            op.rename(&|v| vmap.get(&v).copied().unwrap_or(v));
            let mut results = Vec::with_capacity(inst.results.len());
            for &r in &inst.results {
                let ty = f.types[r.0];
                let fresh = fresh_value(f, ty);
                vmap.insert(r, fresh);
                results.push(fresh);
            }
            u_insts.push(Instruction {
                results,
                op,
                at: inst.at,
            });
        }

        // Advance loop-carried params (except `iv_pos`, which stays `iv_base + lane`).
        for (pos, &barg) in back_args_orig.iter().enumerate() {
            if pos != info.iv_pos {
                cur_params[pos] = vmap.get(&barg).copied().unwrap_or(barg);
            }
        }
        if lane == UNROLL_FACTOR - 1 {
            last_vmap = vmap;
        }
    }

    let c4_step = push_inst(
        f,
        &mut u_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(UNROLL_FACTOR)),
    );
    let iv_step = push_inst(
        f,
        &mut u_insts,
        Type::Int(Bits::B64),
        Op::Binary {
            op: Binary::Add,
            a: iv_base,
            b: c4_step,
            secret: false,
        },
    );
    cur_params[info.iv_pos] = iv_step;
    last_vmap.insert(info.iv_next, iv_step);

    // Build `after_unroll` args: all `cur_params`, plus any extra exit values from lane 3.
    let mut after_pass_args = cur_params.clone();
    let mut after_param_types = header_param_types.clone();
    let mut exit_arg_source: Vec<usize> = Vec::with_capacity(exit_args_orig.len());
    for &ea in &exit_args_orig {
        let mapped = last_vmap
            .get(&ea)
            .copied()
            .unwrap_or_else(|| resolve_inv(ea));
        if let Some(pos) = after_pass_args.iter().position(|&v| v == mapped) {
            exit_arg_source.push(pos);
        } else {
            let pos = after_pass_args.len();
            after_pass_args.push(mapped);
            after_param_types.push(f.types[mapped.0]);
            exit_arg_source.push(pos);
        }
    }

    let u_done = push_inst(
        f,
        &mut u_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: unroll_limit,
            b: iv_step,
            secret: false,
        },
    );
    let unroll_block = Block {
        params: u_params,
        instructions: u_insts,
        end: End::Switch {
            on: u_done,
            jumps: vec![
                Jump {
                    block: unroll_body_id,
                    args: cur_params,
                },
                Jump {
                    block: after_unroll_id,
                    args: after_pass_args,
                },
            ],
        },
    };

    // 4. `after_unroll(after_params...)`.
    let after_params: Vec<Value> = after_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let after_iv = after_params[info.iv_pos];
    let after_loop_args: Vec<Value> = after_params[..header_params.len()].to_vec();
    let after_exit_args: Vec<Value> = exit_arg_source
        .iter()
        .map(|&pos| after_params[pos])
        .collect();

    let mut after_insts = Vec::new();
    let has_tail = push_inst(
        f,
        &mut after_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: after_iv,
            b: limit_val,
            secret: false,
        },
    );
    let after_block = Block {
        params: after_params,
        instructions: after_insts,
        end: End::Switch {
            on: has_tail,
            jumps: vec![
                Jump {
                    block: info.exit_block,
                    args: after_exit_args,
                },
                Jump {
                    block: header,
                    args: after_loop_args,
                },
            ],
        },
    };

    redirect_outside_preds(f, ctx, header, &[header], pre_check_id);
    f.blocks.push(pre_block);
    f.blocks.push(range_block);
    f.blocks.push(unroll_block);
    f.blocks.push(after_block);

    true
}

/// Unrolls a small pure 2-block early-exit counted loop (`header -> latch -> header`)
/// 4x with per-lane early-exit checks and a scalar tail loop.
fn try_unroll_two_block_early_exit(
    f: &mut Function,
    header: usize,
    latch: usize,
    loop_idx: usize,
    ctx: &mut UnrollCtx,
) -> bool {
    let h_block = &f.blocks[header];
    let l_block = &f.blocks[latch];

    if h_block.params.is_empty()
        || h_block.params.len() > MAX_LOOP_PARAMS
        || l_block.params.len() > MAX_LOOP_PARAMS
    {
        return false;
    }
    if ctx.pred_count(f, latch) != 1 {
        return false;
    }

    let End::Switch {
        on: early_cond,
        jumps: h_jumps,
    } = &h_block.end
    else {
        return false;
    };
    if h_jumps.len() != 2 {
        return false;
    }
    let (to_latch_idx, early_exit_idx) =
        match (h_jumps[0].block == latch, h_jumps[1].block == latch) {
            (true, false) => (0, 1),
            (false, true) => (1, 0),
            _ => return false,
        };
    let early_exit_block = h_jumps[early_exit_idx].block;
    if early_exit_block == header || early_exit_block == latch {
        return false;
    }

    let End::Switch {
        on: cont_cond,
        jumps: l_jumps,
    } = &l_block.end
    else {
        return false;
    };
    if l_jumps.len() != 2 {
        return false;
    }
    let (back_idx, normal_exit_idx) = match (l_jumps[0].block == header, l_jumps[1].block == header)
    {
        (true, false) => (0, 1),
        (false, true) => (1, 0),
        _ => return false,
    };
    let normal_exit_block = l_jumps[normal_exit_idx].block;
    if normal_exit_block == header || normal_exit_block == latch {
        return false;
    }

    if !h_block
        .instructions
        .iter()
        .all(|i| is_pure_unrollable(&i.op))
        || !l_block
            .instructions
            .iter()
            .all(|i| is_pure_unrollable(&i.op))
    {
        return false;
    }
    let total_insts = h_block.instructions.len() + l_block.instructions.len();
    if total_insts > MAX_UNROLL_INSTS {
        return false;
    }

    let consts = &ctx.consts;
    let defs = &ctx.defs;

    let Some((cb, Some(cond_inst))) = defs[cont_cond.0] else {
        return false;
    };
    if cb != latch {
        return false;
    }
    let Op::Compare {
        op: cmp_op,
        a: cmp_a,
        b: cmp_b,
        secret: false,
    } = l_block.instructions[cond_inst].op
    else {
        return false;
    };
    let candidates: Vec<(Value, Value)> = match (cmp_op, back_idx) {
        (Compare::LessU, 1) => vec![(cmp_a, cmp_b)],
        (Compare::Equal, 0) => vec![(cmp_a, cmp_b), (cmp_b, cmp_a)],
        _ => return false,
    };

    let back_jump = &l_jumps[back_idx];
    let is_loop_invariant = |v: Value| -> bool {
        match defs[v.0] {
            Some((b, _)) if b != header && b != latch => true,
            Some((b, None)) if b == header => h_block
                .params
                .iter()
                .position(|&p| p == v)
                .is_some_and(|pos| back_jump.args[pos] == v),
            _ => false,
        }
    };

    let mut matched = None;
    for (iv_next, limit) in candidates {
        if f.types[iv_next.0] != Type::Int(Bits::B64) || f.types[limit.0] != Type::Int(Bits::B64) {
            continue;
        }
        if !is_loop_invariant(limit) {
            continue;
        }
        let Some((iv_b, Some(iv_next_inst))) = defs[iv_next.0] else {
            continue;
        };
        if iv_b != header && iv_b != latch {
            continue;
        }
        let Op::Binary {
            op: Binary::Add,
            a: add_a,
            b: add_b,
            secret: false,
        } = f.blocks[iv_b].instructions[iv_next_inst].op
        else {
            continue;
        };
        let iv_val = if consts[add_b.0] == Some(1) {
            add_a
        } else if consts[add_a.0] == Some(1) {
            add_b
        } else {
            continue;
        };
        let Some(iv_pos) = h_block.params.iter().position(|&p| p == iv_val) else {
            continue;
        };
        if back_jump.args[iv_pos] != iv_next {
            continue;
        }
        matched = Some((iv_pos, iv_val, iv_next, iv_b, iv_next_inst, limit));
        break;
    }
    let Some((iv_pos, iv_val, iv_next, iv_b, iv_next_inst, limit)) = matched else {
        return false;
    };

    let body_non_const = h_block
        .instructions
        .iter()
        .enumerate()
        .filter(|&(idx, i)| {
            !(iv_b == header && idx == iv_next_inst) && !matches!(i.op, Op::Constant(_))
        })
        .count()
        + l_block
            .instructions
            .iter()
            .enumerate()
            .filter(|&(idx, i)| {
                idx != cond_inst
                    && !(iv_b == latch && idx == iv_next_inst)
                    && !matches!(i.op, Op::Constant(_))
            })
            .count();
    if body_non_const == 0 || body_non_const > MAX_UNROLL_NON_CONST {
        return false;
    }

    // Allow externally-used values defined in `header` or `latch` only if every
    // such value is a pure `Op::Constant(_)` (which we hoist into `pre_check`,
    // which dominates every block that `header` dominated).
    let external = &ctx.ext_uses[loop_idx];
    let mut external_consts: Vec<(Value, Type, Op)> = Vec::with_capacity(external.len());
    for &v in external {
        let Some((b, Some(i))) = defs[v.0] else {
            return false;
        };
        let op = &f.blocks[b].instructions[i].op;
        if !matches!(op, Op::Constant(_)) {
            return false;
        }
        external_consts.push((v, f.types[v.0], op.clone()));
    }

    let early_cond = *early_cond;
    let header_params = f.blocks[header].params.clone();
    let header_param_types: Vec<Type> = header_params.iter().map(|v| f.types[v.0]).collect();
    let latch_params = f.blocks[latch].params.clone();
    let h_insts_orig = f.blocks[header].instructions.clone();
    let l_insts_orig = f.blocks[latch].instructions.clone();
    let (to_latch_args_orig, early_exit_args_orig) = match &f.blocks[header].end {
        End::Switch { jumps, .. } => (
            jumps[to_latch_idx].args.clone(),
            jumps[early_exit_idx].args.clone(),
        ),
        _ => unreachable!(),
    };
    let (back_args_orig, normal_exit_args_orig) = match &f.blocks[latch].end {
        End::Switch { jumps, .. } => (
            jumps[back_idx].args.clone(),
            jumps[normal_exit_idx].args.clone(),
        ),
        _ => unreachable!(),
    };

    let cont_cond = *cont_cond;
    let cond_used_elsewhere = h_insts_orig
        .iter()
        .any(|i| i.op.operands().any(|u| u == cont_cond))
        || l_insts_orig
            .iter()
            .any(|i| i.op.operands().any(|u| u == cont_cond))
        || to_latch_args_orig.contains(&cont_cond)
        || early_exit_args_orig.contains(&cont_cond)
        || back_args_orig.contains(&cont_cond)
        || normal_exit_args_orig.contains(&cont_cond);
    if cond_used_elsewhere {
        return false;
    }

    let iv_next_used_elsewhere = h_insts_orig
        .iter()
        .any(|i| i.op.operands().any(|u| u == iv_next))
        || l_insts_orig
            .iter()
            .enumerate()
            .any(|(idx, i)| idx != cond_inst && i.op.operands().any(|u| u == iv_next))
        || to_latch_args_orig.contains(&iv_next)
        || early_exit_args_orig.contains(&iv_next)
        || back_args_orig
            .iter()
            .enumerate()
            .any(|(pos, &u)| pos != iv_pos && u == iv_next);

    // New blocks:
    //   pre_check
    //   range_check
    //   u_blocks[0] (header_0 -> early / u_blocks[1])
    //   u_blocks[1] (latch_0 + header_1 -> early / u_blocks[2])
    //   u_blocks[2] (latch_1 + header_2 -> early / u_blocks[3])
    //   u_blocks[3] (latch_2 + header_3 -> early / u_latch3)
    //   u_latch3    (latch_3 + step 4 + done -> u_blocks[0] / after_unroll)
    //   after_unroll (has_tail -> header / normal_exit)
    let pre_check_id = f.blocks.len();
    let range_check_id = pre_check_id + 1;
    let u0_id = pre_check_id + 2;
    let u1_id = pre_check_id + 3;
    let u2_id = pre_check_id + 4;
    let u3_id = pre_check_id + 5;
    let u_latch3_id = pre_check_id + 6;
    let after_unroll_id = pre_check_id + 7;
    let lane_ids = [u0_id, u1_id, u2_id, u3_id];

    // 1. `pre_check(pre_params...)`.
    let pre_params: Vec<Value> = header_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let resolve_inv = |v: Value| -> Value {
        if let Some(pos) = header_params.iter().position(|&p| p == v) {
            pre_params[pos]
        } else {
            v
        }
    };
    let limit_val = resolve_inv(limit);
    let iv_init = pre_params[iv_pos];

    let mut pre_insts = Vec::new();
    if !external_consts.is_empty() {
        let mut ext_map: HashMap<Value, Value> =
            HashMap::with_capacity_and_hasher(external_consts.len(), Default::default());
        for (old_v, ty, op) in external_consts {
            let hoisted_c = push_inst(f, &mut pre_insts, ty, op);
            ext_map.insert(old_v, hoisted_c);
        }
        let by = |v: Value| ext_map.get(&v).copied().unwrap_or(v);
        for &b in &ctx.ext_user_blocks[loop_idx] {
            for inst in &mut f.blocks[b].instructions {
                inst.op.rename(&by);
            }
            graph::rename_end(&mut f.blocks[b].end, &by);
        }
    }
    let c4_pre = push_inst(
        f,
        &mut pre_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(UNROLL_FACTOR)),
    );
    let too_small = push_inst(
        f,
        &mut pre_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: limit_val,
            b: c4_pre,
            secret: false,
        },
    );
    let pre_block = Block {
        params: pre_params.clone(),
        instructions: pre_insts,
        end: End::Switch {
            on: too_small,
            jumps: vec![
                Jump {
                    block: range_check_id,
                    args: Vec::new(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // 2. `range_check()`.
    let mut range_insts = Vec::new();
    let c4_range = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(UNROLL_FACTOR)),
    );
    let unroll_limit = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B64),
        Op::Binary {
            op: Binary::Sub,
            a: limit_val,
            b: c4_range,
            secret: false,
        },
    );
    let skip_unroll = push_inst(
        f,
        &mut range_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: unroll_limit,
            b: iv_init,
            secret: false,
        },
    );
    let range_block = Block {
        params: Vec::new(),
        instructions: range_insts,
        end: End::Switch {
            on: skip_unroll,
            jumps: vec![
                Jump {
                    block: u0_id,
                    args: pre_params.clone(),
                },
                Jump {
                    block: header,
                    args: pre_params.clone(),
                },
            ],
        },
    };

    // 3. Emit `u0`, `u1`, `u2`, `u3`, `u_latch3`.
    // Because `u0` dominates `u1` dominates `u2` dominates `u3` dominates `u_latch3`,
    // all values computed in earlier lanes are directly in scope in later lanes
    // without needing block parameters on `u1..u3` or `u_latch3`!
    let u0_params: Vec<Value> = header_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let iv_base = u0_params[iv_pos];
    let mut cur_params = u0_params.clone();
    let mut prev_vmap: HashMap<Value, Value> = HashMap::default();
    let mut lane_blocks: Vec<Block> = Vec::with_capacity(4);

    for lane in 0..UNROLL_FACTOR {
        let mut insts = Vec::new();

        // For lane > 0, first emit the previous lane's `latch` instructions.
        if lane > 0 {
            for (lp_i, &lp_val) in latch_params.iter().enumerate() {
                let arg = to_latch_args_orig[lp_i];
                let mapped = prev_vmap.get(&arg).copied().unwrap_or(arg);
                prev_vmap.insert(lp_val, mapped);
            }
            for (idx, inst) in l_insts_orig.iter().enumerate() {
                if idx == cond_inst {
                    continue;
                }
                if iv_b == latch && idx == iv_next_inst && !iv_next_used_elsewhere {
                    continue;
                }
                let mut op = inst.op.clone();
                op.rename(&|v| prev_vmap.get(&v).copied().unwrap_or(v));
                let mut results = Vec::with_capacity(inst.results.len());
                for &r in &inst.results {
                    let ty = f.types[r.0];
                    let fresh = fresh_value(f, ty);
                    prev_vmap.insert(r, fresh);
                    results.push(fresh);
                }
                insts.push(Instruction {
                    results,
                    op,
                    at: inst.at,
                });
            }
            for (pos, &barg) in back_args_orig.iter().enumerate() {
                if pos != iv_pos {
                    cur_params[pos] = prev_vmap.get(&barg).copied().unwrap_or(barg);
                }
            }
        }

        // Now emit `header` for `lane`.
        let mut vmap: HashMap<Value, Value> = HashMap::with_capacity_and_hasher(
            header_params.len() + h_insts_orig.len(),
            Default::default(),
        );
        for (pos, &hp) in header_params.iter().enumerate() {
            vmap.insert(hp, cur_params[pos]);
        }
        let iv_lane = if lane == 0 {
            iv_base
        } else {
            let c_lane = push_inst(
                f,
                &mut insts,
                Type::Int(Bits::B64),
                Op::Constant(Constant::Int(lane)),
            );
            push_inst(
                f,
                &mut insts,
                Type::Int(Bits::B64),
                Op::Binary {
                    op: Binary::Add,
                    a: iv_base,
                    b: c_lane,
                    secret: false,
                },
            )
        };
        vmap.insert(iv_val, iv_lane);

        for (idx, inst) in h_insts_orig.iter().enumerate() {
            if iv_b == header && idx == iv_next_inst && !iv_next_used_elsewhere {
                continue;
            }
            let mut op = inst.op.clone();
            op.rename(&|v| vmap.get(&v).copied().unwrap_or(v));
            let mut results = Vec::with_capacity(inst.results.len());
            for &r in &inst.results {
                let ty = f.types[r.0];
                let fresh = fresh_value(f, ty);
                vmap.insert(r, fresh);
                results.push(fresh);
            }
            insts.push(Instruction {
                results,
                op,
                at: inst.at,
            });
        }

        let mapped_early_cond = vmap.get(&early_cond).copied().unwrap_or(early_cond);
        let mapped_early_args: Vec<Value> = early_exit_args_orig
            .iter()
            .map(|&v| vmap.get(&v).copied().unwrap_or_else(|| resolve_inv(v)))
            .collect();
        let next_block = if lane + 1 < UNROLL_FACTOR {
            lane_ids[(lane + 1) as usize]
        } else {
            u_latch3_id
        };
        let mut sw_jumps = vec![
            Jump {
                block: 0,
                args: Vec::new(),
            },
            Jump {
                block: 0,
                args: Vec::new(),
            },
        ];
        sw_jumps[to_latch_idx] = Jump {
            block: next_block,
            args: Vec::new(),
        };
        sw_jumps[early_exit_idx] = Jump {
            block: early_exit_block,
            args: mapped_early_args,
        };

        lane_blocks.push(Block {
            params: if lane == 0 {
                u0_params.clone()
            } else {
                Vec::new()
            },
            instructions: insts,
            end: End::Switch {
                on: mapped_early_cond,
                jumps: sw_jumps,
            },
        });
        prev_vmap = vmap;
    }

    // 4. Emit `u_latch3`: lane 3's latch + `iv_step = iv_base + 4` + loop test.
    let mut l3_insts = Vec::new();
    for (lp_i, &lp_val) in latch_params.iter().enumerate() {
        let arg = to_latch_args_orig[lp_i];
        let mapped = prev_vmap.get(&arg).copied().unwrap_or(arg);
        prev_vmap.insert(lp_val, mapped);
    }
    for (idx, inst) in l_insts_orig.iter().enumerate() {
        if idx == cond_inst {
            continue;
        }
        if iv_b == latch && idx == iv_next_inst && !iv_next_used_elsewhere {
            continue;
        }
        let mut op = inst.op.clone();
        op.rename(&|v| prev_vmap.get(&v).copied().unwrap_or(v));
        let mut results = Vec::with_capacity(inst.results.len());
        for &r in &inst.results {
            let ty = f.types[r.0];
            let fresh = fresh_value(f, ty);
            prev_vmap.insert(r, fresh);
            results.push(fresh);
        }
        l3_insts.push(Instruction {
            results,
            op,
            at: inst.at,
        });
    }
    for (pos, &barg) in back_args_orig.iter().enumerate() {
        if pos != iv_pos {
            cur_params[pos] = prev_vmap.get(&barg).copied().unwrap_or(barg);
        }
    }
    let c4_step = push_inst(
        f,
        &mut l3_insts,
        Type::Int(Bits::B64),
        Op::Constant(Constant::Int(UNROLL_FACTOR)),
    );
    let iv_step = push_inst(
        f,
        &mut l3_insts,
        Type::Int(Bits::B64),
        Op::Binary {
            op: Binary::Add,
            a: iv_base,
            b: c4_step,
            secret: false,
        },
    );
    cur_params[iv_pos] = iv_step;
    prev_vmap.insert(iv_next, iv_step);

    let mut after_pass_args = cur_params.clone();
    let mut after_param_types = header_param_types.clone();
    let mut exit_arg_source: Vec<usize> = Vec::with_capacity(normal_exit_args_orig.len());
    for &ea in &normal_exit_args_orig {
        let mapped = prev_vmap
            .get(&ea)
            .copied()
            .unwrap_or_else(|| resolve_inv(ea));
        if let Some(pos) = after_pass_args.iter().position(|&v| v == mapped) {
            exit_arg_source.push(pos);
        } else {
            let pos = after_pass_args.len();
            after_pass_args.push(mapped);
            after_param_types.push(f.types[mapped.0]);
            exit_arg_source.push(pos);
        }
    }

    let l3_done = push_inst(
        f,
        &mut l3_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: unroll_limit,
            b: iv_step,
            secret: false,
        },
    );
    let u_latch3_block = Block {
        params: Vec::new(),
        instructions: l3_insts,
        end: End::Switch {
            on: l3_done,
            jumps: vec![
                Jump {
                    block: u0_id,
                    args: cur_params,
                },
                Jump {
                    block: after_unroll_id,
                    args: after_pass_args,
                },
            ],
        },
    };

    // 5. `after_unroll(after_params...)`.
    let after_params: Vec<Value> = after_param_types
        .iter()
        .map(|&ty| fresh_value(f, ty))
        .collect();
    let after_iv = after_params[iv_pos];
    let after_loop_args: Vec<Value> = after_params[..header_params.len()].to_vec();
    let after_exit_args: Vec<Value> = exit_arg_source
        .iter()
        .map(|&pos| after_params[pos])
        .collect();

    let mut after_insts = Vec::new();
    let has_tail = push_inst(
        f,
        &mut after_insts,
        Type::Int(Bits::B8),
        Op::Compare {
            op: Compare::LessU,
            a: after_iv,
            b: limit_val,
            secret: false,
        },
    );
    let after_block = Block {
        params: after_params,
        instructions: after_insts,
        end: End::Switch {
            on: has_tail,
            jumps: vec![
                Jump {
                    block: normal_exit_block,
                    args: after_exit_args,
                },
                Jump {
                    block: header,
                    args: after_loop_args,
                },
            ],
        },
    };

    redirect_outside_preds(f, ctx, header, &[header, latch], pre_check_id);
    f.blocks.push(pre_block);
    f.blocks.push(range_block);
    f.blocks.extend(lane_blocks);
    f.blocks.push(u_latch3_block);
    f.blocks.push(after_block);

    true
}
