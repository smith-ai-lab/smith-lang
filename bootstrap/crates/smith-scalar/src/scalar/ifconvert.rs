//! A step of `remove`: replaces small, pure, non-trapping two-way `Switch`
//! diamonds (and triangles) with `Op::Choose` instructions, so targets lower
//! them to conditional moves (`cmov` on x86-64, `csel` on arm64) instead of
//! branches.
//!
//! A reachable block `b` ending in a two-way `End::Switch { on, jumps: [j0, j1] }`
//! where `on` has type `Bits::B8` is if-converted when:
//! - Both arms reach the same target block via `End::Jump`, or both end in
//!   `End::Return`, with at most one arm block per side (either a direct jump
//!   to the join block, or a single-predecessor block other than entry and `b`
//!   whose definitions are not used outside it).
//! - Every instruction in each arm block is pure and non-trapping (as
//!   `hoist::safe_pure` defines: no `Load`, `Store`, `Call`, `System`, `Frame`,
//!   or integer `DivU`/`DivS`/`RemU`/`RemS`).
//! - Each arm has at most `MAX_ARM_OPS` non-constant instructions, both arms
//!   together have at most `MAX_TOTAL_OPS` non-constant instructions, and at
//!   most `MAX_CHOICES` result slots differ between the two arms.

use super::graph::{self, jumps};
use super::hoist::safe_pure;
use super::{Bits, Block, End, Function, Instruction, Jump, Op, Place, Type, Value};

/// Maximum number of if-conversion passes run per function in `remove`, so
/// small nested `if/else` diamonds can fold bottom-up while staying linear.
pub(super) const PASSES: usize = 3;

/// Maximum non-constant instructions allowed in a single arm block.
const MAX_ARM_OPS: usize = 4;

/// Maximum non-constant instructions allowed across both arm blocks combined.
const MAX_TOTAL_OPS: usize = 6;

/// Maximum number of differing result values lowered to `Op::Choose`.
const MAX_CHOICES: usize = 4;

enum Outcome {
    Jump(usize),
    Return,
}

struct Diamond {
    outcome: Outcome,
    arm0: Option<usize>,
    arm1: Option<usize>,
}

