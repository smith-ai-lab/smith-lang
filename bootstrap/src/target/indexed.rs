//! What every target shares about folding address arithmetic into a load or a
//! store: `[base + disp]` and `[base + index * scale + disp]`.

use crate::scalar::{Binary, Block, Function, Op, Value};

/// How a folded load or store reaches memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Address {
    /// `[base + disp]`.
    Displaced { base: Value, disp: i32 },
    /// `[base + index * scale + disp]`, with `scale` in `{1, 2, 4, 8, 16}`
    /// (as allowed by the target) and `disp == 0` on targets without a
    /// displaced indexed mode.
    Indexed {
        base: Value,
        index: Value,
        scale: u8,
        disp: i32,
    },
}

/// What a target does with an instruction of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folded {
    /// Makes the instruction as it is.
    No,
    /// Makes nothing, as the load or store that reads what it makes takes its place.
    Skipped,
    /// A load whose address is folded into the instruction.
    Load(Address),
    /// A store whose address is folded into the instruction.
    Store(Address),
}

/// What addressing modes a target supports for a load or store of `width` bytes.
#[derive(Clone, Copy)]
pub struct Support {
    /// Whether `[base + disp]` is supported for a load or store of `width`
    /// bytes, returning the signed displacement if it fits the target's encoding.
    pub displaced: fn(u64, u32) -> Option<i32>,
    /// Whether `[base + index * scale]` is supported for a load or store of
    /// `width` bytes.
    pub indexed: fn(u8, u32) -> bool,
    /// Whether `[base + index * scale + disp]` is supported as one instruction.
    pub indexed_displaced: bool,
}

/// Matches a `Mul` by 2, 4, 8, or 16, or a `ShiftLeft` by 1, 2, 3, or 4,
/// returning `(index, scale)`.
fn scaled(f: &Function, constants: &[Option<u64>], op: &Op) -> Option<(Value, u8)> {
    let (index, scale) = match op {
        Op::Binary {
            op: Binary::Mul,
            a,
            b,
            secret: false,
        } => match (constants[a.0], constants[b.0]) {
            (None, Some(n)) => (*a, n),
            (Some(n), None) => (*b, n),
            _ => return None,
        },
        Op::Binary {
            op: Binary::ShiftLeft,
            a,
            b,
            secret: false,
        } => {
            if constants[a.0].is_some() {
                return None;
            }
            let shift = constants[b.0]?;
            if !(1..=4).contains(&shift) {
                return None;
            }
            (*a, 1u64 << shift)
        }
        _ => return None,
    };
    if ![2, 4, 8, 16].contains(&scale) || f.types[index.0].bytes() != 8 {
        return None;
    }
    Some((index, scale as u8))
}

