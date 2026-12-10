//! The sixth pass over the scalar form: loop-invariant instructions are
//! hoisted out of natural loops to their preheaders.
//!
//! Natural loops are found from backedges whose targets dominate their
//! sources, grouped by header, and processed innermost-first so an
//! instruction hoisted from an inner loop can be hoisted out of enclosing
//! loops as well. Only provably pure, non-trapping instructions (and
//! header-only loads in loops that contain no stores, calls, or system calls)
//! whose operands are all defined outside the loop or themselves hoisted are
//! moved. Division and remainder instructions are never hoisted, as a loop
//! may execute zero times or only guard a division on a condition inside the
//! loop.

use crate::hash::{Map as HashMap, Set as HashSet};

use super::common::dominated;
use super::eval::{self, mask};
use super::graph::{self, jumps, jumps_mut};
use super::{
    Binary, Bits, Block, Constant, End, Function, Instruction, Jump, Op, Place, Program, Type,
    Value,
};

/// The program with provably pure, non-trapping loop-invariant instructions
/// hoisted before each natural loop's header, and affine induction-variable
/// expressions strength-reduced to loop-carried increments.
pub fn hoist(program: Program) -> Program {
    Program {
        data: program.data,
        functions: program.functions.into_iter().map(hoisted).collect(),
        main: program.main,
    }
}

/// Whether `op` is pure and total (cannot trap or perform side effects on any
/// input), so it may be hoisted out of any block in a loop or speculated in an
/// if-converted arm even when the block is conditional.
pub(super) fn safe_pure(op: &Op) -> bool {
    if op.is_secret() {
        return false;
    }
    match op {
        Op::Binary {
            op: Binary::DivU | Binary::DivS | Binary::RemU | Binary::RemS,
            ..
        } => false,
        Op::Constant(_)
        | Op::Binary { .. }
        | Op::Compare { .. }
        | Op::Overflows { .. }
        | Op::FloatBinary { .. }
        | Op::FloatFused { .. }
        | Op::VectorFloatFused { .. }
        | Op::FloatNegate(_)
        | Op::Swizzle { .. }
        | Op::FloatSqrt(_)
        | Op::FloatRound { .. }
        | Op::FloatBits(_)
        | Op::FloatFromBits(_)
        | Op::FloatCompare { .. }
        | Op::FloatFromInt { .. }
        | Op::IntFromFloat { .. }
        | Op::FloatResize(_)
        | Op::VectorBinary { .. }
        | Op::VectorFloatBinary { .. }
        | Op::VectorCompare { .. }
        | Op::VectorFloatCompare { .. }
        | Op::VectorChoose { .. }
        | Op::VectorSplat(_)
        | Op::VectorExtract { .. }
        | Op::VectorInsert { .. }
        | Op::VectorSum(_)
        | Op::VectorFirstSet(_)
        | Op::Widen { .. }
        | Op::Narrow(_)
        | Op::Choose { .. } => true,
        Op::Frame { .. }
        | Op::Load { .. }
        | Op::Store { .. }
        | Op::Call { .. }
        | Op::System { .. } => false,
    }
}

/// Whether `op` may trap or have an observable effect, so a `Load` later in
/// the loop header must not be hoisted past it.
fn may_trap(op: &Op) -> bool {
    matches!(
        op,
        Op::Binary {
            op: Binary::DivU | Binary::DivS | Binary::RemU | Binary::RemS,
            ..
        } | Op::Load { .. }
            | Op::Store { .. }
            | Op::Call { .. }
            | Op::System { .. }
    )
}

struct NaturalLoop {
    header: usize,
    body: Vec<usize>,
}

struct LoopInfo {
    loops: Vec<NaturalLoop>,
    parent_loop: Vec<Option<usize>>,
    all_preds: Vec<Vec<usize>>,
    dom_in: Vec<usize>,
    dom_out: Vec<usize>,
    rpo_pos: Vec<usize>,
    loop_stamp: Vec<u32>,
    stamp: u32,
}

impl LoopInfo {
    fn dominates(&self, a: usize, b: usize) -> bool {
        self.dom_in[a] != 0
            && self.dom_in[b] != 0
            && self.dom_in[a] <= self.dom_in[b]
            && self.dom_out[b] <= self.dom_out[a]
    }
}

/// Discovers all reducible natural loops in `f`, sorted outermost-first so
/// iterating in reverse visits loops innermost-first. Returns `None` if `f`
/// has no reducible natural loops.
fn find_loops(f: &Function) -> Option<LoopInfo> {
    let n = f.blocks.len();
    if n <= 1 {
        return None;
    }
    let order = graph::reverse_postorder(f);
    let mut rpo_pos = vec![usize::MAX; n];
    for (pos, &b) in order.iter().enumerate() {
        rpo_pos[b] = pos;
    }
    // Fast exit: most functions have no loops at all.
    let has_backedge = order.iter().any(|&b| {
        jumps(&f.blocks[b].end)
            .iter()
            .any(|j| rpo_pos[j.block] <= rpo_pos[b])
    });
    if !has_backedge {
        return None;
    }

    let children = dominated(f);
    let mut dom_in = vec![0usize; n];
    let mut dom_out = vec![0usize; n];
    let mut dom_depth = vec![0usize; n];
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
    let dominates = |a: usize, b: usize| {
        dom_in[a] != 0 && dom_in[b] != 0 && dom_in[a] <= dom_in[b] && dom_out[b] <= dom_out[a]
    };

    // Group natural loop backedges by header (skipping block 0, which holds
    // function parameters and has no outside predecessor).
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
        return None;
    }

    // Build deduplicated predecessor lists: reachable predecessors for loop
    // discovery, and all predecessors (including unreachable blocks) so
    // well-formedness is preserved on every block in the function.
    let mut reach_preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut all_preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, block) in f.blocks.iter().enumerate() {
        let reachable = dom_in[b] != 0;
        for j in jumps(&block.end) {
            let to = j.block;
            if all_preds[to].last() != Some(&b) {
                all_preds[to].push(b);
            }
            if reachable && reach_preds[to].last() != Some(&b) {
                reach_preds[to].push(b);
            }
        }
    }

    // Discover natural loop bodies; skip any irreducible loop whose body
    // contains a block not dominated by its header.
    let mut loop_stamp = vec![0u32; n];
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
            if !dominates(h, cur) {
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
        return None;
    }

    // Sort outermost-first to build the loop nesting tree, then callers
    // process in reverse (innermost-first).
    loops.sort_by_key(|l| (dom_depth[l.header], rpo_pos[l.header]));
    let mut block_loop: Vec<Option<usize>> = vec![None; n];
    let mut parent_loop: Vec<Option<usize>> = vec![None; loops.len()];
    for (i, l) in loops.iter().enumerate() {
        parent_loop[i] = block_loop[l.header];
        for &b in &l.body {
            block_loop[b] = Some(i);
        }
    }

    Some(LoopInfo {
        loops,
        parent_loop,
        all_preds,
        dom_in,
        dom_out,
        rpo_pos,
        loop_stamp,
        stamp,
    })
}