/// Replaces eligible small pure two-way `Switch` diamonds in `f` with
/// `Op::Choose` instructions, returning whether any block was changed.
pub(super) fn transform(f: &mut Function) -> bool {
    let has_candidate = f.blocks.iter().any(|block| {
        matches!(
            &block.end,
            End::Switch { on, jumps }
                if jumps.len() == 2 && f.types[on.0] == Type::Int(Bits::B8)
        )
    });
    if !has_candidate {
        return false;
    }

    let n = f.blocks.len();
    let mut order = graph::reverse_postorder(f);
    let mut reached = vec![false; n];
    for &b in &order {
        reached[b] = true;
    }
    // Walk postorder (inner diamonds before outer ones).
    order.reverse();

    let mut preds = vec![0usize; n];
    for (b, block) in f.blocks.iter().enumerate() {
        if !reached[b] {
            continue;
        }
        for j in jumps(&block.end) {
            preds[j.block] += 1;
        }
    }

    let used_outside = defined_used_outside(f, &reached);
    let mut consumed = vec![false; n];
    let mut changed = false;

    for b in order {
        if consumed[b] {
            continue;
        }
        let End::Switch { on, jumps } = &f.blocks[b].end else {
            continue;
        };
        if jumps.len() != 2 || f.types[on.0] != Type::Int(Bits::B8) {
            continue;
        }
        let on = *on;
        let b0 = jumps[0].block;
        let b1 = jumps[1].block;

        let Some(diamond) = classify(f, b, b0, b1, &preds, &used_outside, &consumed) else {
            continue;
        };

        let ops0 = diamond.arm0.map_or(0, |a| non_const_ops(&f.blocks[a]));
        let ops1 = diamond.arm1.map_or(0, |a| non_const_ops(&f.blocks[a]));
        if ops0 > MAX_ARM_OPS || ops1 > MAX_ARM_OPS || ops0 + ops1 > MAX_TOTAL_OPS {
            continue;
        }

        let End::Switch { jumps, .. } = &f.blocks[b].end else {
            unreachable!()
        };
        let args0 = resolved_args(f, diamond.arm0, &jumps[0].args);
        let args1 = resolved_args(f, diamond.arm1, &jumps[1].args);
        debug_assert_eq!(args0.len(), args1.len());

        let differing = args0.iter().zip(&args1).filter(|(a, b)| a != b).count();
        if differing > MAX_CHOICES {
            continue;
        }

        let End::Switch { jumps, .. } =
            std::mem::replace(&mut f.blocks[b].end, End::Return(Vec::new()))
        else {
            unreachable!()
        };
        let [j0, j1] = <[Jump; 2]>::try_from(jumps).expect("two-way switch");

        let (insts0, out0) = take_arm(f, diamond.arm0, j0.args, &mut consumed);
        let (insts1, out1) = take_arm(f, diamond.arm1, j1.args, &mut consumed);

        // If `on` is produced by a trailing `Compare` in `b` that neither arm
        // reads, keep that `Compare` immediately before the `Choose` so
        // `branch::before_choice` emits `cmp` + `cmov`/`csel` directly.
        let trailing_cmp = f.blocks[b]
            .instructions
            .last()
            .is_some_and(|i| i.results == [on] && matches!(i.op, Op::Compare { .. }))
            && !insts0
                .iter()
                .chain(&insts1)
                .any(|i| i.op.operands().any(|v| v == on));
        let saved_cmp = if trailing_cmp {
            f.blocks[b].instructions.pop()
        } else {
            None
        };

        f.blocks[b].instructions.extend(insts0);
        f.blocks[b].instructions.extend(insts1);
        if let Some(cmp) = saved_cmp {
            f.blocks[b].instructions.push(cmp);
        }

        let mut chosen = Vec::with_capacity(out0.len());
        for (v0, v1) in out0.into_iter().zip(out1) {
            if v0 == v1 {
                chosen.push(v0);
            } else {
                let ty = f.types[v0.0];
                let r = Value(f.types.len());
                f.types.push(ty);
                f.blocks[b].instructions.push(Instruction {
                    results: vec![r],
                    op: Op::Choose {
                        on,
                        then: v1,
                        otherwise: v0,
                        secret: false,
                    },
                    at: Place::NONE,
                });
                chosen.push(r);
            }
        }

        f.blocks[b].end = match diamond.outcome {
            Outcome::Jump(join) => End::Jump(Jump {
                block: join,
                args: chosen,
            }),
            Outcome::Return => End::Return(chosen),
        };
        changed = true;
    }

    changed
}

/// Identifies whether the two-way switch at `b` targeting `b0` (`on == 0`) and
/// `b1` (`on != 0`) forms an eligible diamond, triangle, or direct join.
fn classify(
    f: &Function,
    b: usize,
    b0: usize,
    b1: usize,
    preds: &[usize],
    used_outside: &[bool],
    consumed: &[bool],
) -> Option<Diamond> {
    if b0 == b1 {
        return Some(Diamond {
            outcome: Outcome::Jump(b0),
            arm0: None,
            arm1: None,
        });
    }

    let ok0 = eligible_arm(f, b, b0, preds, used_outside, consumed);
    let ok1 = eligible_arm(f, b, b1, preds, used_outside, consumed);

    // Triangle: arm 0 runs `b0` and jumps to `b1`, arm 1 jumps directly to `b1`.
    if ok0 && matches!(&f.blocks[b0].end, End::Jump(next0) if next0.block == b1) {
        return Some(Diamond {
            outcome: Outcome::Jump(b1),
            arm0: Some(b0),
            arm1: None,
        });
    }

    // Triangle: arm 0 jumps directly to `b0`, arm 1 runs `b1` and jumps to `b0`.
    if ok1 && matches!(&f.blocks[b1].end, End::Jump(next1) if next1.block == b0) {
        return Some(Diamond {
            outcome: Outcome::Jump(b0),
            arm0: None,
            arm1: Some(b1),
        });
    }

    // Full diamond: both `b0` and `b1` are eligible arm blocks with a common
    // destination (same jump target or both returning).
    if ok0 && ok1 {
        match (&f.blocks[b0].end, &f.blocks[b1].end) {
            (End::Jump(next0), End::Jump(next1)) if next0.block == next1.block => {
                return Some(Diamond {
                    outcome: Outcome::Jump(next0.block),
                    arm0: Some(b0),
                    arm1: Some(b1),
                });
            }
            (End::Return(_), End::Return(_)) => {
                return Some(Diamond {
                    outcome: Outcome::Return,
                    arm0: Some(b0),
                    arm1: Some(b1),
                });
            }
            _ => {}
        }
    }

    None
}

