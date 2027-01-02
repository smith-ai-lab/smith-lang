//! Redundant narrow zero-extension analysis for integer widths below 64 bits.
//!
//! On x86-64 and arm64, narrow integer operations (`B8`, `B16`, `B32`) execute
//! in 64-bit registers, and by default every non-extending instruction finishes
//! by zero-extending its result (`movzx` / `mov32` on x86-64, `uxtb` / `uxth` /
//! `mov w, w` on arm64) so that consumers can read the full 64-bit register.
//!
//! This analysis determines, in linear time per function, which narrow values
//! actually need a zero-extension in `finish`:
//! 1. **Proven non-wrapping arithmetic**: a 2-pass unsigned interval analysis
//!    (greatest fixpoint from `[0, max]`, so always sound after any fixed
//!    number of passes) plus single-predecessor `Compare::LessU` branch facts
//!    proves when `Add`, `Sub`, `Mul`, `ShiftLeft`, or `Narrow` cannot overflow
//!    or underflow its width and therefore already leaves upper bits zero when
//!    its operands are clean.
//! 2. **Demand-driven extension elision**: backward propagation marks only
//!    values whose upper bits are actually observed (`Compare`, `Switch`,
//!    `ShiftRight`, `Div`, `Rem`, `MulHigh`, `Widen`, `Overflows`, `Call`,
//!    `System`, `Return`, float/vector conversions, or inputs to a proven
//!    non-wrapping op). Values consumed only by narrow modular ops (`Add`,
//!    `Sub`, `Mul`, `ShiftLeft`, `And`, `Or`, `Xor`), `Narrow`, `Store`, or
//!    guarded `Choose` arms need no zero-extension.
//! 3. **`Choose` sinking and guarded subtraction**: when both arms of a
//!    `Choose` would otherwise emit a zero-extension, the extension is sunk to
//!    the `Choose` result (1 extension instead of 2). When a `Choose` on
//!    `Compare::LessU(b, a)` selects `Sub(a, b)` on the true arm (or
//!    `Compare::LessU(a, b)` selects `Sub(a, b)` on the false arm), the
//!    selected subtraction cannot underflow, so it needs no extension.

use super::{Binary, Bits, Compare, Constant, End, Function, Op, Type, Value};

/// Per-value zero-extension requirements for a function.
pub struct NarrowInfo {
    /// Whether `finish` must zero-extend `v` when `v` is a narrow integer in a
    /// register and its producing instruction did not already zero-extend it.
    pub needs_zext: Vec<bool>,
    /// Whether an `Op::Choose` producing `v` has unextended arm(s) sunk into
    /// it and must zero-extend its result (passing `extended = false` to
    /// `finish`).
    pub choose_needs_zext: Vec<bool>,
}

#[derive(Clone, Copy)]
enum Def {
    Param(usize, usize),
    Inst(usize, usize, usize),
}

#[derive(Clone, Copy)]
enum BranchFact {
    /// `a < b` (unsigned) holds on entry to this block.
    LessU(Value, Value),
    /// `a >= b` (unsigned) holds on entry to this block.
    GreaterEqU(Value, Value),
}

fn int_bits(ty: Type) -> Option<u32> {
    match ty {
        Type::Int(bits) => Some(bits.count()),
        _ => None,
    }
}

fn is_narrow(ty: Type) -> bool {
    matches!(ty, Type::Int(Bits::B8 | Bits::B16 | Bits::B32))
}