/// Whether the unique outside predecessor of a loop header can be reused as
/// its preheader directly without creating a new block.
fn can_reuse_preheader(f: &Function, dom_in: &[usize], outside_preds: &[usize]) -> bool {
    outside_preds.len() == 1
        && dom_in[outside_preds[0]] != 0
        && matches!(f.blocks[outside_preds[0]].end, End::Jump(_))
}

/// Places `hoisted_insts` into the loop's preheader (reusing the unique
/// outside predecessor if possible, otherwise creating a new preheader block).
/// Returns `(preheader_block, added_param_count)`.
fn place_in_preheader(
    f: &mut Function,
    info: &mut LoopInfo,
    loop_idx: usize,
    outside_preds: &[usize],
    hoisted_insts: Vec<Instruction>,
    rpo_key: &mut Vec<(usize, usize)>,
    next_sub: &mut usize,
) -> (usize, usize) {
    let header = info.loops[loop_idx].header;
    if can_reuse_preheader(f, &info.dom_in, outside_preds) {
        let preheader = outside_preds[0];
        f.blocks[preheader].instructions.extend(hoisted_insts);
        return (preheader, 0);
    }

    let preheader = f.blocks.len();
    let outside_jumps: usize = outside_preds
        .iter()
        .map(|&p| {
            jumps(&f.blocks[p].end)
                .iter()
                .filter(|j| j.block == header)
                .count()
        })
        .sum();
    let (block, added_params) = if outside_jumps == 1 {
        let mut forwarded_args = Vec::new();
        for j in jumps_mut(&mut f.blocks[outside_preds[0]].end) {
            if j.block == header {
                j.block = preheader;
                forwarded_args = std::mem::take(&mut j.args);
                break;
            }
        }
        (
            Block {
                params: Vec::new(),
                instructions: hoisted_insts,
                end: End::Jump(Jump {
                    block: header,
                    args: forwarded_args,
                }),
            },
            0,
        )
    } else {
        let mut p_params = Vec::with_capacity(f.blocks[header].params.len());
        for &hp in &f.blocks[header].params {
            let v = Value(f.types.len());
            f.types.push(f.types[hp.0]);
            p_params.push(v);
        }
        let added = p_params.len();
        for &p in outside_preds {
            for j in jumps_mut(&mut f.blocks[p].end) {
                if j.block == header {
                    j.block = preheader;
                }
            }
        }
        (
            Block {
                params: p_params.clone(),
                instructions: hoisted_insts,
                end: End::Jump(Jump {
                    block: header,
                    args: p_params,
                }),
            },
            added,
        )
    };
    f.blocks.push(block);
    info.dom_in.push(info.dom_in[header]);
    info.dom_out.push(info.dom_out[header]);
    info.loop_stamp.push(0);
    rpo_key.push((info.rpo_pos[header], *next_sub));
    *next_sub += 1;

    // The new preheader lives inside every enclosing outer loop.
    let mut cur = info.parent_loop[loop_idx];
    while let Some(outer) = cur {
        info.loops[outer].body.push(preheader);
        cur = info.parent_loop[outer];
    }
    (preheader, added_params)
}

/// Whether `v` is provably an address into immutable `Program::data` (a
/// `Constant::Data` or a chain of `Add(Address, _)` offsets from one).
fn is_readonly_data(f: &Function, def_inst: &[Option<(usize, usize)>], mut v: Value) -> bool {
    for _ in 0..8 {
        let Some((b, idx)) = def_inst[v.0] else {
            return false;
        };
        match f.blocks[b].instructions[idx].op {
            Op::Constant(Constant::Data(_)) => return true,
            Op::Binary {
                op: Binary::Add, a, ..
            } if f.types[a.0] == Type::Address => {
                v = a;
            }
            _ => return false,
        }
    }
    false
}

/// Hoists pure loop-invariant instructions and safe header-only loads out of
/// natural loops in `f`. Returns `true` if `f` contains any reducible natural
/// loops.
pub(super) fn hoist_invariants(f: &mut Function) -> bool {
    let Some(mut info) = find_loops(f) else {
        return false;
    };

    // Map each SSA value to its defining block and single-result instruction.
    let mut def_block = vec![0usize; f.types.len()];
    let mut def_inst: Vec<Option<(usize, usize)>> = vec![None; f.types.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        for &p in &block.params {
            def_block[p.0] = b;
        }
        for (idx, inst) in block.instructions.iter().enumerate() {
            for &r in &inst.results {
                def_block[r.0] = b;
            }
            if let [r] = inst.results[..] {
                def_inst[r.0] = Some((b, idx));
            }
        }
    }

    // Topological sort key for blocks in a loop body: original blocks get
    // `(rpo_pos[b], usize::MAX)`, while newly created preheaders for `header`
    // get `(rpo_pos[header], sub)` so they sort right before `header`.
    let mut rpo_key: Vec<(usize, usize)> = info.rpo_pos.iter().map(|&p| (p, usize::MAX)).collect();
    let mut next_sub = 0usize;
    let mut hoist_stamp = vec![0u32; f.types.len()];

    for i in (0..info.loops.len()).rev() {
        let header = info.loops[i].header;
        info.stamp += 1;
        let stamp = info.stamp;
        for &b in &info.loops[i].body {
            info.loop_stamp[b] = stamp;
        }

        // Collect all outside predecessors of `header`.
        let outside_preds: Vec<usize> = info.all_preds[header]
            .iter()
            .copied()
            .filter(|&p| info.loop_stamp[p] != stamp)
            .collect();
        if outside_preds.is_empty() {
            continue;
        }

        // Sort body blocks in topological (RPO) order so one forward pass
        // finds all transitively invariant instructions in dependency order.
        info.loops[i].body.sort_by_key(|&b| rpo_key[b]);

        let has_writes = info.loops[i].body.iter().any(|&b| {
            f.blocks[b].instructions.iter().any(|inst| {
                matches!(
                    inst.op,
                    Op::Store { .. } | Op::Call { .. } | Op::System { .. }
                )
            })
        });

        let mut to_hoist: Vec<(usize, usize)> = Vec::new();
        let mut has_non_constant = false;
        for &b in &info.loops[i].body {
            let mut seen_trapping = false;
            for (idx, inst) in f.blocks[b].instructions.iter().enumerate() {
                let hoistable = if safe_pure(&inst.op) {
                    true
                } else if let Op::Load { address, .. } = &inst.op {
                    b == header
                        && !seen_trapping
                        && (!has_writes || is_readonly_data(f, &def_inst, *address))
                } else {
                    false
                };
                let invariant = hoistable
                    && inst.op.operands().all(|v| {
                        let def = def_block[v.0];
                        info.loop_stamp[def] != stamp || hoist_stamp[v.0] == stamp
                    });
                if invariant {
                    if !matches!(inst.op, Op::Constant(_)) {
                        has_non_constant = true;
                    }
                    for &r in &inst.results {
                        hoist_stamp[r.0] = stamp;
                    }
                    to_hoist.push((b, idx));
                } else if b == header && may_trap(&inst.op) {
                    seen_trapping = true;
                }
            }
        }
        if !has_non_constant {
            continue;
        }

        // Extract hoisted instructions in dependency order.
        let mut hoisted_insts: Vec<Instruction> = Vec::with_capacity(to_hoist.len());
        let mut cursor = 0;
        while cursor < to_hoist.len() {
            let b = to_hoist[cursor].0;
            let start = cursor;
            while cursor < to_hoist.len() && to_hoist[cursor].0 == b {
                cursor += 1;
            }
            let indices = &to_hoist[start..cursor];
            let mut next = 0;
            let old = std::mem::take(&mut f.blocks[b].instructions);
            let mut kept = Vec::with_capacity(old.len() - indices.len());
            for (idx, inst) in old.into_iter().enumerate() {
                if next < indices.len() && indices[next].1 == idx {
                    hoisted_insts.push(inst);
                    next += 1;
                } else {
                    if let [r] = inst.results[..] {
                        def_inst[r.0] = Some((b, kept.len()));
                    }
                    kept.push(inst);
                }
            }
            f.blocks[b].instructions = kept;
        }

        let results: Vec<Value> = hoisted_insts
            .iter()
            .flat_map(|inst| inst.results.iter().copied())
            .collect();
        let pre_len = if can_reuse_preheader(f, &info.dom_in, &outside_preds) {
            f.blocks[outside_preds[0]].instructions.len()
        } else {
            0
        };
        let (preheader, added_params) = place_in_preheader(
            f,
            &mut info,
            i,
            &outside_preds,
            hoisted_insts,
            &mut rpo_key,
            &mut next_sub,
        );
        for r in results {
            def_block[r.0] = preheader;
        }
        for (offset, inst) in f.blocks[preheader].instructions[pre_len..]
            .iter()
            .enumerate()
        {
            if let [r] = inst.results[..] {
                def_inst[r.0] = Some((preheader, pre_len + offset));
            }
        }
        for _ in 0..added_params {
            def_block.push(preheader);
            def_inst.push(None);
            hoist_stamp.push(0);
        }
    }

    true
}