/// Whether `arm` is a single-predecessor, pure, non-trapping block whose
/// definitions are not used outside it and that does not self-loop.
fn eligible_arm(
    f: &Function,
    branch: usize,
    arm: usize,
    preds: &[usize],
    used_outside: &[bool],
    consumed: &[bool],
) -> bool {
    if arm == 0 || arm == branch || consumed[arm] || preds[arm] != 1 || used_outside[arm] {
        return false;
    }
    let block = &f.blocks[arm];
    match &block.end {
        End::Jump(j) if j.block != arm => {}
        End::Return(_) => {}
        _ => return false,
    }
    block.instructions.iter().all(|i| safe_pure(&i.op))
}

fn non_const_ops(block: &Block) -> usize {
    block
        .instructions
        .iter()
        .filter(|i| !matches!(i.op, Op::Constant(_)))
        .count()
}

/// Computes the outgoing argument values of an arm without mutating `f`, so we
/// can count how many slots differ before committing to if-conversion.
fn resolved_args(f: &Function, arm: Option<usize>, entry_args: &[Value]) -> Vec<Value> {
    let Some(arm) = arm else {
        return entry_args.to_vec();
    };
    let block = &f.blocks[arm];
    let raw = match &block.end {
        End::Jump(j) => &j.args,
        End::Return(vals) => vals,
        End::Switch { .. } => unreachable!(),
    };
    if block.params.is_empty() {
        return raw.clone();
    }
    raw.iter()
        .map(|&v| subst_param(&block.params, entry_args, v))
        .collect()
}

/// Moves an arm's instructions out of `f.blocks[arm]` (if any), substituting
/// its parameters with `entry_args`, and returns `(instructions, out_args)`.
fn take_arm(
    f: &mut Function,
    arm: Option<usize>,
    entry_args: Vec<Value>,
    consumed: &mut [bool],
) -> (Vec<Instruction>, Vec<Value>) {
    let Some(arm) = arm else {
        return (Vec::new(), entry_args);
    };
    consumed[arm] = true;
    let Block {
        params,
        mut instructions,
        end,
    } = std::mem::replace(
        &mut f.blocks[arm],
        Block {
            params: Vec::new(),
            instructions: Vec::new(),
            end: End::Return(Vec::new()),
        },
    );
    let mut out = match end {
        End::Jump(j) => j.args,
        End::Return(vals) => vals,
        End::Switch { .. } => unreachable!(),
    };
    if !params.is_empty() {
        let map = |v: Value| subst_param(&params, &entry_args, v);
        for i in &mut instructions {
            i.op.rename(&map);
        }
        for v in &mut out {
            *v = map(*v);
        }
    }
    (instructions, out)
}

fn subst_param(params: &[Value], args: &[Value], v: Value) -> Value {
    match params.iter().position(|&p| p == v) {
        Some(k) => args[k],
        None => v,
    }
}

/// For each block, whether any value it defines (parameter or instruction
/// result) is read in a different reachable block.
fn defined_used_outside(f: &Function, reached: &[bool]) -> Vec<bool> {
    let mut owner = vec![usize::MAX; f.types.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        if !reached[b] {
            continue;
        }
        for &p in &block.params {
            owner[p.0] = b;
        }
        for i in &block.instructions {
            for &r in &i.results {
                owner[r.0] = b;
            }
        }
    }
    let mut outside = vec![false; f.blocks.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        if !reached[b] {
            continue;
        }
        let operands = block
            .instructions
            .iter()
            .flat_map(|i| i.op.operands())
            .chain(block.end.operands());
        for v in operands {
            let def = owner[v.0];
            if def != usize::MAX && def != b {
                outside[def] = true;
            }
        }
    }
    outside
}
