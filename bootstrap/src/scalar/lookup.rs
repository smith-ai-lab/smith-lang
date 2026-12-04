//! A step of `remove`: replaces a `Switch` whose jumps all yield compile-time
//! constants with a static table in `Program::data` and `Op::Load`
//! instructions.
//!
//! When every jump of a `Switch` with at least `MIN_JUMPS` entries leads to the
//! same block (or all return) and every value passed or returned is either the
//! same SSA value across all entries or a compile-time constant, the table of
//! varying constants is stored once in the program's read-only data and read by
//! indexing with the `Switch` value. This turns dense constant-result `match`
//! expressions (such as byte classification or `Byte -> Option[0..6]`) into a
//! single bounds check and static load with no indirect jump or branch chain.

use super::graph::jumps;
use super::{
    Binary, Bits, Constant, Datum, End, FloatBits, Function, Instruction, Jump, Op, Place, Type,
    Value, element,
};

/// The fewest `Switch` entries a lookup table replaces. Two-way switches are
/// branches or conditional moves, and three-way switches are two comparisons.
const MIN_JUMPS: usize = 4;

/// The largest static table in bytes that `lookup` builds for a single
/// `Switch`.
const MAX_TABLE_BYTES: u64 = 16 * 1024;

enum Outcome {
    Jump { block: usize, args: Vec<Value> },
    Return(Vec<Value>),
}

enum Slot {
    SameValue(Value),
    SameConst(Constant, Type),
    Table(Type, Vec<Constant>),
}

/// Replaces every eligible constant-result `Switch` in `f` with loads from a
/// static table in `data`, returning whether any `Switch` was replaced.
pub(super) fn transform(f: &mut Function, data: &mut Vec<Datum>) -> bool {
    let reached = reachable(f);
    let used_outside = defined_used_outside(f);
    let mut consts = vec![None; f.types.len()];
    for block in &f.blocks {
        for i in &block.instructions {
            if let (Op::Constant(c), [r]) = (&i.op, &i.results[..]) {
                consts[r.0] = Some(*c);
            }
        }
    }

    let mut changed = false;
    for (b, &is_reached) in reached.iter().enumerate() {
        if !is_reached {
            continue;
        }
        let End::Switch { on, jumps } = &f.blocks[b].end else {
            continue;
        };
        if jumps.len() < MIN_JUMPS {
            continue;
        }
        let on = *on;
        let outcomes: Vec<Outcome> = jumps.iter().map(|j| resolve(f, j, &used_outside)).collect();
        let did = if let Some(dest) = single_dest(&outcomes) {
            lower_single(f, data, b, on, &consts, &outcomes, dest)
        } else if let Some(targets) = two_jump_dests(&outcomes) {
            lower_two(f, data, b, on, &consts, &outcomes, targets)
        } else {
            false
        };
        if did {
            changed = true;
            consts.resize(f.types.len(), None);
            for i in &f.blocks[b].instructions {
                if let (Op::Constant(c), [r]) = (&i.op, &i.results[..]) {
                    consts[r.0] = Some(*c);
                }
            }
        }
    }
    changed
}

fn single_dest(outcomes: &[Outcome]) -> Option<Option<usize>> {
    match &outcomes[0] {
        Outcome::Jump { block, args } => {
            let target = *block;
            let arity = args.len();
            if arity > 0
                && outcomes.iter().all(|o| {
                    matches!(o, Outcome::Jump { block, args } if *block == target && args.len() == arity)
                })
            {
                Some(Some(target))
            } else {
                None
            }
        }
        Outcome::Return(vals) => {
            let arity = vals.len();
            if arity > 0
                && outcomes
                    .iter()
                    .all(|o| matches!(o, Outcome::Return(v) if v.len() == arity))
            {
                Some(None)
            } else {
                None
            }
        }
    }
}

fn two_jump_dests(outcomes: &[Outcome]) -> Option<(usize, usize)> {
    let Outcome::Jump { block: b0, .. } = outcomes[0] else {
        return None;
    };
    let mut b1 = None;
    for o in outcomes {
        let Outcome::Jump { block, .. } = *o else {
            return None;
        };
        if block == b0 {
            continue;
        }
        match b1 {
            None => b1 = Some(block),
            Some(other) if other == block => {}
            Some(_) => return None,
        }
    }
    b1.map(|b1| (b0, b1))
}

