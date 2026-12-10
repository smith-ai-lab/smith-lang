//! What a target does before it gives values their homes: every constant is
//! made in each block that reads it.

use crate::hash::Map;

use super::graph;
use super::{Block, Constant, End, Function, Instruction, Op, Place, Type, Value};

/// The function with each constant made in every block that reads it, in
/// place of one made where it is defined and kept in a register or in the
/// frame across the blocks between. A constant costs one instruction to make
/// and a register or a place in the frame to keep, and a target can often
/// take it in the instruction that reads it, so it is made where it is read.
/// What a constant stands for does not change, so neither does what the
/// program does.
pub fn rematerialized(f: &Function) -> Function {
    let mut f = f.clone();
    let orig_vals = f.types.len();
    let orig_blocks = f.blocks.len();
    let mut constant: Vec<Option<(usize, Constant)>> = vec![None; orig_vals];
    let mut any_constant = false;
    for (b, block) in f.blocks.iter().enumerate() {
        for i in &block.instructions {
            if let (Op::Constant(c), [r]) = (&i.op, &i.results[..]) {
                constant[r.0] = Some((b, *c));
                any_constant = true;
            }
        }
    }
    if !any_constant {
        return f;
    }
    let mut made: Map<(Constant, Type), Value> = Map::default();
    let mut local: Map<Value, Value> = Map::default();
    let mut here: Map<Value, Value> = Map::default();
    let mut reads: Vec<Value> = Vec::new();
    let mut args_buf: Vec<Value> = Vec::new();
    let mut on_the_way: Vec<Block> = Vec::new();
    let mut read_stamp: Vec<u32> = vec![0; orig_vals];
    let mut stamp: u32 = 0;

    for b in 0..orig_blocks {
        made.clear();
        local.clear();
        on_the_way.clear();
        let mut block = std::mem::replace(
            &mut f.blocks[b],
            Block {
                params: Vec::new(),
                instructions: Vec::new(),
                end: End::Return(Vec::new()),
            },
        );
        // A constant that a choice only gives to the block it goes to is made
        // on the way there, in a block of its own, and not for the paths that
        // go the other way.
        if let End::Switch { on, jumps } = &mut block.end {
            stamp += 1;
            let cur = stamp;
            for i in &block.instructions {
                for v in i.op.operands() {
                    if v.0 < orig_vals {
                        read_stamp[v.0] = cur;
                    }
                }
            }
            for j in jumps.iter_mut() {
                args_buf.clear();
                for &v in &j.args {
                    if v.0 < orig_vals
                        && constant[v.0].is_some_and(|(d, _)| d != b)
                        && v != *on
                        && read_stamp[v.0] != cur
                    {
                        args_buf.push(v);
                    }
                }
                if args_buf.is_empty() {
                    continue;
                }
                here.clear();
                let mut made_here = Vec::with_capacity(args_buf.len());
                for &v in &args_buf {
                    let Some((_, c)) = constant[v.0] else {
                        continue;
                    };
                    let ty = f.types[v.0];
                    f.types.push(ty);
                    let fresh = Value(f.types.len() - 1);
                    made_here.push(Instruction {
                        results: vec![fresh],
                        op: Op::Constant(c),
                        at: Place::NONE,
                    });
                    here.insert(v, fresh);
                }
                let args = j.args.iter().map(|v| here.get(v).copied().unwrap_or(*v));
                on_the_way.push(Block {
                    params: Vec::new(),
                    instructions: made_here,
                    end: End::Jump(super::Jump {
                        block: j.block,
                        args: args.collect(),
                    }),
                });
                // The new blocks are added after the last one there is.
                j.block = f.blocks.len() + on_the_way.len() - 1;
                j.args = Vec::new();
            }
        }
        reads.clear();
        for i in &block.instructions {
            for v in i.op.operands() {
                if v.0 < orig_vals && constant[v.0].is_some_and(|(d, _)| d != b) {
                    reads.push(v);
                }
            }
        }
        for v in block.end.operands() {
            if v.0 < orig_vals && constant[v.0].is_some_and(|(d, _)| d != b) {
                reads.push(v);
            }
        }
        if !reads.is_empty() {
            let mut first: Vec<Instruction> = Vec::new();
            for &v in &reads {
                let Some((_, c)) = constant[v.0] else {
                    continue;
                };
                if local.contains_key(&v) {
                    continue;
                }
                let ty = f.types[v.0];
                let fresh = *made.entry((c, ty)).or_insert_with(|| {
                    f.types.push(ty);
                    let fresh = Value(f.types.len() - 1);
                    first.push(Instruction {
                        results: vec![fresh],
                        op: Op::Constant(c),
                        at: Place::NONE,
                    });
                    fresh
                });
                local.insert(v, fresh);
            }
            if !local.is_empty() {
                let by = |v: Value| local.get(&v).copied().unwrap_or(v);
                for i in &mut block.instructions {
                    i.op.rename(&by);
                }
                graph::rename_end(&mut block.end, &by);
                if !first.is_empty() {
                    first.append(&mut block.instructions);
                    block.instructions = first;
                }
            }
        }
        f.blocks[b] = block;
        if !on_the_way.is_empty() {
            f.blocks.append(&mut on_the_way);
        }
    }
    // A constant that nothing reads now is not made.
    let mut read = vec![false; f.types.len()];
    for block in &f.blocks {
        for i in &block.instructions {
            for v in i.op.operands() {
                read[v.0] = true;
            }
        }
        for v in block.end.operands() {
            read[v.0] = true;
        }
    }
    for block in &mut f.blocks {
        block
            .instructions
            .retain(|i| !matches!(i.op, Op::Constant(_)) || i.results.iter().any(|r| read[r.0]));
    }
    f
}
