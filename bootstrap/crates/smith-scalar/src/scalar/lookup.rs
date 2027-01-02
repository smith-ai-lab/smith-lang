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

use crate::hash::Map;

use super::graph::jumps;
use super::{
    Binary, Bits, Compare, Constant, Datum, End, FloatBits, Function, Instruction, Jump, Op, Place,
    Type, Value, element,
};

/// Deduplicated pool of static `Program::data` entries with O(1) lookup.
pub(super) struct DataPool {
    pub(super) data: Vec<Datum>,
    index: Map<Datum, usize>,
}

impl DataPool {
    pub(super) fn new(data: Vec<Datum>) -> Self {
        let mut index = Map::with_capacity_and_hasher(data.len(), Default::default());
        for (i, d) in data.iter().enumerate() {
            index.entry(d.clone()).or_insert(i);
        }
        Self { data, index }
    }

    fn intern(&mut self, datum: Datum) -> usize {
        if let Some(&at) = self.index.get(&datum) {
            return at;
        }
        let at = self.data.len();
        self.index.insert(datum.clone(), at);
        self.data.push(datum);
        at
    }
}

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
pub(super) fn transform(f: &mut Function, data: &mut DataPool) -> bool {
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
        if jumps.len() < MIN_JUMPS || f.blocks[b].instructions.iter().any(|i| i.op.is_secret()) {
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
    data: &mut DataPool,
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
    let loaded = if columns.len() == 2
        && columns[0].0 == Type::Int(Bits::B8)
        && columns[1].0 == Type::Int(Bits::B8)
    {
        if let Some(pair) = find_sentinel_pair(&columns[0].1, &columns[1].1) {
            let Some((tag, payload)) = emit_sentinel_single(f, data, b, on, outcomes.len(), pair)
            else {
                return false;
            };
            vec![tag, payload]
        } else if let Some(pair) = find_sentinel_pair(&columns[1].1, &columns[0].1) {
            let Some((tag, payload)) = emit_sentinel_single(f, data, b, on, outcomes.len(), pair)
            else {
                return false;
            };
            vec![payload, tag]
        } else {
            let Some(loaded) = emit_table_loads(f, data, b, on, outcomes.len(), &columns) else {
                return false;
            };
            loaded
        }
    } else {
        let Some(loaded) = emit_table_loads(f, data, b, on, outcomes.len(), &columns) else {
            return false;
        };
        loaded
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
    data: &mut DataPool,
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

    let table0: Vec<usize> = slots0
        .iter()
        .enumerate()
        .filter_map(|(s, slot)| matches!(slot, Slot::Table(..)).then_some(s))
        .collect();
    let table1: Vec<usize> = slots1
        .iter()
        .enumerate()
        .filter_map(|(s, slot)| matches!(slot, Slot::Table(..)).then_some(s))
        .collect();

    // When one destination takes a single `B8` table column and the other takes
    // none, pack the branch tag and payload into a 1-byte sentinel table if an
    // unused byte value exists in `0..=255`.
    if (table0.len() == 1 && table1.is_empty()) || (table0.is_empty() && table1.len() == 1) {
        let payload_block = if table0.len() == 1 { b0 } else { b1 };
        let payload_slot = if table0.len() == 1 {
            &slots0[table0[0]]
        } else {
            &slots1[table1[0]]
        };
        if let Slot::Table(Type::Int(Bits::B8), vals) = payload_slot
            && let Some(sentinel) = find_sentinel(vals)
        {
            let mut entries = Vec::with_capacity(outcomes.len());
            let mut it = vals.iter();
            for o in outcomes {
                if matches!(o, Outcome::Jump { block, .. } if *block == payload_block) {
                    entries.push(*it.next().unwrap());
                } else {
                    entries.push(Constant::Int(u64::from(sentinel)));
                }
            }
            let Some(loaded) = emit_table_loads(
                f,
                data,
                b,
                on,
                outcomes.len(),
                &[(Type::Int(Bits::B8), entries)],
            ) else {
                return false;
            };
            let entry = loaded[0];
            let sent_const = emit(
                f,
                b,
                Op::Constant(Constant::Int(u64::from(sentinel))),
                Type::Int(Bits::B8),
            );
            let is_sent = emit(
                f,
                b,
                Op::Compare {
                    op: Compare::Equal,
                    a: entry,
                    b: sent_const,
                    secret: false,
                },
                Type::Int(Bits::B8),
            );
            let args0: Vec<Value> = slots0
                .into_iter()
                .map(|slot| match slot {
                    Slot::SameValue(v) => v,
                    Slot::SameConst(c, ty) => emit(f, b, Op::Constant(c), ty),
                    Slot::Table(..) => entry,
                })
                .collect();
            let args1: Vec<Value> = slots1
                .into_iter()
                .map(|slot| match slot {
                    Slot::SameValue(v) => v,
                    Slot::SameConst(c, ty) => emit(f, b, Op::Constant(c), ty),
                    Slot::Table(..) => entry,
                })
                .collect();
            let jump0 = Jump {
                block: b0,
                args: args0,
            };
            let jump1 = Jump {
                block: b1,
                args: args1,
            };
            let jumps = if payload_block == b0 {
                vec![jump0, jump1]
            } else {
                vec![jump1, jump0]
            };
            f.blocks[b].end = End::Switch { on: is_sent, jumps };
            return true;
        }
    }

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

struct SentinelSingle {
    t_payload: u8,
    t_sent: u8,
    c_sent: u8,
    sentinel: u8,
    entries: Vec<Constant>,
}

/// Finds an unused byte value in `0..=255` not present in `used_vals`,
/// preferring `255` (`0xff`) downward so `Option[0..N]` (`N <= 255`) uses
/// `0xff` as its `.none` sentinel.
fn find_sentinel(used_vals: &[Constant]) -> Option<u8> {
    let mut used = [false; 256];
    for &c in used_vals {
        let Constant::Int(v) = c else {
            return None;
        };
        used[(v & 0xff) as usize] = true;
    }
    (0u8..=255).rev().find(|&b| !used[b as usize])
}

/// Checks whether a `(tag_vals, payload_vals)` pair of `B8` columns can be
/// packed into a single 1-byte sentinel table: `tag_vals` must take exactly
/// two distinct byte values, one of which always pairs with a single constant
/// payload while the other leaves at least one unused byte in `0..=255`.
fn find_sentinel_pair(tag_vals: &[Constant], payload_vals: &[Constant]) -> Option<SentinelSingle> {
    let mut tags = [0u8; 2];
    let mut n_tags = 0usize;
    for &c in tag_vals {
        let Constant::Int(v) = c else {
            return None;
        };
        let b = (v & 0xff) as u8;
        if !tags[..n_tags].contains(&b) {
            if n_tags == 2 {
                return None;
            }
            tags[n_tags] = b;
            n_tags += 1;
        }
    }
    if n_tags != 2 {
        return None;
    }

    // Prefer `(t_sent = 1, t_payload = 0)` matching `Option` (`.some` = 0,
    // `.none` = 1) so `tag` is directly `Compare::Equal(entry, sentinel)`.
    let candidates = if (tags[0] == 0 && tags[1] == 1) || (tags[0] == 1 && tags[1] == 0) {
        [(1u8, 0u8), (0u8, 1u8)]
    } else {
        [(tags[1], tags[0]), (tags[0], tags[1])]
    };

    for (t_sent, t_payload) in candidates {
        let mut c_sent: Option<u8> = None;
        let mut same_sent_payload = true;
        let mut used = [false; 256];
        for (&tc, &pc) in tag_vals.iter().zip(payload_vals) {
            let (Constant::Int(tv), Constant::Int(pv)) = (tc, pc) else {
                return None;
            };
            let tb = (tv & 0xff) as u8;
            let pb = (pv & 0xff) as u8;
            if tb == t_sent {
                match c_sent {
                    None => c_sent = Some(pb),
                    Some(prev) if prev != pb => {
                        same_sent_payload = false;
                        break;
                    }
                    Some(_) => {}
                }
            } else {
                used[pb as usize] = true;
            }
        }
        if !same_sent_payload {
            continue;
        }
        let Some(c_sent) = c_sent else {
            continue;
        };
        let Some(sentinel) = (0u8..=255).rev().find(|&b| !used[b as usize]) else {
            continue;
        };
        let entries = tag_vals
            .iter()
            .zip(payload_vals)
            .map(|(&tc, &pc)| {
                let Constant::Int(tv) = tc else {
                    unreachable!()
                };
                if (tv & 0xff) as u8 == t_sent {
                    Constant::Int(u64::from(sentinel))
                } else {
                    pc
                }
            })
            .collect();
        return Some(SentinelSingle {
            t_payload,
            t_sent,
            c_sent,
            sentinel,
            entries,
        });
    }
    None
}

fn emit_sentinel_single(
    f: &mut Function,
    data: &mut DataPool,
    b: usize,
    on: Value,
    count: usize,
    pair: SentinelSingle,
) -> Option<(Value, Value)> {
    let loaded = emit_table_loads(
        f,
        data,
        b,
        on,
        count,
        &[(Type::Int(Bits::B8), pair.entries)],
    )?;
    let entry = loaded[0];
    let sent_const = emit(
        f,
        b,
        Op::Constant(Constant::Int(u64::from(pair.sentinel))),
        Type::Int(Bits::B8),
    );
    let is_sent = emit(
        f,
        b,
        Op::Compare {
            op: Compare::Equal,
            a: entry,
            b: sent_const,
            secret: false,
        },
        Type::Int(Bits::B8),
    );
    let tag = if pair.t_payload == 0 && pair.t_sent == 1 {
        is_sent
    } else {
        let then = emit(
            f,
            b,
            Op::Constant(Constant::Int(u64::from(pair.t_sent))),
            Type::Int(Bits::B8),
        );
        let otherwise = emit(
            f,
            b,
            Op::Constant(Constant::Int(u64::from(pair.t_payload))),
            Type::Int(Bits::B8),
        );
        emit(
            f,
            b,
            Op::Choose {
                on: is_sent,
                then,
                otherwise,
                secret: false,
            },
            Type::Int(Bits::B8),
        )
    };
    let payload = if pair.c_sent == pair.sentinel {
        entry
    } else {
        let then = emit(
            f,
            b,
            Op::Constant(Constant::Int(u64::from(pair.c_sent))),
            Type::Int(Bits::B8),
        );
        emit(
            f,
            b,
            Op::Choose {
                on: is_sent,
                then,
                otherwise: entry,
                secret: false,
            },
            Type::Int(Bits::B8),
        )
    };
    Some((tag, payload))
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
    data: &mut DataPool,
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
                secret: false,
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
                secret: false,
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
            secret: false,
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
                    secret: false,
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

fn add_datum(data: &mut DataPool, datum: Datum) -> usize {
    data.intern(datum)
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