fn lower_single(
    f: &mut Function,
    data: &mut Vec<Datum>,
    b: usize,
    on: Value,
    consts: &[Option<Constant>],
    outcomes: &[Outcome],
    dest: Option<usize>,
) -> bool {
    let arity = match &outcomes[0] {
        Outcome::Jump { args, .. } | Outcome::Return(args) => args.len(),
    };
    let all_rows: Vec<&[Value]> = outcomes
        .iter()
        .map(|o| match o {
            Outcome::Jump { args, .. } | Outcome::Return(args) => args.as_slice(),
        })
        .collect();
    let Some(slots) = classify_slots(f, consts, &all_rows, arity) else {
        return false;
    };

    let table_indices: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| matches!(s, Slot::Table(..)).then_some(idx))
        .collect();

    if table_indices.is_empty() {
        let results: Vec<Value> = slots
            .into_iter()
            .map(|slot| match slot {
                Slot::SameValue(v) => v,
                Slot::SameConst(c, ty) => emit(f, b, Op::Constant(c), ty),
                Slot::Table(..) => unreachable!(),
            })
            .collect();
        f.blocks[b].end = match dest {
            Some(block) => End::Jump(Jump {
                block,
                args: results,
            }),
            None => End::Return(results),
        };
        return true;
    }

    let columns: Vec<(Type, Vec<Constant>)> = table_indices
        .iter()
        .map(|&idx| match &slots[idx] {
            Slot::Table(ty, values) => (*ty, values.clone()),
            _ => unreachable!(),
        })
        .collect();
    let Some(loaded) = emit_table_loads(f, data, b, on, outcomes.len(), &columns) else {
        return false;
    };

    let mut loaded_iter = loaded.into_iter();
    let results: Vec<Value> = slots
        .into_iter()
        .map(|slot| match slot {
            Slot::SameValue(v) => v,
            Slot::SameConst(c, ty) => emit(f, b, Op::Constant(c), ty),
            Slot::Table(..) => loaded_iter.next().unwrap(),
        })
        .collect();

    f.blocks[b].end = match dest {
        Some(block) => End::Jump(Jump {
            block,
            args: results,
        }),
        None => End::Return(results),
    };
    true
}

fn lower_two(
    f: &mut Function,
    data: &mut Vec<Datum>,
    b: usize,
    on: Value,
    consts: &[Option<Constant>],
    outcomes: &[Outcome],
    (b0, b1): (usize, usize),
) -> bool {
    let mut rows0 = Vec::new();
    let mut rows1 = Vec::new();
    let mut tags = Vec::with_capacity(outcomes.len());
    for o in outcomes {
        let Outcome::Jump { block, args } = o else {
            return false;
        };
        if *block == b0 {
            tags.push(Constant::Int(0));
            rows0.push(args.as_slice());
        } else {
            tags.push(Constant::Int(1));
            rows1.push(args.as_slice());
        }
    }
    let arity0 = rows0[0].len();
    let arity1 = rows1[0].len();
    if !rows0.iter().all(|r| r.len() == arity0) || !rows1.iter().all(|r| r.len() == arity1) {
        return false;
    }
    let Some(slots0) = classify_slots(f, consts, &rows0, arity0) else {
        return false;
    };
    let Some(slots1) = classify_slots(f, consts, &rows1, arity1) else {
        return false;
    };

    let mut columns: Vec<(Type, Vec<Constant>)> = vec![(Type::Int(Bits::B8), tags)];
    let mut col_for_0 = vec![None; arity0];
    let mut col_for_1 = vec![None; arity1];

    for (s, slot) in slots0.iter().enumerate() {
        if let Slot::Table(ty, vals) = slot {
            let mut full = Vec::with_capacity(outcomes.len());
            let mut it = vals.iter();
            for o in outcomes {
                if matches!(o, Outcome::Jump { block, .. } if *block == b0) {
                    full.push(*it.next().unwrap());
                } else {
                    full.push(zero_const(*ty));
                }
            }
            col_for_0[s] = Some(columns.len());
            columns.push((*ty, full));
        }
    }
    for (s, slot) in slots1.iter().enumerate() {
        if let Slot::Table(ty, vals) = slot {
            let mut full = Vec::with_capacity(outcomes.len());
            let mut it = vals.iter();
            for o in outcomes {
                if matches!(o, Outcome::Jump { block, .. } if *block == b1) {
                    full.push(*it.next().unwrap());
                } else {
                    full.push(zero_const(*ty));
                }
            }
            col_for_1[s] = Some(columns.len());
            columns.push((*ty, full));
        }
    }

    let Some(loaded) = emit_table_loads(f, data, b, on, outcomes.len(), &columns) else {
        return false;
    };
    let tag = loaded[0];
    let args0: Vec<Value> = slots0
        .into_iter()
        .enumerate()
        .map(|(s, slot)| match slot {
            Slot::SameValue(v) => v,
            Slot::SameConst(c, ty) => emit(f, b, Op::Constant(c), ty),
            Slot::Table(..) => loaded[col_for_0[s].unwrap()],
        })
        .collect();
    let args1: Vec<Value> = slots1
        .into_iter()
        .enumerate()
        .map(|(s, slot)| match slot {
            Slot::SameValue(v) => v,
            Slot::SameConst(c, ty) => emit(f, b, Op::Constant(c), ty),
            Slot::Table(..) => loaded[col_for_1[s].unwrap()],
        })
        .collect();

    f.blocks[b].end = End::Switch {
        on: tag,
        jumps: vec![
            Jump {
                block: b0,
                args: args0,
            },
            Jump {
                block: b1,
                args: args1,
            },
        ],
    };
    true
}