/// Maximum number of strength-reduced induction variables added to a single
/// loop header, bounding register pressure in large loops.
const MAX_SR_PER_LOOP: usize = 4;

/// Affine multiplier relative to a basic induction variable, exact modulo
/// `2^bits`.
#[derive(Clone, Copy, Debug)]
enum Scale {
    /// Constant multiplier `c` (already masked to `bits`). `1` is `+iv`,
    /// `mask(bits)` is `-iv`.
    Const(u64),
    /// Loop-invariant runtime value `val` scaled by constant `factor` (masked
    /// to `bits`).
    Var { val: Value, factor: u64 },
}

impl Scale {
    fn negate(self, m: u64) -> Scale {
        match self {
            Scale::Const(c) => Scale::Const(0u64.wrapping_sub(c) & m),
            Scale::Var { val, factor } => Scale::Var {
                val,
                factor: 0u64.wrapping_sub(factor) & m,
            },
        }
    }

    fn mul_const(self, k: u64, m: u64) -> Scale {
        match self {
            Scale::Const(c) => Scale::Const(c.wrapping_mul(k) & m),
            Scale::Var { val, factor } => Scale::Var {
                val,
                factor: factor.wrapping_mul(k) & m,
            },
        }
    }

    fn mul_var(self, val: Value) -> Option<Scale> {
        match self {
            Scale::Const(c) => Some(Scale::Var { val, factor: c }),
            Scale::Var { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Affine {
    biv: usize,
    ty: Type,
    scale: Scale,
    ops_count: u32,
    has_mul: bool,
}

struct Biv {
    param_idx: usize,
    val: Value,
    bits: Bits,
    is_sub: bool,
    step_val: Value,
    step_const: Option<u64>,
    updates_edge: Vec<bool>,
}

enum StepOp {
    Const(u64),
    Val(Value),
}

enum Delta {
    Zero,
    Step { is_sub: bool, operand: StepOp },
}

/// Emits a `Constant::Int(n)` of integer width `bits` into `insts`, updating
/// `f.types` and `const_int`.
fn emit_const_int(
    f: &mut Function,
    insts: &mut Vec<Instruction>,
    const_int: &mut Vec<Option<u64>>,
    bits: Bits,
    n: u64,
) -> Value {
    let masked = n & mask(bits);
    let v = Value(f.types.len());
    f.types.push(Type::Int(bits));
    const_int.push(Some(masked));
    insts.push(Instruction {
        results: vec![v],
        op: Op::Constant(Constant::Int(masked)),
        at: Place::NONE,
    });
    v
}

/// Emits a pure `Op::Binary` into `insts`, folding constant-constant pairs and
/// trivial identities (`+ 0`, `- 0`, `* 1`, `* 0`, `<< 0`) so `hoist` never
/// leaves unfolded constant arithmetic.
#[allow(clippy::too_many_arguments)]
fn emit_binary(
    f: &mut Function,
    insts: &mut Vec<Instruction>,
    const_int: &mut Vec<Option<u64>>,
    op: Binary,
    a: Value,
    b: Value,
    ty: Type,
    at: Place,
) -> Value {
    match ty {
        Type::Int(bits) => {
            if let (Some(x), Some(y)) = (const_int[a.0], const_int[b.0]) {
                let ans = eval::binary(op, bits, x, y);
                return emit_const_int(f, insts, const_int, bits, ans);
            }
            match op {
                Binary::Add => {
                    if const_int[b.0] == Some(0) {
                        return a;
                    }
                    if const_int[a.0] == Some(0) {
                        return b;
                    }
                }
                Binary::Sub if const_int[b.0] == Some(0) => {
                    return a;
                }
                Binary::Mul => {
                    if const_int[b.0] == Some(1) {
                        return a;
                    }
                    if const_int[a.0] == Some(1) {
                        return b;
                    }
                    if const_int[a.0] == Some(0) || const_int[b.0] == Some(0) {
                        return emit_const_int(f, insts, const_int, bits, 0);
                    }
                }
                Binary::ShiftLeft if const_int[b.0] == Some(0) => {
                    return a;
                }
                _ => {}
            }
        }
        Type::Address if op == Binary::Add && const_int[b.0] == Some(0) => {
            return a;
        }
        _ => {}
    }
    let v = Value(f.types.len());
    f.types.push(ty);
    const_int.push(None);
    insts.push(Instruction {
        results: vec![v],
        op: Op::Binary {
            op,
            a,
            b,
            secret: false,
        },
        at,
    });
    v
}

/// Replays the pure affine chain computing `v` into `preheader_insts`,
/// substituting `biv_val -> biv_init` and materializing any loop-local
/// constants in the preheader.
#[allow(clippy::too_many_arguments)]
fn replay_init(
    f: &mut Function,
    def_block: &[usize],
    def_inst: &[Option<(usize, usize)>],
    loop_stamp: &[u32],
    stamp: u32,
    biv_val: Value,
    biv_init: Value,
    v: Value,
    replayed: &mut HashMap<Value, Value>,
    preheader_insts: &mut Vec<Instruction>,
    const_int: &mut Vec<Option<u64>>,
) -> Value {
    if v == biv_val {
        return biv_init;
    }
    if let Some(&mapped) = replayed.get(&v) {
        return mapped;
    }
    if loop_stamp[def_block[v.0]] != stamp {
        return v;
    }
    if let Some(c) = const_int[v.0] {
        let Type::Int(bits) = f.types[v.0] else {
            unreachable!("const_int only holds integer constants");
        };
        let fresh = emit_const_int(f, preheader_insts, const_int, bits, c);
        replayed.insert(v, fresh);
        return fresh;
    }
    let (b, idx) = def_inst[v.0].expect("affine value must have a defining instruction");
    let inst = f.blocks[b].instructions[idx].clone();
    let Op::Binary {
        op,
        a,
        b: rhs,
        secret: false,
    } = inst.op
    else {
        unreachable!("affine chain only contains Binary ops");
    };
    let ra = replay_init(
        f,
        def_block,
        def_inst,
        loop_stamp,
        stamp,
        biv_val,
        biv_init,
        a,
        replayed,
        preheader_insts,
        const_int,
    );
    let rb = replay_init(
        f,
        def_block,
        def_inst,
        loop_stamp,
        stamp,
        biv_val,
        biv_init,
        rhs,
        replayed,
        preheader_insts,
        const_int,
    );
    let res = emit_binary(
        f,
        preheader_insts,
        const_int,
        op,
        ra,
        rb,
        f.types[v.0],
        inst.at,
    );
    replayed.insert(v, res);
    res
}

/// Computes the per-iteration delta for an affine expression, emitting any
/// loop-invariant step computation into `preheader_insts`.
fn compute_delta(
    f: &mut Function,
    biv: &Biv,
    aff: &Affine,
    preheader_insts: &mut Vec<Instruction>,
    const_int: &mut Vec<Option<u64>>,
    at: Place,
) -> Delta {
    let bits = biv.bits;
    let m = mask(bits);
    let is_addr = aff.ty == Type::Address;

    // Helper: turn a constant step `d` (mod 2^bits) into `Delta`.
    let from_const = |d: u64| -> Delta {
        let d = d & m;
        if d == 0 {
            return Delta::Zero;
        }
        let neg = 0u64.wrapping_sub(d) & m;
        if !is_addr && neg <= 4095 && d > 4095 {
            Delta::Step {
                is_sub: true,
                operand: StepOp::Const(neg),
            }
        } else {
            Delta::Step {
                is_sub: false,
                operand: StepOp::Const(d),
            }
        }
    };

    // Helper: turn `val * factor` (mod 2^bits) into `Delta`.
    let from_var = |f: &mut Function,
                    preheader_insts: &mut Vec<Instruction>,
                    const_int: &mut Vec<Option<u64>>,
                    val: Value,
                    factor: u64|
     -> Delta {
        let factor = factor & m;
        if factor == 0 {
            return Delta::Zero;
        }
        if factor == 1 {
            return Delta::Step {
                is_sub: false,
                operand: StepOp::Val(val),
            };
        }
        if factor == m {
            if !is_addr {
                return Delta::Step {
                    is_sub: true,
                    operand: StepOp::Val(val),
                };
            }
            let zero = emit_const_int(f, preheader_insts, const_int, bits, 0);
            let neg = emit_binary(
                f,
                preheader_insts,
                const_int,
                Binary::Sub,
                zero,
                val,
                Type::Int(bits),
                at,
            );
            return Delta::Step {
                is_sub: false,
                operand: StepOp::Val(neg),
            };
        }
        let c = emit_const_int(f, preheader_insts, const_int, bits, factor);
        let prod = emit_binary(
            f,
            preheader_insts,
            const_int,
            Binary::Mul,
            val,
            c,
            Type::Int(bits),
            at,
        );
        Delta::Step {
            is_sub: false,
            operand: StepOp::Val(prod),
        }
    };

    if let Some(sc) = biv.step_const {
        let s = if biv.is_sub {
            0u64.wrapping_sub(sc) & m
        } else {
            sc & m
        };
        match aff.scale {
            Scale::Const(c) => from_const(s.wrapping_mul(c)),
            Scale::Var { val, factor } => {
                from_var(f, preheader_insts, const_int, val, s.wrapping_mul(factor))
            }
        }
    } else {
        match aff.scale {
            Scale::Const(c) => {
                let eff = if biv.is_sub {
                    0u64.wrapping_sub(c) & m
                } else {
                    c & m
                };
                from_var(f, preheader_insts, const_int, biv.step_val, eff)
            }
            Scale::Var { val, factor } => {
                let eff = if biv.is_sub {
                    0u64.wrapping_sub(factor) & m
                } else {
                    factor & m
                };
                if eff == 0 {
                    return Delta::Zero;
                }
                let prod = emit_binary(
                    f,
                    preheader_insts,
                    const_int,
                    Binary::Mul,
                    biv.step_val,
                    val,
                    Type::Int(bits),
                    at,
                );
                from_var(f, preheader_insts, const_int, prod, eff)
            }
        }
    }
}

/// Whether `v` is a simple `i * scale` or `base + i * scale` (`scale` in
/// `{2, 4, 8}`) whose sole consumer is a matching-width `Load` or `Store`,
/// which `target::indexed` already folds into a single memory instruction.
fn is_indexed_folded(
    f: &Function,
    v: Value,
    aff: &Affine,
    sole_user: &[Option<(usize, usize)>],
    def_inst: &[Option<(usize, usize)>],
) -> bool {
    let Scale::Const(scale) = aff.scale else {
        return false;
    };
    if !matches!(scale, 2 | 4 | 8) {
        return false;
    }
    let Some((ub, uidx)) = sole_user[v.0] else {
        return false;
    };
    let user = &f.blocks[ub].instructions[uidx];
    if aff.ty == Type::Address && aff.ops_count == 2 {
        return match user.op {
            Op::Load { ty, address } if address == v => ty.bytes() == scale,
            Op::Store { ty, address, value } if address == v && value != v => ty.bytes() == scale,
            _ => false,
        };
    }
    if aff.ty == Type::Int(Bits::B64)
        && aff.ops_count == 1
        && let Op::Binary {
            op: Binary::Add,
            a,
            b,
            secret: false,
        } = user.op
        && let [addr] = user.results[..]
        && f.types[addr.0] == Type::Address
        && (a == v || b == v)
        && let Some((mb, midx)) = sole_user[addr.0]
    {
        let mem = &f.blocks[mb].instructions[midx];
        let _ = def_inst;
        return match mem.op {
            Op::Load { ty, address } if address == addr => ty.bytes() == scale,
            Op::Store { ty, address, value } if address == addr && value != addr => {
                ty.bytes() == scale
            }
            _ => false,
        };
    }
    false
}

/// Strength-reduces affine induction-variable expressions (such as
/// `c + (r2 - r)` or `base + i * stride`) in reducible natural loops into
/// loop-carried increments.
fn strength_reduce(f: &mut Function) {
    let Some(mut info) = find_loops(f) else {
        return;
    };

    let n_vals = f.types.len();
    let mut def_block = vec![0usize; n_vals];
    let mut def_inst: Vec<Option<(usize, usize)>> = vec![None; n_vals];
    let mut const_int: Vec<Option<u64>> = vec![None; n_vals];
    let mut use_count = vec![0usize; n_vals];
    let mut sole_user: Vec<Option<(usize, usize)>> = vec![None; n_vals];
    let mut user_blocks: Vec<Vec<usize>> = vec![Vec::new(); n_vals];

    for (b, block) in f.blocks.iter().enumerate() {
        for &p in &block.params {
            def_block[p.0] = b;
        }
        for (idx, inst) in block.instructions.iter().enumerate() {
            for &r in &inst.results {
                def_block[r.0] = b;
            }
            if let [r] = inst.results[..] {
                def_inst[r.0] = Some((b, idx));
                if let (Op::Constant(Constant::Int(n)), Type::Int(bits)) = (&inst.op, f.types[r.0])
                {
                    const_int[r.0] = Some(n & mask(bits));
                }
            }
            for v in inst.op.operands() {
                use_count[v.0] += 1;
                sole_user[v.0] = if use_count[v.0] == 1 {
                    Some((b, idx))
                } else {
                    None
                };
                if user_blocks[v.0].last() != Some(&b) {
                    user_blocks[v.0].push(b);
                }
            }
        }
        for v in block.end.operands() {
            use_count[v.0] += 1;
            sole_user[v.0] = None;
            if user_blocks[v.0].last() != Some(&b) {
                user_blocks[v.0].push(b);
            }
        }
    }

    let mut rpo_key: Vec<(usize, usize)> = info.rpo_pos.iter().map(|&p| (p, usize::MAX)).collect();
    let mut next_sub = 0usize;
    let mut affine_stamp = vec![0u32; n_vals];
    let mut affine_data = vec![
        Affine {
            biv: 0,
            ty: Type::Int(Bits::B64),
            scale: Scale::Const(0),
            ops_count: 0,
            has_mul: false,
        };
        n_vals
    ];
    let mut a_stamp = 0u32;
    let mut rename_stamp = vec![0u32; f.blocks.len()];
    let mut r_stamp = 0u32;

    for i in (0..info.loops.len()).rev() {
        let header = info.loops[i].header;
        info.stamp += 1;
        let stamp = info.stamp;
        for &b in &info.loops[i].body {
            info.loop_stamp[b] = stamp;
        }

        let outside_preds: Vec<usize> = info.all_preds[header]
            .iter()
            .copied()
            .filter(|&p| info.loop_stamp[p] != stamp)
            .collect();
        let back_preds: Vec<usize> = info.all_preds[header]
            .iter()
            .copied()
            .filter(|&p| info.loop_stamp[p] == stamp)
            .collect();
        if outside_preds.is_empty() || back_preds.is_empty() {
            continue;
        }

        let mut back_edges: Vec<(usize, usize)> = Vec::new();
        for &pb in &back_preds {
            for (ji, j) in jumps(&f.blocks[pb].end).iter().enumerate() {
                if j.block == header {
                    back_edges.push((pb, ji));
                }
            }
        }
        if back_edges.is_empty() {
            continue;
        }

        let is_inv_or_const = |v: Value,
                               def_block: &[usize],
                               const_int: &[Option<u64>],
                               loop_stamp: &[u32]|
         -> bool {
            loop_stamp[def_block[v.0]] != stamp || const_int[v.0].is_some()
        };

        // 1. Discover basic induction variables among `header.params`.
        let mut bivs: Vec<Biv> = Vec::new();
        let mut biv_updates: HashSet<Value> = HashSet::default();
        for (k, &iv) in f.blocks[header].params.iter().enumerate() {
            let Type::Int(bits) = f.types[iv.0] else {
                continue;
            };
            let mut step: Option<(bool, Value, Option<u64>)> = None;
            let mut updates_edge = Vec::with_capacity(back_edges.len());
            let mut edge_args = Vec::new();
            let mut ok = true;
            for &(pb, ji) in &back_edges {
                let arg = jumps(&f.blocks[pb].end)[ji].args[k];
                if arg == iv {
                    updates_edge.push(false);
                    continue;
                }
                let Some((ab, aidx)) = def_inst[arg.0] else {
                    ok = false;
                    break;
                };
                if info.loop_stamp[ab] != stamp {
                    ok = false;
                    break;
                }
                let found = match f.blocks[ab].instructions[aidx].op {
                    Op::Binary {
                        op: Binary::Add,
                        a,
                        b,
                        secret: false,
                    } => {
                        if a == iv && is_inv_or_const(b, &def_block, &const_int, &info.loop_stamp) {
                            Some((false, b))
                        } else if b == iv
                            && is_inv_or_const(a, &def_block, &const_int, &info.loop_stamp)
                        {
                            Some((false, a))
                        } else {
                            None
                        }
                    }
                    Op::Binary {
                        op: Binary::Sub,
                        a,
                        b,
                        secret: false,
                    } if a == iv
                        && is_inv_or_const(b, &def_block, &const_int, &info.loop_stamp) =>
                    {
                        Some((true, b))
                    }
                    _ => None,
                };
                let Some((is_sub, sval)) = found else {
                    ok = false;
                    break;
                };
                let sconst = const_int[sval.0];
                if let Some((prev_sub, prev_val, prev_const)) = step {
                    let same = prev_sub == is_sub
                        && (prev_val == sval || (prev_const.is_some() && prev_const == sconst));
                    if !same {
                        ok = false;
                        break;
                    }
                } else {
                    step = Some((is_sub, sval, sconst));
                }
                updates_edge.push(true);
                edge_args.push(arg);
            }
            if ok && let Some((is_sub, step_val, step_const)) = step {
                for a in edge_args {
                    biv_updates.insert(a);
                }
                bivs.push(Biv {
                    param_idx: k,
                    val: iv,
                    bits,
                    is_sub,
                    step_val,
                    step_const,
                    updates_edge,
                });
            }
        }
        if bivs.is_empty() {
            continue;
        }

        // 2. Discover affine derived induction variables in topological order.
        info.loops[i].body.sort_by_key(|&b| rpo_key[b]);
        a_stamp += 1;
        let cur_a = a_stamp;
        for (bi, biv) in bivs.iter().enumerate() {
            affine_stamp[biv.val.0] = cur_a;
            affine_data[biv.val.0] = Affine {
                biv: bi,
                ty: Type::Int(biv.bits),
                scale: Scale::Const(1),
                ops_count: 0,
                has_mul: false,
            };
        }

        let mut affine_order: Vec<Value> = Vec::new();
        for &b in &info.loops[i].body {
            for inst in &f.blocks[b].instructions {
                let [r] = inst.results[..] else {
                    continue;
                };
                let Op::Binary {
                    op,
                    a,
                    b: rhs,
                    secret: false,
                } = inst.op
                else {
                    continue;
                };
                let ty = f.types[r.0];
                let a_aff = (affine_stamp[a.0] == cur_a).then(|| affine_data[a.0]);
                let b_aff = (affine_stamp[rhs.0] == cur_a).then(|| affine_data[rhs.0]);
                let a_inv = is_inv_or_const(a, &def_block, &const_int, &info.loop_stamp);
                let b_inv = is_inv_or_const(rhs, &def_block, &const_int, &info.loop_stamp);

                let derived = match ty {
                    Type::Int(bits) => {
                        let m = mask(bits);
                        match op {
                            Binary::Add => match (a_aff, b_aff) {
                                (Some(aa), None) if aa.ty == ty && b_inv => Some(Affine {
                                    ops_count: aa.ops_count + 1,
                                    ..aa
                                }),
                                (None, Some(ba)) if ba.ty == ty && a_inv => Some(Affine {
                                    ops_count: ba.ops_count + 1,
                                    ..ba
                                }),
                                (Some(aa), Some(ba))
                                    if aa.ty == ty && ba.ty == ty && aa.biv == ba.biv =>
                                {
                                    if let (Scale::Const(c1), Scale::Const(c2)) =
                                        (aa.scale, ba.scale)
                                    {
                                        Some(Affine {
                                            biv: aa.biv,
                                            ty,
                                            scale: Scale::Const(c1.wrapping_add(c2) & m),
                                            ops_count: aa.ops_count.max(ba.ops_count) + 1,
                                            has_mul: aa.has_mul || ba.has_mul,
                                        })
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            },
                            Binary::Sub => match (a_aff, b_aff) {
                                (Some(aa), None) if aa.ty == ty && b_inv => Some(Affine {
                                    ops_count: aa.ops_count + 1,
                                    ..aa
                                }),
                                (None, Some(ba)) if ba.ty == ty && a_inv => Some(Affine {
                                    scale: ba.scale.negate(m),
                                    ops_count: ba.ops_count + 1,
                                    ..ba
                                }),
                                (Some(aa), Some(ba))
                                    if aa.ty == ty && ba.ty == ty && aa.biv == ba.biv =>
                                {
                                    if let (Scale::Const(c1), Scale::Const(c2)) =
                                        (aa.scale, ba.scale)
                                    {
                                        Some(Affine {
                                            biv: aa.biv,
                                            ty,
                                            scale: Scale::Const(c1.wrapping_sub(c2) & m),
                                            ops_count: aa.ops_count.max(ba.ops_count) + 1,
                                            has_mul: aa.has_mul || ba.has_mul,
                                        })
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            },
                            Binary::Mul => match (a_aff, b_aff) {
                                (Some(aa), None) if aa.ty == ty && b_inv => {
                                    let scale = if let Some(k) = const_int[rhs.0] {
                                        Some(aa.scale.mul_const(k, m))
                                    } else {
                                        aa.scale.mul_var(rhs)
                                    };
                                    scale.map(|scale| Affine {
                                        scale,
                                        ops_count: aa.ops_count + 1,
                                        has_mul: true,
                                        ..aa
                                    })
                                }
                                (None, Some(ba)) if ba.ty == ty && a_inv => {
                                    let scale = if let Some(k) = const_int[a.0] {
                                        Some(ba.scale.mul_const(k, m))
                                    } else {
                                        ba.scale.mul_var(a)
                                    };
                                    scale.map(|scale| Affine {
                                        scale,
                                        ops_count: ba.ops_count + 1,
                                        has_mul: true,
                                        ..ba
                                    })
                                }
                                _ => None,
                            },
                            Binary::ShiftLeft => {
                                if let (Some(aa), Some(sh)) = (a_aff, const_int[rhs.0])
                                    && aa.ty == ty
                                    && sh >= 1
                                    && sh < u64::from(bits.count())
                                {
                                    Some(Affine {
                                        scale: aa.scale.mul_const(1u64 << sh, m),
                                        ops_count: aa.ops_count + 1,
                                        has_mul: true,
                                        ..aa
                                    })
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        }
                    }
                    Type::Address if op == Binary::Add => {
                        if info.loop_stamp[def_block[a.0]] != stamp
                            && let Some(ba) = b_aff
                            && ba.ty == Type::Int(Bits::B64)
                        {
                            Some(Affine {
                                ty: Type::Address,
                                ops_count: ba.ops_count + 1,
                                ..ba
                            })
                        } else if let Some(aa) = a_aff
                            && aa.ty == Type::Address
                            && b_inv
                        {
                            Some(Affine {
                                ops_count: aa.ops_count + 1,
                                ..aa
                            })
                        } else {
                            None
                        }
                    }
                    _ => None,
                };

                if let Some(aff) = derived {
                    affine_stamp[r.0] = cur_a;
                    affine_data[r.0] = aff;
                    affine_order.push(r);
                }
            }
        }

        // 3. Select profitable, maximal affine expressions on the loop spine.
        let mut profitable: HashSet<Value> = HashSet::default();
        for &v in &affine_order {
            if biv_updates.contains(&v) || use_count[v.0] == 0 {
                continue;
            }
            let b = def_block[v.0];
            if !back_preds.iter().all(|&p| info.dominates(b, p)) {
                continue;
            }
            let aff = affine_data[v.0];
            if !(aff.ops_count >= 2 || aff.has_mul) {
                continue;
            }
            if is_indexed_folded(f, v, &aff, &sole_user, &def_inst) {
                continue;
            }
            profitable.insert(v);
        }
        if profitable.is_empty() {
            continue;
        }

        let mut selected: Vec<Value> = Vec::new();
        for &v in &affine_order {
            if !profitable.contains(&v) {
                continue;
            }
            // Skip if sole user is also a profitable affine expression (reduce
            // the outer root so `v` becomes dead).
            if let Some((ub, uidx)) = sole_user[v.0]
                && let [u] = f.blocks[ub].instructions[uidx].results[..]
                && profitable.contains(&u)
            {
                continue;
            }
            selected.push(v);
            if selected.len() >= MAX_SR_PER_LOOP {
                break;
            }
        }
        if selected.is_empty() {
            continue;
        }

        // 4. Ensure a single preheader block ending in `End::Jump(header)`.
        let blocks_before = f.blocks.len();
        let (preheader, added_params) = place_in_preheader(
            f,
            &mut info,
            i,
            &outside_preds,
            Vec::new(),
            &mut rpo_key,
            &mut next_sub,
        );
        if f.blocks.len() > blocks_before {
            rename_stamp.resize(f.blocks.len(), 0);
        }
        for _ in 0..added_params {
            def_block.push(preheader);
            def_inst.push(None);
            const_int.push(None);
            use_count.push(1);
            sole_user.push(None);
            user_blocks.push(vec![preheader]);
            affine_stamp.push(0);
            affine_data.push(affine_data[0]);
        }
        let init_args: Vec<Value> = match &f.blocks[preheader].end {
            End::Jump(j) if j.block == header => j.args.clone(),
            _ => unreachable!("preheader must end with Jump(header)"),
        };
        if preheader >= blocks_before && added_params == 0 {
            for &u in &init_args {
                if user_blocks[u.0].last() != Some(&preheader) {
                    user_blocks[u.0].push(preheader);
                }
            }
        }
        let pre_jump_args_start = init_args.len();
        let back_inst_starts: Vec<(usize, usize)> = back_preds
            .iter()
            .map(|&pb| (pb, f.blocks[pb].instructions.len()))
            .collect();
        let back_jump_args_starts: Vec<usize> = back_edges
            .iter()
            .map(|&(pb, ji)| jumps(&f.blocks[pb].end)[ji].args.len())
            .collect();

        // 5. Emit preheader inits and step computations, add header params and
        //    back-edge increments, and record renames.
        let mut preheader_insts: Vec<Instruction> = Vec::new();
        let mut replayed_by_biv: Vec<HashMap<Value, Value>> = vec![HashMap::default(); bivs.len()];
        let mut renames: HashMap<Value, Value> = HashMap::default();
        let mut removed_insts: HashSet<Value> = HashSet::default();

        for &v in &selected {
            let aff = affine_data[v.0];
            let biv = &bivs[aff.biv];
            let (vb, vidx) = def_inst[v.0].expect("selected candidate has defining inst");
            let at = f.blocks[vb].instructions[vidx].at;

            let v_init = replay_init(
                f,
                &def_block,
                &def_inst,
                &info.loop_stamp,
                stamp,
                biv.val,
                init_args[biv.param_idx],
                v,
                &mut replayed_by_biv[aff.biv],
                &mut preheader_insts,
                &mut const_int,
            );

            let delta = compute_delta(f, biv, &aff, &mut preheader_insts, &mut const_int, at);
            match delta {
                Delta::Zero => {
                    renames.insert(v, v_init);
                    removed_insts.insert(v);
                }
                Delta::Step { is_sub, operand } => {
                    let v_param = Value(f.types.len());
                    f.types.push(aff.ty);
                    const_int.push(None);
                    f.blocks[header].params.push(v_param);

                    if let End::Jump(j) = &mut f.blocks[preheader].end {
                        j.args.push(v_init);
                    }

                    let mut emitted_in_block: HashMap<usize, Value> = HashMap::default();
                    for (ei, &(pb, ji)) in back_edges.iter().enumerate() {
                        let next_arg = if biv.updates_edge[ei] {
                            if let Some(&existing) = emitted_in_block.get(&pb) {
                                existing
                            } else {
                                let step_v = match operand {
                                    StepOp::Const(c) => {
                                        let masked = c & mask(biv.bits);
                                        let cv = Value(f.types.len());
                                        f.types.push(Type::Int(biv.bits));
                                        const_int.push(Some(masked));
                                        f.blocks[pb].instructions.push(Instruction {
                                            results: vec![cv],
                                            op: Op::Constant(Constant::Int(masked)),
                                            at: Place::NONE,
                                        });
                                        cv
                                    }
                                    StepOp::Val(sv) => sv,
                                };
                                let v_next = Value(f.types.len());
                                f.types.push(aff.ty);
                                const_int.push(None);
                                f.blocks[pb].instructions.push(Instruction {
                                    results: vec![v_next],
                                    op: Op::Binary {
                                        op: if is_sub { Binary::Sub } else { Binary::Add },
                                        a: v_param,
                                        b: step_v,
                                        secret: false,
                                    },
                                    at,
                                });
                                emitted_in_block.insert(pb, v_next);
                                v_next
                            }
                        } else {
                            v_param
                        };
                        jumps_mut(&mut f.blocks[pb].end)[ji].args.push(next_arg);
                    }

                    renames.insert(v, v_param);
                    removed_insts.insert(v);
                }
            }
        }

        let pre_start = f.blocks[preheader].instructions.len();
        f.blocks[preheader].instructions.extend(preheader_insts);

        // Keep metadata tables sized to `f.types.len()` for enclosing loops.
        let new_n = f.types.len();
        def_block.resize(new_n, preheader);
        def_inst.resize(new_n, None);
        use_count.resize(new_n, 0);
        sole_user.resize(new_n, None);
        user_blocks.resize(new_n, Vec::new());
        affine_stamp.resize(new_n, 0);
        affine_data.resize(new_n, affine_data[0]);

        // Record uses of newly added instructions and jump args.
        for (offset, inst) in f.blocks[preheader].instructions[pre_start..]
            .iter()
            .enumerate()
        {
            let idx = pre_start + offset;
            if let [r] = inst.results[..] {
                def_block[r.0] = preheader;
                def_inst[r.0] = Some((preheader, idx));
            }
            for u in inst.op.operands() {
                use_count[u.0] += 1;
                sole_user[u.0] = if use_count[u.0] == 1 {
                    Some((preheader, idx))
                } else {
                    None
                };
                if user_blocks[u.0].last() != Some(&preheader) {
                    user_blocks[u.0].push(preheader);
                }
            }
        }
        if let End::Jump(j) = &f.blocks[preheader].end {
            for &u in &j.args[pre_jump_args_start..] {
                use_count[u.0] += 1;
                sole_user[u.0] = None;
                if user_blocks[u.0].last() != Some(&preheader) {
                    user_blocks[u.0].push(preheader);
                }
            }
        }
        for &(pb, start_idx) in &back_inst_starts {
            for (offset, inst) in f.blocks[pb].instructions[start_idx..].iter().enumerate() {
                let idx = start_idx + offset;
                for u in inst.op.operands() {
                    use_count[u.0] += 1;
                    sole_user[u.0] = if use_count[u.0] == 1 {
                        Some((pb, idx))
                    } else {
                        None
                    };
                    if user_blocks[u.0].last() != Some(&pb) {
                        user_blocks[u.0].push(pb);
                    }
                }
            }
        }
        for (&(pb, ji), &start_arg) in back_edges.iter().zip(&back_jump_args_starts) {
            for &u in &jumps(&f.blocks[pb].end)[ji].args[start_arg..] {
                use_count[u.0] += 1;
                sole_user[u.0] = None;
                if user_blocks[u.0].last() != Some(&pb) {
                    user_blocks[u.0].push(pb);
                }
            }
        }

        // Remove original instructions of replaced candidates and decrement their operand uses.
        let mut needs_sole_recompute: Vec<Value> = Vec::new();
        for &b in &info.loops[i].body {
            f.blocks[b].instructions.retain(|inst| {
                if matches!(inst.results[..], [r] if removed_insts.contains(&r)) {
                    for u in inst.op.operands() {
                        use_count[u.0] -= 1;
                        if use_count[u.0] == 0 {
                            sole_user[u.0] = None;
                        } else if use_count[u.0] == 1 {
                            needs_sole_recompute.push(u);
                        }
                    }
                    false
                } else {
                    true
                }
            });
        }

        // Apply renames only to blocks that actually use renamed values.
        r_stamp += 1;
        let cur_r_stamp = r_stamp;
        let by = |v: Value| renames.get(&v).copied().unwrap_or(v);
        for &old_v in renames.keys() {
            for &b in &user_blocks[old_v.0] {
                if rename_stamp[b] != cur_r_stamp {
                    rename_stamp[b] = cur_r_stamp;
                    for inst in &mut f.blocks[b].instructions {
                        inst.op.rename(&by);
                    }
                    graph::rename_end(&mut f.blocks[b].end, &by);
                }
            }
        }
        for (&old_v, &new_v) in &renames {
            let moved_uses = use_count[old_v.0];
            use_count[old_v.0] = 0;
            sole_user[old_v.0] = None;
            let moved_blocks = std::mem::take(&mut user_blocks[old_v.0]);
            if moved_uses > 0 {
                use_count[new_v.0] += moved_uses;
                user_blocks[new_v.0].extend(moved_blocks);
                if use_count[new_v.0] == 1 {
                    needs_sole_recompute.push(new_v);
                } else {
                    sole_user[new_v.0] = None;
                }
            }
        }

        // Update defs and shifted instruction indices in the loop body.
        for &b in &info.loops[i].body {
            for &p in &f.blocks[b].params {
                def_block[p.0] = b;
            }
            for (idx, inst) in f.blocks[b].instructions.iter().enumerate() {
                for &r in &inst.results {
                    def_block[r.0] = b;
                }
                if let [r] = inst.results[..] {
                    def_inst[r.0] = Some((b, idx));
                }
                for u in inst.op.operands() {
                    if use_count[u.0] == 1 {
                        sole_user[u.0] = Some((b, idx));
                    }
                }
            }
        }

        if i > 0 {
            for u in needs_sole_recompute {
                if use_count[u.0] != 1 {
                    continue;
                }
                let mut found = None;
                'search: for &b in &user_blocks[u.0] {
                    for (idx, inst) in f.blocks[b].instructions.iter().enumerate() {
                        if inst.op.operands().any(|op| op == u) {
                            found = Some((b, idx));
                            break 'search;
                        }
                    }
                    if f.blocks[b].end.operands().any(|op| op == u) {
                        found = None;
                        break 'search;
                    }
                }
                sole_user[u.0] = found;
            }
        }
    }
}

pub(super) fn hoisted(mut f: Function) -> Function {
    if hoist_invariants(&mut f) {
        strength_reduce(&mut f);
    }
    f
}

/// Hoists target-selected `Op::Constant` instructions (such as static data
/// addresses and large immediates that cannot be embedded in instructions) out
/// of natural loops into their preheaders, deduplicating identical
/// `(Constant, Type)` pairs within each loop.
///
/// Intended to run in a backend after `rematerialized`, before register
/// allocation. Returns the updated function and a per-value mask indicating
/// which constant values are pinned in loop preheaders (so the backend gives
/// them homes rather than re-materializing them inside the loop).
pub fn hoist_constants(
    mut f: Function,
    should_hoist: impl Fn(&Function, usize, Value, &Constant) -> bool,
) -> (Function, Vec<bool>) {
    let Some(mut info) = find_loops(&f) else {
        let n = f.types.len();
        return (f, vec![false; n]);
    };

    let mut rpo_key: Vec<(usize, usize)> = info.rpo_pos.iter().map(|&p| (p, usize::MAX)).collect();
    let mut next_sub = 0usize;
    let mut hoisted = vec![false; f.types.len()];

    for i in (0..info.loops.len()).rev() {
        let header = info.loops[i].header;
        info.stamp += 1;
        let stamp = info.stamp;
        for &b in &info.loops[i].body {
            info.loop_stamp[b] = stamp;
        }

        let outside_preds: Vec<usize> = info.all_preds[header]
            .iter()
            .copied()
            .filter(|&p| info.loop_stamp[p] != stamp)
            .collect();
        if outside_preds.is_empty() {
            continue;
        }

        info.loops[i].body.sort_by_key(|&b| rpo_key[b]);

        // Seed deduplication from the unique reused preheader so a constant
        // already materialized there is not emitted twice.
        let mut seen: HashMap<(Constant, Type), Value> = HashMap::default();
        if can_reuse_preheader(&f, &info.dom_in, &outside_preds) {
            let preheader = outside_preds[0];
            for inst in &f.blocks[preheader].instructions {
                if let (Op::Constant(c), [r]) = (&inst.op, &inst.results[..]) {
                    seen.entry((*c, f.types[r.0])).or_insert(*r);
                }
            }
        }

        // `(block_idx, inst_idx, keep_in_preheader)` sorted by `(block_idx, inst_idx)`.
        let mut selected: Vec<(usize, usize, bool)> = Vec::new();
        let mut renames: HashMap<Value, Value> = HashMap::default();
        let mut need_preheader = false;
        for &b in &info.loops[i].body {
            for (idx, inst) in f.blocks[b].instructions.iter().enumerate() {
                let (Op::Constant(c), [r]) = (&inst.op, &inst.results[..]) else {
                    continue;
                };
                if !hoisted[r.0] && !should_hoist(&f, b, *r, c) {
                    continue;
                }
                let key = (*c, f.types[r.0]);
                if let Some(&canonical) = seen.get(&key) {
                    hoisted[canonical.0] = true;
                    renames.insert(*r, canonical);
                    selected.push((b, idx, false));
                } else {
                    seen.insert(key, *r);
                    hoisted[r.0] = true;
                    need_preheader = true;
                    selected.push((b, idx, true));
                }
            }
        }
        if selected.is_empty() {
            continue;
        }

        // Remove selected instructions from loop blocks, collecting those that
        // move into the preheader.
        let mut hoisted_insts: Vec<Instruction> = Vec::new();
        let mut cursor = 0;
        while cursor < selected.len() {
            let b = selected[cursor].0;
            let start = cursor;
            while cursor < selected.len() && selected[cursor].0 == b {
                cursor += 1;
            }
            let slice = &selected[start..cursor];
            let mut next = 0;
            let old = std::mem::take(&mut f.blocks[b].instructions);
            let mut kept = Vec::with_capacity(old.len() - slice.len());
            for (idx, inst) in old.into_iter().enumerate() {
                if next < slice.len() && slice[next].1 == idx {
                    if slice[next].2 {
                        hoisted_insts.push(inst);
                    }
                    next += 1;
                } else {
                    kept.push(inst);
                }
            }
            f.blocks[b].instructions = kept;
        }

        if !renames.is_empty() {
            let by = |v: Value| renames.get(&v).copied().unwrap_or(v);
            for &b in &info.loops[i].body {
                for inst in &mut f.blocks[b].instructions {
                    inst.op.rename(&by);
                }
                graph::rename_end(&mut f.blocks[b].end, &by);
            }
        }

        if need_preheader {
            let (_, added_params) = place_in_preheader(
                &mut f,
                &mut info,
                i,
                &outside_preds,
                hoisted_insts,
                &mut rpo_key,
                &mut next_sub,
            );
            hoisted.resize(hoisted.len() + added_params, false);
        }
    }

    (f, hoisted)
}