/// For each instruction of each block, whether it is a load or a store whose
/// address is a base plus a constant offset, a base plus a (possibly scaled)
/// index, or (on targets that support it) both, which the target writes as one
/// memory instruction, and the arithmetic instructions it makes no instruction
/// of. Each folded instruction comes immediately before the one that consumes
/// it, apart from constants that the target holds or that only the folded
/// instruction reads, and nothing else reads what any folded instruction makes,
/// so the base and index remain in their homes when the memory access runs.
pub fn memory(
    f: &Function,
    constants: &[Option<u64>],
    held: &[bool],
    support: Support,
) -> Vec<Vec<Folded>> {
    let mut reads = vec![0usize; f.types.len()];
    for block in &f.blocks {
        let operands = block.instructions.iter().flat_map(|i| i.op.operands());
        for v in operands.chain(block.end.operands()) {
            reads[v.0] += 1;
        }
    }
    let single_result = |at: usize, block: &Block, v: Value| -> bool {
        block.instructions[at].results == [v] && reads[v.0] == 1
    };
    // The instruction before `at` that is not a held constant and not the
    // single-use constant `skip_const` whose only reader is being folded away.
    let before = |block: &Block, at: usize, skip_const: Option<Value>| -> Option<usize> {
        (0..at).rev().find(|&j| {
            let inst = &block.instructions[j];
            if matches!(&inst.op, Op::Constant(_)) {
                let r = inst.results[0];
                if held[r.0] || (skip_const == Some(r) && reads[r.0] == 1) {
                    return false;
                }
            }
            true
        })
    };
    // Splits `Add(a, b)` into `(base, const_value, const_val)` when one side
    // is a constant integer and the other is an 8-byte non-constant value.
    let as_displaced = |a: Value, b: Value| -> Option<(Value, Value, u64)> {
        let (base, c_val, n) = match (constants[a.0], constants[b.0]) {
            (None, Some(n)) => (a, b, n),
            (Some(n), None) => (b, a, n),
            _ => return None,
        };
        (f.types[base.0].bytes() == 8).then_some((base, c_val, n))
    };
    // Tries to match `Add(a, b)` at `add_idx` as `base + index * scale`
    // (with an optional preceding `Mul`/`ShiftLeft` at `before(add_idx)`).
    // Returns `(base, index, scale, optional_mul_idx)`.
    let match_indexed = |block: &Block,
                         add_idx: usize,
                         a: Value,
                         b: Value,
                         width: u32|
     -> Option<(Value, Value, u8, Option<usize>)> {
        if constants[a.0].is_some() || constants[b.0].is_some() {
            return None;
        }
        if let Some(mul) = before(block, add_idx, None)
            && let Some((index, scale)) = scaled(f, constants, &block.instructions[mul].op)
            && (support.indexed)(scale, width)
        {
            let base = match (a, b) {
                (base, prod) if single_result(mul, block, prod) && base != prod => Some(base),
                (prod, base) if single_result(mul, block, prod) && base != prod => Some(base),
                _ => None,
            };
            if let Some(base) = base
                && f.types[base.0].bytes() == 8
            {
                return Some((base, index, scale, Some(mul)));
            }
        }
        if (support.indexed)(1, width) && f.types[a.0].bytes() == 8 && f.types[b.0].bytes() == 8 {
            return Some((a, b, 1, None));
        }
        None
    };

    f.blocks
        .iter()
        .map(|block| {
            let mut folded = vec![Folded::No; block.instructions.len()];
            for (k, i) in block.instructions.iter().enumerate() {
                let (is_load, ty, address, stored) = match &i.op {
                    Op::Load { ty, address } => (true, *ty, *address, None),
                    Op::Store { ty, address, value } => (false, *ty, *address, Some(*value)),
                    _ => continue,
                };
                let width = ty.bytes() as u32;
                let Some(add) = before(block, k, None) else {
                    continue;
                };
                let Op::Binary {
                    op: Binary::Add,
                    a,
                    b,
                    secret: false,
                } = block.instructions[add].op
                else {
                    continue;
                };
                if !single_result(add, block, address) || stored == Some(address) {
                    continue;
                }

                let mut skipped = [None; 3];
                let mut chosen: Option<Address> = None;

                if let Some((base, c_val, disp_u64)) = as_displaced(a, b) {
                    if let Some(disp) = (support.displaced)(disp_u64, width) {
                        // Try folding a preceding `Add` into this displacement.
                        if let Some(prev) = before(block, add, Some(c_val))
                            && single_result(prev, block, base)
                            && let Op::Binary {
                                op: Binary::Add,
                                a: pa,
                                b: pb,
                                secret: false,
                            } = block.instructions[prev].op
                        {
                            if let Some((inner_base, _, d2)) = as_displaced(pa, pb)
                                && let Some(combined) =
                                    (support.displaced)(disp_u64.wrapping_add(d2), width)
                            {
                                skipped = [Some(prev), Some(add), None];
                                chosen = Some(Address::Displaced {
                                    base: inner_base,
                                    disp: combined,
                                });
                            } else if support.indexed_displaced
                                && let Some((inner_base, index, scale, mul)) =
                                    match_indexed(block, prev, pa, pb, width)
                            {
                                skipped = [mul, Some(prev), Some(add)];
                                chosen = Some(Address::Indexed {
                                    base: inner_base,
                                    index,
                                    scale,
                                    disp,
                                });
                            }
                        }
                        if chosen.is_none() {
                            skipped = [Some(add), None, None];
                            chosen = Some(Address::Displaced { base, disp });
                        }
                    }
                } else if let Some((base, index, scale, mul)) =
                    match_indexed(block, add, a, b, width)
                {
                    if support.indexed_displaced {
                        // Try folding a preceding `base = Add(inner_base, disp)` into
                        // `[inner_base + index * scale + disp]`.
                        let before_chain = mul.unwrap_or(add);
                        let mul_const = mul.and_then(|m| match block.instructions[m].op {
                            Op::Binary { a: ma, b: mb, .. } => {
                                if constants[mb.0].is_some() {
                                    Some(mb)
                                } else if constants[ma.0].is_some() {
                                    Some(ma)
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        });
                        if let Some(prev) = before(block, before_chain, mul_const)
                            && let Op::Binary {
                                op: Binary::Add,
                                a: pa,
                                b: pb,
                                secret: false,
                            } = block.instructions[prev].op
                            && let Some((inner_base, _, d)) = as_displaced(pa, pb)
                            && let Some(disp) = (support.displaced)(d, width)
                        {
                            if single_result(prev, block, base) && base != index {
                                skipped = [Some(prev), mul, Some(add)];
                                chosen = Some(Address::Indexed {
                                    base: inner_base,
                                    index,
                                    scale,
                                    disp,
                                });
                            } else if scale == 1
                                && single_result(prev, block, index)
                                && base != index
                            {
                                // `Add(index, Add(inner_base, disp))` with scale 1.
                                skipped = [Some(prev), None, Some(add)];
                                chosen = Some(Address::Indexed {
                                    base: inner_base,
                                    index: base,
                                    scale: 1,
                                    disp,
                                });
                            }
                        }
                    }
                    if chosen.is_none() {
                        skipped = [mul, Some(add), None];
                        chosen = Some(Address::Indexed {
                            base,
                            index,
                            scale,
                            disp: 0,
                        });
                    }
                }

                if let Some(addr) = chosen {
                    for s in skipped.into_iter().flatten() {
                        folded[s] = Folded::Skipped;
                    }
                    folded[k] = if is_load {
                        Folded::Load(addr)
                    } else {
                        Folded::Store(addr)
                    };
                }
            }
            folded
        })
        .collect()
}