fn zero_const(ty: Type) -> Constant {
    match ty {
        Type::Int(_) => Constant::Int(0),
        Type::Float(_) => Constant::Float(0),
        Type::Address => Constant::Null,
        Type::Vector(_) => unreachable!(),
    }
}

fn emit_table_loads(
    f: &mut Function,
    data: &mut Vec<Datum>,
    b: usize,
    on: Value,
    count: usize,
    columns: &[(Type, Vec<Constant>)],
) -> Option<Vec<Value>> {
    let loaded_types: Vec<Type> = columns.iter().map(|(ty, _)| *ty).collect();
    let (places, stride) = element(&loaded_types);
    let table_bytes = (count as u64).checked_mul(stride)?;
    if table_bytes > MAX_TABLE_BYTES {
        return None;
    }

    let mut bytes = vec![0u8; table_bytes as usize];
    let mut addresses = Vec::new();
    for i in 0..count {
        let base = i * stride as usize;
        for ((ty, values), &place) in columns.iter().zip(&places) {
            let at = base + place as usize;
            let width = ty.bytes() as usize;
            match values[i] {
                Constant::Int(v) | Constant::Float(v) => {
                    bytes[at..at + width].copy_from_slice(&v.to_le_bytes()[..width]);
                }
                Constant::Null => {}
                Constant::Data(d) => {
                    addresses.push((at, d));
                }
                Constant::Vector(..) => unreachable!(),
            }
        }
    }
    let datum_id = add_datum(data, Datum { bytes, addresses });

    let idx = if f.types[on.0] == Type::Int(Bits::B64) {
        on
    } else {
        emit(
            f,
            b,
            Op::Widen {
                signed: false,
                value: on,
            },
            Type::Int(Bits::B64),
        )
    };
    let offset = if stride == 1 {
        idx
    } else if stride.is_power_of_two() {
        let shift = emit(
            f,
            b,
            Op::Constant(Constant::Int(u64::from(stride.trailing_zeros()))),
            Type::Int(Bits::B64),
        );
        emit(
            f,
            b,
            Op::Binary {
                op: Binary::ShiftLeft,
                a: idx,
                b: shift,
            },
            Type::Int(Bits::B64),
        )
    } else {
        let stride_val = emit(
            f,
            b,
            Op::Constant(Constant::Int(stride)),
            Type::Int(Bits::B64),
        );
        emit(
            f,
            b,
            Op::Binary {
                op: Binary::Mul,
                a: idx,
                b: stride_val,
            },
            Type::Int(Bits::B64),
        )
    };
    let table_addr = emit(f, b, Op::Constant(Constant::Data(datum_id)), Type::Address);
    let entry_ptr = emit(
        f,
        b,
        Op::Binary {
            op: Binary::Add,
            a: table_addr,
            b: offset,
        },
        Type::Address,
    );

    let mut loaded = Vec::with_capacity(columns.len());
    for (&ty, &place) in loaded_types.iter().zip(&places) {
        let ptr = if place == 0 {
            entry_ptr
        } else {
            let off = emit(
                f,
                b,
                Op::Constant(Constant::Int(place)),
                Type::Int(Bits::B64),
            );
            emit(
                f,
                b,
                Op::Binary {
                    op: Binary::Add,
                    a: entry_ptr,
                    b: off,
                },
                Type::Address,
            )
        };
        loaded.push(emit(f, b, Op::Load { ty, address: ptr }, ty));
    }
    Some(loaded)
}