fn max_for_bits(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

fn jump_of(end: &End, index: usize) -> &super::Jump {
    match end {
        End::Jump(j) => j,
        End::Switch { jumps, .. } => &jumps[index],
        End::Return(_) => unreachable!("a returning block has no outgoing jump"),
    }
}

/// Computes which narrow integer values in `f` require a zero-extension.
pub fn narrow_info(f: &Function) -> NarrowInfo {
    let n = f.types.len();
    let num_blocks = f.blocks.len();
    if n == 0 || num_blocks == 0 {
        return NarrowInfo {
            needs_zext: vec![false; n],
            choose_needs_zext: vec![false; n],
        };
    }

    // 1. Compute reachable blocks in reverse postorder (iterative DFS).
    let mut visited = vec![false; num_blocks];
    let mut postorder = Vec::with_capacity(num_blocks);
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    visited[0] = true;
    while let Some((b, edge)) = stack.last_mut() {
        let block = *b;
        let next = match &f.blocks[block].end {
            End::Jump(j) => (*edge == 0).then_some(j.block),
            End::Switch { jumps, .. } => jumps.get(*edge).map(|j| j.block),
            End::Return(_) => None,
        };
        if let Some(target) = next {
            *edge += 1;
            if !visited[target] {
                visited[target] = true;
                stack.push((target, 0));
            }
        } else {
            postorder.push(block);
            stack.pop();
        }
    }
    postorder.reverse();
    let rpo = postorder;

    // 2. Index definitions, constants, and reachable predecessors.
    let mut defs: Vec<Option<Def>> = vec![None; n];
    let mut const_val: Vec<Option<u64>> = vec![None; n];
    let mut preds: Vec<Vec<(usize, usize)>> = vec![Vec::new(); num_blocks];

    for &b in &rpo {
        let block = &f.blocks[b];
        for (pi, &p) in block.params.iter().enumerate() {
            defs[p.0] = Some(Def::Param(b, pi));
        }
        for (ii, inst) in block.instructions.iter().enumerate() {
            for (ri, &r) in inst.results.iter().enumerate() {
                defs[r.0] = Some(Def::Inst(b, ii, ri));
            }
            if let Op::Constant(Constant::Int(val)) = inst.op {
                let r = inst.results[0];
                if let Some(bits) = int_bits(f.types[r.0]) {
                    const_val[r.0] = Some(val & max_for_bits(bits));
                }
            }
        }
        match &block.end {
            End::Jump(j) => preds[j.block].push((b, 0)),
            End::Switch { jumps, .. } => {
                for (ji, j) in jumps.iter().enumerate() {
                    preds[j.block].push((b, ji));
                }
            }
            End::Return(_) => {}
        }
    }

    // 3. Single-predecessor `Compare::LessU` branch facts.
    let mut branch_fact: Vec<Option<BranchFact>> = vec![None; num_blocks];
    for &b in &rpo {
        if b == 0 || preds[b].len() != 1 {
            continue;
        }
        let (pred_b, _) = preds[b][0];
        if let End::Switch { on, jumps } = &f.blocks[pred_b].end
            && jumps.len() == 2
            && jumps[0].block != jumps[1].block
            && let Some(Def::Inst(cb, ci, _)) = defs[on.0]
            && let Op::Compare {
                op: Compare::LessU,
                a,
                b: rhs,
                ..
            } = f.blocks[cb].instructions[ci].op
        {
            if b == jumps[1].block {
                branch_fact[b] = Some(BranchFact::LessU(a, rhs));
            } else if b == jumps[0].block {
                branch_fact[b] = Some(BranchFact::GreaterEqU(a, rhs));
            }
        }
    }

    // 4. Two-pass unsigned interval analysis from TOP ([0, max]).
    // Starting from the sound over-approximation TOP and applying monotone
    // sound transfer functions guarantees soundness after any fixed number
    // of passes.
    let mut range: Vec<(u64, u64)> = f
        .types
        .iter()
        .map(|&ty| match int_bits(ty) {
            Some(bits) => (0, max_for_bits(bits)),
            None => (0, u64::MAX),
        })
        .collect();

    let eff_range = |b: usize, v: Value, range: &[(u64, u64)]| -> (u64, u64) {
        let (mut lo, mut hi) = range[v.0];
        match branch_fact[b] {
            Some(BranchFact::LessU(a, rhs)) => {
                if v == a && range[rhs.0].1 > 0 {
                    hi = hi.min(range[rhs.0].1 - 1);
                } else if v == rhs {
                    lo = lo.max(range[a.0].0.saturating_add(1));
                }
            }
            Some(BranchFact::GreaterEqU(a, rhs)) => {
                if v == a {
                    lo = lo.max(range[rhs.0].0);
                } else if v == rhs {
                    hi = hi.min(range[a.0].1);
                }
            }
            None => {}
        }
        if lo <= hi { (lo, hi) } else { range[v.0] }
    };

    for _ in 0..2 {
        for &b in &rpo {
            let block = &f.blocks[b];
            if b != 0 && !preds[b].is_empty() {
                for (pi, &p) in block.params.iter().enumerate() {
                    let Some(bits) = int_bits(f.types[p.0]) else {
                        continue;
                    };
                    let max = max_for_bits(bits);
                    let mut min_lo = u64::MAX;
                    let mut max_hi = 0u64;
                    for &(pred_b, ji) in &preds[b] {
                        let arg = jump_of(&f.blocks[pred_b].end, ji).args[pi];
                        let (mut lo, mut hi) = eff_range(pred_b, arg, &range);
                        if let End::Switch { on, jumps } = &f.blocks[pred_b].end
                            && jumps.len() == 2
                            && jumps[0].block != jumps[1].block
                            && let Some(Def::Inst(cb, ci, _)) = defs[on.0]
                            && let Op::Compare {
                                op: Compare::LessU,
                                a,
                                b: rhs,
                                ..
                            } = f.blocks[cb].instructions[ci].op
                        {
                            let (orig_lo, orig_hi) = (lo, hi);
                            if ji == 1 {
                                if arg == a && range[rhs.0].1 > 0 {
                                    hi = hi.min(range[rhs.0].1 - 1);
                                } else if arg == rhs {
                                    lo = lo.max(range[a.0].0.saturating_add(1));
                                }
                            } else if ji == 0 {
                                if arg == a {
                                    lo = lo.max(range[rhs.0].0);
                                } else if arg == rhs {
                                    hi = hi.min(range[a.0].1);
                                }
                            }
                            if lo > hi {
                                (lo, hi) = (orig_lo, orig_hi);
                            }
                        }
                        min_lo = min_lo.min(lo);
                        max_hi = max_hi.max(hi);
                    }
                    if min_lo <= max_hi {
                        range[p.0] = (min_lo.min(max), max_hi.min(max));
                    }
                }
            }
            for inst in &block.instructions {
                if inst.results.is_empty() {
                    continue;
                }
                match &inst.op {
                    Op::Constant(Constant::Int(val)) => {
                        let r = inst.results[0];
                        if let Some(bits) = int_bits(f.types[r.0]) {
                            let v = val & max_for_bits(bits);
                            range[r.0] = (v, v);
                        }
                    }
                    Op::Compare { .. } | Op::FloatCompare { .. } => {
                        range[inst.results[0].0] = (0, 1);
                    }
                    Op::Overflows { .. } => {
                        range[inst.results[1].0] = (0, 1);
                    }
                    Op::Binary { op, a, b: rhs, .. } => {
                        let r = inst.results[0];
                        let Some(bits) = int_bits(f.types[r.0]) else {
                            continue;
                        };
                        let max = max_for_bits(bits);
                        let (lo_a, hi_a) = eff_range(b, *a, &range);
                        let (lo_b, hi_b) = eff_range(b, *rhs, &range);
                        range[r.0] = match op {
                            Binary::Add => {
                                if u128::from(hi_a) + u128::from(hi_b) <= u128::from(max) {
                                    (lo_a + lo_b, hi_a + hi_b)
                                } else {
                                    (0, max)
                                }
                            }
                            Binary::Sub => {
                                if lo_a >= hi_b {
                                    (lo_a - hi_b, hi_a - lo_b)
                                } else if hi_a >= 1
                                    && matches!(branch_fact[b], Some(BranchFact::LessU(x, y)) if x == *rhs && y == *a)
                                {
                                    (1, hi_a.min(max))
                                } else if matches!(branch_fact[b], Some(BranchFact::GreaterEqU(x, y)) if x == *a && y == *rhs)
                                {
                                    (0, hi_a.min(max))
                                } else {
                                    (0, max)
                                }
                            }
                            Binary::Mul => {
                                if u128::from(hi_a) * u128::from(hi_b) <= u128::from(max) {
                                    (lo_a * lo_b, hi_a * hi_b)
                                } else {
                                    (0, max)
                                }
                            }
                            Binary::And => (0, hi_a.min(hi_b).min(max)),
                            Binary::RemU => {
                                if hi_b > 0 {
                                    (0, hi_a.min(hi_b - 1).min(max))
                                } else {
                                    (0, max)
                                }
                            }
                            Binary::DivU => {
                                match (lo_a.checked_div(hi_b), hi_a.checked_div(lo_b)) {
                                    (Some(lo), Some(hi)) => (lo, hi.min(max)),
                                    _ => (0, max),
                                }
                            }
                            Binary::ShiftRightU => match const_val[rhs.0] {
                                Some(k) if k < 64 => (lo_a >> k, (hi_a >> k).min(max)),
                                _ => (0, hi_a.min(max)),
                            },
                            Binary::ShiftLeft => match const_val[rhs.0] {
                                Some(k)
                                    if k < u64::from(bits)
                                        && (u128::from(hi_a) << k) <= u128::from(max) =>
                                {
                                    (lo_a << k, hi_a << k)
                                }
                                _ => (0, max),
                            },
                            _ => (0, max),
                        };
                    }
                    Op::Widen {
                        signed: false,
                        value,
                    } => {
                        let r = inst.results[0];
                        if let Some(bits) = int_bits(f.types[r.0]) {
                            let max = max_for_bits(bits);
                            let (lo, hi) = eff_range(b, *value, &range);
                            range[r.0] = (lo.min(max), hi.min(max));
                        }
                    }
                    Op::Narrow(value) => {
                        let r = inst.results[0];
                        if let Some(bits) = int_bits(f.types[r.0]) {
                            let max = max_for_bits(bits);
                            let (lo, hi) = eff_range(b, *value, &range);
                            range[r.0] = if hi <= max { (lo, hi) } else { (0, max) };
                        }
                    }
                    Op::Choose {
                        then, otherwise, ..
                    } => {
                        let r = inst.results[0];
                        if let Some(bits) = int_bits(f.types[r.0]) {
                            let max = max_for_bits(bits);
                            let (lo_t, hi_t) = eff_range(b, *then, &range);
                            let (lo_e, hi_e) = eff_range(b, *otherwise, &range);
                            range[r.0] = (lo_t.min(lo_e).min(max), hi_t.max(hi_e).min(max));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // 5. Identify narrow operations proven non-wrapping (when inputs are clean).
    let mut non_wrapping = vec![false; n];
    for &b in &rpo {
        for inst in &f.blocks[b].instructions {
            if inst.results.is_empty() {
                continue;
            }
            let r = inst.results[0];
            if !is_narrow(f.types[r.0]) {
                continue;
            }
            let bits = int_bits(f.types[r.0]).unwrap();
            let max = max_for_bits(bits);
            non_wrapping[r.0] = match &inst.op {
                Op::Binary { op, a, b: rhs, .. } => {
                    let (lo_a, hi_a) = eff_range(b, *a, &range);
                    let (_, hi_b) = eff_range(b, *rhs, &range);
                    match op {
                        Binary::Add => u128::from(hi_a) + u128::from(hi_b) <= u128::from(max),
                        Binary::Sub => {
                            lo_a >= hi_b
                                || matches!(branch_fact[b], Some(BranchFact::LessU(x, y)) if x == *rhs && y == *a)
                                || matches!(branch_fact[b], Some(BranchFact::GreaterEqU(x, y)) if x == *a && y == *rhs)
                        }
                        Binary::Mul => u128::from(hi_a) * u128::from(hi_b) <= u128::from(max),
                        Binary::ShiftLeft => matches!(
                            const_val[rhs.0],
                            Some(k) if k < u64::from(bits) && (u128::from(hi_a) << k) <= u128::from(max)
                        ),
                        _ => false,
                    }
                }
                Op::Narrow(value) => eff_range(b, *value, &range).1 <= max,
                _ => false,
            };
        }
    }

    // Helper: whether `arm` is a `Sub(a, b)` that cannot underflow under the
    // `Compare::LessU` condition of a `Choose` when that arm is selected.
    let choose_arm_guarded_clean = |on: Value, arm: Value, is_then: bool| -> bool {
        let Some(Def::Inst(cb, ci, _)) = defs[on.0] else {
            return false;
        };
        let Op::Compare {
            op: Compare::LessU,
            a: cmp_a,
            b: cmp_b,
            ..
        } = f.blocks[cb].instructions[ci].op
        else {
            return false;
        };
        let Some(Def::Inst(ab, ai, _)) = defs[arm.0] else {
            return false;
        };
        let Op::Binary {
            op: Binary::Sub,
            a: sub_a,
            b: sub_b,
            ..
        } = f.blocks[ab].instructions[ai].op
        else {
            return false;
        };
        if is_then {
            // `cmp_a < cmp_b`, so `cmp_b - cmp_a >= 1` cannot underflow.
            sub_a == cmp_b && sub_b == cmp_a
        } else {
            // `cmp_a >= cmp_b`, so `cmp_a - cmp_b >= 0` cannot underflow.
            sub_a == cmp_a && sub_b == cmp_b
        }
    };

    // Helper: whether `v` is a narrow instruction whose hardware op does not
    // naturally zero-extend and which is not proven non-wrapping.
    let would_emit_zext = |v: Value| -> bool {
        if !is_narrow(f.types[v.0]) || non_wrapping[v.0] {
            return false;
        }
        let Some(Def::Inst(ib, ii, ri)) = defs[v.0] else {
            return false;
        };
        match &f.blocks[ib].instructions[ii].op {
            Op::Binary { op, .. } => matches!(
                op,
                Binary::Add
                    | Binary::Sub
                    | Binary::Mul
                    | Binary::ShiftLeft
                    | Binary::ShiftRightS
                    | Binary::DivS
                    | Binary::RemS
                    | Binary::MulHighS
            ),
            Op::Narrow(_) | Op::Widen { signed: true, .. } | Op::IntFromFloat { .. } => true,
            Op::Overflows { .. } => ri == 0,
            _ => false,
        }
    };

    // 6. Backward demand propagation (`needs_clean`).
    let mut needs_clean = vec![false; n];
    let mut choose_needs_zext = vec![false; n];
    let mut worklist: Vec<Value> = Vec::new();
    let mark = |v: Value, needs_clean: &mut [bool], worklist: &mut Vec<Value>| {
        if is_narrow(f.types[v.0]) && !needs_clean[v.0] {
            needs_clean[v.0] = true;
            worklist.push(v);
        }
    };

    for &b in &rpo {
        let block = &f.blocks[b];
        for inst in &block.instructions {
            match &inst.op {
                Op::Compare { a, b, .. } | Op::Overflows { a, b, .. } => {
                    mark(*a, &mut needs_clean, &mut worklist);
                    mark(*b, &mut needs_clean, &mut worklist);
                }
                Op::Binary { op, a, b, .. } => match op {
                    Binary::ShiftRightU
                    | Binary::ShiftRightS
                    | Binary::DivU
                    | Binary::DivS
                    | Binary::RemU
                    | Binary::RemS
                    | Binary::MulHighU
                    | Binary::MulHighS => {
                        mark(*a, &mut needs_clean, &mut worklist);
                        mark(*b, &mut needs_clean, &mut worklist);
                    }
                    Binary::ShiftLeft => {
                        mark(*b, &mut needs_clean, &mut worklist);
                    }
                    Binary::Add
                    | Binary::Sub
                    | Binary::Mul
                    | Binary::And
                    | Binary::Or
                    | Binary::Xor => {}
                },
                Op::Widen { value, .. }
                | Op::FloatFromInt { value, .. }
                | Op::FloatFromBits(value)
                | Op::VectorSplat(value)
                | Op::VectorInsert { value, .. } => {
                    mark(*value, &mut needs_clean, &mut worklist);
                }
                Op::Choose { on, .. } => {
                    mark(*on, &mut needs_clean, &mut worklist);
                }
                Op::Call { args, .. } | Op::System { args, .. } => {
                    for &arg in args {
                        mark(arg, &mut needs_clean, &mut worklist);
                    }
                }
                Op::Store { .. } | Op::Narrow(_) => {}
                _ => {}
            }
        }
        match &block.end {
            End::Return(values) => {
                for &v in values {
                    mark(v, &mut needs_clean, &mut worklist);
                }
            }
            End::Switch { on, .. } => {
                mark(*on, &mut needs_clean, &mut worklist);
            }
            End::Jump(_) => {}
        }
    }

    while let Some(v) = worklist.pop() {
        let Some(def) = defs[v.0] else {
            continue;
        };
        match def {
            Def::Param(b, pi) => {
                for &(pred_b, ji) in &preds[b] {
                    let arg = jump_of(&f.blocks[pred_b].end, ji).args[pi];
                    mark(arg, &mut needs_clean, &mut worklist);
                }
            }
            Def::Inst(ib, ii, _) => {
                let op = &f.blocks[ib].instructions[ii].op;
                if non_wrapping[v.0] {
                    match op {
                        Op::Binary {
                            op: Binary::Add | Binary::Sub | Binary::Mul,
                            a,
                            b,
                            ..
                        } => {
                            mark(*a, &mut needs_clean, &mut worklist);
                            mark(*b, &mut needs_clean, &mut worklist);
                        }
                        Op::Binary {
                            op: Binary::ShiftLeft,
                            a,
                            ..
                        } => {
                            mark(*a, &mut needs_clean, &mut worklist);
                        }
                        Op::Narrow(val) => {
                            mark(*val, &mut needs_clean, &mut worklist);
                        }
                        _ => {}
                    }
                    continue;
                }
                match op {
                    Op::Binary {
                        op: Binary::Or | Binary::Xor,
                        a,
                        b,
                        ..
                    } => {
                        mark(*a, &mut needs_clean, &mut worklist);
                        mark(*b, &mut needs_clean, &mut worklist);
                    }
                    Op::Binary {
                        op: Binary::And,
                        a,
                        b,
                        ..
                    } => {
                        if const_val[a.0].is_none() && const_val[b.0].is_none() {
                            mark(*a, &mut needs_clean, &mut worklist);
                            mark(*b, &mut needs_clean, &mut worklist);
                        }
                    }
                    Op::Choose {
                        on,
                        then,
                        otherwise,
                        secret: false,
                    } => {
                        let then_ok = choose_arm_guarded_clean(*on, *then, true);
                        let else_ok = choose_arm_guarded_clean(*on, *otherwise, false);
                        if !then_ok
                            && !else_ok
                            && would_emit_zext(*then)
                            && would_emit_zext(*otherwise)
                        {
                            choose_needs_zext[v.0] = true;
                        } else {
                            if !then_ok {
                                mark(*then, &mut needs_clean, &mut worklist);
                            }
                            if !else_ok {
                                mark(*otherwise, &mut needs_clean, &mut worklist);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let needs_zext = (0..n).map(|i| needs_clean[i] && !non_wrapping[i]).collect();

    NarrowInfo {
        needs_zext,
        choose_needs_zext,
    }
}