fn classify_slots(
    f: &Function,
    consts: &[Option<Constant>],
    rows: &[&[Value]],
    arity: usize,
) -> Option<Vec<Slot>> {
    let mut slots = Vec::with_capacity(arity);
    for s in 0..arity {
        let vals: Vec<Value> = rows.iter().map(|r| r[s]).collect();
        let first = vals[0];
        let ty = f.types[first.0];
        if consts[first.0].is_none() && vals.iter().all(|&v| v == first) {
            slots.push(Slot::SameValue(first));
            continue;
        }
        let mut normalized = Vec::with_capacity(vals.len());
        for v in vals {
            let c = consts[v.0]?;
            normalized.push(normalize(c, ty)?);
        }
        if normalized.iter().all(|&c| c == normalized[0]) {
            slots.push(Slot::SameConst(normalized[0], ty));
        } else {
            slots.push(Slot::Table(ty, normalized));
        }
    }
    Some(slots)
}

fn normalize(c: Constant, ty: Type) -> Option<Constant> {
    match (c, ty) {
        (Constant::Int(n), Type::Int(bits)) => {
            let masked = match bits {
                Bits::B64 => n,
                _ => n & ((1u64 << bits.count()) - 1),
            };
            Some(Constant::Int(masked))
        }
        (Constant::Float(n), Type::Float(FloatBits::F32)) => Some(Constant::Float(n & 0xffff_ffff)),
        (Constant::Float(n), Type::Float(FloatBits::F64)) => Some(Constant::Float(n)),
        (Constant::Null, Type::Address) => Some(Constant::Null),
        (Constant::Data(d), Type::Address) => Some(Constant::Data(d)),
        _ => None,
    }
}

fn resolve(f: &Function, jump: &Jump, used_outside: &[bool]) -> Outcome {
    let mut block = jump.block;
    let mut args = jump.args.clone();
    let mut visited = [usize::MAX; 4];
    for hop in 0..visited.len() {
        if used_outside[block] {
            break;
        }
        let target = &f.blocks[block];
        if !target
            .instructions
            .iter()
            .all(|i| matches!(i.op, Op::Constant(_)))
        {
            break;
        }
        visited[hop] = block;
        let subst = |v: Value| -> Value {
            target
                .params
                .iter()
                .position(|&p| p == v)
                .map_or(v, |p| args[p])
        };
        match &target.end {
            End::Jump(next) if !visited.contains(&next.block) => {
                args = next.args.iter().map(|&v| subst(v)).collect();
                block = next.block;
            }
            End::Return(vals) => {
                return Outcome::Return(vals.iter().map(|&v| subst(v)).collect());
            }
            _ => break,
        }
    }
    Outcome::Jump { block, args }
}

/// For each block, whether any value defined by its parameters or instructions
/// is read in another block. Such a block cannot be bypassed without leaving a
/// dominating definition missing.
fn defined_used_outside(f: &Function) -> Vec<bool> {
    let mut owner = vec![usize::MAX; f.types.len()];
    for (b, block) in f.blocks.iter().enumerate() {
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

fn reachable(f: &Function) -> Vec<bool> {
    let mut seen = vec![false; f.blocks.len()];
    if f.blocks.is_empty() {
        return seen;
    }
    let mut stack = vec![0usize];
    seen[0] = true;
    while let Some(b) = stack.pop() {
        for j in jumps(&f.blocks[b].end) {
            if !seen[j.block] {
                seen[j.block] = true;
                stack.push(j.block);
            }
        }
    }
    seen
}

fn add_datum(data: &mut Vec<Datum>, datum: Datum) -> usize {
    match data.iter().position(|d| *d == datum) {
        Some(at) => at,
        None => {
            data.push(datum);
            data.len() - 1
        }
    }
}

fn emit(f: &mut Function, block: usize, op: Op, ty: Type) -> Value {
    let v = Value(f.types.len());
    f.types.push(ty);
    f.blocks[block].instructions.push(Instruction {
        results: vec![v],
        op,
        at: Place::NONE,
    });
    v
}
