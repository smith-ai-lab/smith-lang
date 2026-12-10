//! The register allocator, which every chip shares. It names no chip: a chip
//! says how many registers it offers, and which of them a call may change,
//! and the allocator gives each value of a function one home for its whole
//! life, a register or a place in the frame.
//!
//! How it works, in time roughly linear in the size of the function:
//!
//! 1. **Liveness.** For each value, a walk from each of its uses back
//!    through the blocks that lead there, which stops at the block that
//!    defines it, marks the blocks it is alive in. A block is marked once for
//!    a value, so the work is the size of what is alive, and nothing is
//!    iterated until it stops changing.
//! 2. **Spilling.** One pass over the blocks keeps, at every point, the
//!    values alive there that are held in registers to no more than the
//!    registers offered, and the values alive across a call to no more than
//!    the registers a call does not change. Where there are more, the value
//!    with the lowest loop depth (then lowest loop-weighted access count,
//!    breaking ties by furthest last use) goes to the frame instead.
//! 3. **Colouring and move coalescing.** The blocks are taken in reverse
//!    postorder, so a value is defined after everything its block is reached
//!    through, and each value takes a register that no value alive at its
//!    definition holds. Interference between values of a function in this form
//!    is chordal, so this finds a register whenever there are enough. A value
//!    alive across a call takes a register the call does not change. Any other
//!    takes one a call may change first, and a function with no value alive
//!    across a call is offered no other, so it uses no register it must save,
//!    unless it calls nothing and has a loop, when it is offered every
//!    register. A parameter of a block, a result, and a value passed or given
//!    back take the loop-weighted register of the value they are given to or
//!    from, or that a call passes them in, when it is free and the value may
//!    have it; inside loops, unrelated temporaries avoid registers reserved by
//!    upcoming jump targets in the block so they do not steal coalescing
//!    targets or induce swap cycles. After colouring, an exact
//!    interference-checked coalescing pass recolours any remaining
//!    non-interfering register-to-register jump copies, innermost loops first.
//! 4. **The frame.** Each value that has no register has a place of its own,
//!    at its size.
//!
//! A value is alive from after the instruction that defines it until its last
//! use, so an instruction's result may take the register of an operand that
//! the instruction reads last. A call, and a call into the system, may change
//! every register the chip says a call may change.

use super::frame::lay_out;
use crate::scalar::{End, Function, Jump, Op, Type, Value};

/// The registers a chip offers the allocator, by number. The registers from 0
/// below `changed` are those a call may change, and the `preserved` after them
/// are those it does not. The first `passed` of those a call may change carry
/// the arguments of a call, and then its results, in order, so a parameter of
/// a function that arrives in a register is best left in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registers {
    pub changed: usize,
    pub preserved: usize,
    pub passed: usize,
}

impl Registers {
    pub fn count(self) -> usize {
        self.changed + self.preserved
    }

    /// Whether a call leaves the register as it was.
    pub fn is_preserved(self, register: usize) -> bool {
        register >= self.changed
    }
}

/// The registers a chip offers, of each kind: the registers of integers and
/// addresses, and the registers of floats. A register is named by one number
/// for the whole chip: the registers of integers are the numbers from 0, and
/// those of floats follow them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kinds {
    pub ints: Registers,
    pub floats: Registers,
}

/// The registers the allocator may still give out of those a chip offers, by
/// kind, which are fewer for a kind when no value of it is alive across a call:
/// the numbers of the registers stay what the chip says.
#[derive(Clone, Copy)]
struct Offer {
    ints: Registers,
    floats: Registers,
    /// The number of the first register of floats.
    float_base: usize,
}

impl Offer {
    fn new(kinds: Kinds) -> Offer {
        Offer {
            ints: kinds.ints,
            floats: kinds.floats,
            float_base: kinds.ints.count(),
        }
    }

    fn of(self, kind: usize) -> Registers {
        [self.ints, self.floats][kind]
    }

    fn first(self, kind: usize) -> usize {
        if kind == 0 { 0 } else { self.float_base }
    }

    fn count(self) -> usize {
        self.float_base + self.floats.count()
    }

    fn is_preserved(self, register: usize) -> bool {
        if register < self.float_base {
            self.ints.is_preserved(register)
        } else {
            self.floats.is_preserved(register - self.float_base)
        }
    }
}

/// The kind of register a value of the type is held in: 0 for an integer or an
/// address, 1 for a float or a vector.
pub fn kind(ty: Type) -> usize {
    usize::from(matches!(ty, Type::Float(_) | Type::Vector(_)))
}

/// Whether a value of the type may not be kept in a register across a call. A
/// register that a call leaves alone may leave only part of a vector, as the
/// registers `v8` to `v15` of arm64 do, so a vector is never kept in one.
fn is_lost_by_calls(ty: Type) -> bool {
    matches!(ty, Type::Vector(_))
}

/// Where a value lives, for the whole of its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    /// A register, by its number.
    Register(usize),
    /// A place in the frame, from the start of the bytes the function's
    /// values take, at a multiple of the value's size.
    Frame(u32),
    /// No place at all: the value was said to need none, as the chip holds
    /// it in each instruction that reads it.
    Held,
}

/// Caller-saved registers that must be saved to the frame before a call at
/// `(block, instruction)` and reloaded after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSave {
    pub block: usize,
    pub instruction: usize,
    /// `(register, type, offset_from_call_save_base)` for each live caller-saved
    /// register across the call.
    pub regs: Vec<(usize, Type, u32)>,
}

/// The homes of the values of a function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allocation {
    /// The home of each value, by its place.
    pub homes: Vec<Home>,
    /// How many bytes the places in the frame take.
    pub frame: u32,
    /// The registers a call does not change that some value is in, in order.
    /// The function must put each back as it found it.
    pub saved: Vec<usize>,
    /// Live caller-saved registers to save/restore around caller-saved cold calls.
    pub call_saves: Vec<CallSave>,
    /// How many bytes the shared call-save area takes (maximum across all
    /// `call_saves`).
    pub call_save_frame: u32,
}

const NONE: usize = usize::MAX;

/// Gives each value of the function a home, except the values `homeless` says
/// the chip holds in the instruction that reads each, which are given none
/// and take no register or place in the frame.
pub fn allocate(f: &Function, registers: Registers, homeless: &[bool]) -> Allocation {
    let none = Registers {
        changed: 0,
        preserved: 0,
        passed: 0,
    };
    let kinds = Kinds {
        ints: registers,
        floats: none,
    };
    allocate_kinds(f, kinds, homeless)
}

/// Gives each value of the function a home as `allocate` does, in a register of
/// its kind: a float in one of the chip's registers of floats, and anything
/// else in one of the registers of integers. The register a value is passed in,
/// or arrives in, is the one that is the number of its kind among the values
/// passed, so the k-th float passed is in the k-th register of floats that
/// carries one.
pub fn allocate_kinds(f: &Function, kinds: Kinds, homeless: &[bool]) -> Allocation {
    allocate_kinds_splitting(f, kinds, homeless, false, |_| false)
}

/// Like `allocate_kinds`, and when `allow_caller_save` is true, allows cold
/// calls (and non-loop calls when the function has a call-free path from entry
/// to return) to be caller-saved rather than forcing values live across them
/// into callee-saved registers or frame spills across the whole function.
pub fn allocate_kinds_splitting(
    f: &Function,
    kinds: Kinds,
    homeless: &[bool],
    allow_caller_save: bool,
    is_cold: impl Fn(&Op) -> bool,
) -> Allocation {
    let a = allocate_offering(f, kinds, homeless, false, allow_caller_save, &is_cold);
    let spilled = a.homes.iter().any(|h| matches!(h, Home::Frame(_)));
    if spilled {
        let calls = (f.blocks.iter()).any(|b| b.instructions.iter().any(|i| i.op.is_call()));
        if !calls {
            if has_a_loop(&f.blocks) {
                return allocate_offering(f, kinds, homeless, true, allow_caller_save, &is_cold);
            }
        } else if allow_caller_save && a.saved.is_empty() {
            let spilled_non_param = a.homes.iter().enumerate().any(|(v, h)| {
                matches!(h, Home::Frame(_)) && !f.blocks[0].params.iter().any(|p| p.0 == v)
            });
            if has_a_loop(&f.blocks) || spilled_non_param {
                return allocate_offering(f, kinds, homeless, true, allow_caller_save, &is_cold);
            }
        }
    }
    a
}

/// Whether `f` has a path from block 0 to an `End::Return` that executes no
/// call or system call.
fn has_call_free_path(f: &Function) -> bool {
    let n = f.blocks.len();
    let mut visited = vec![false; n];
    let mut stack = Vec::new();
    let block_calls = |b: usize| f.blocks[b].instructions.iter().any(|i| i.op.is_call());
    if block_calls(0) {
        return false;
    }
    visited[0] = true;
    stack.push(0);
    while let Some(b) = stack.pop() {
        if matches!(f.blocks[b].end, End::Return(_)) {
            return true;
        }
        for s in f.blocks[b].end.successors() {
            if !visited[s] && !block_calls(s) {
                visited[s] = true;
                stack.push(s);
            }
        }
    }
    false
}

/// Gives each value a home, offering every register when `every` says so, and
/// otherwise only those a function with no value alive across a call is
/// offered.
/// Flat CSR storage for `keys` variable-length lists, backed by two vectors
/// instead of one heap allocation per key.
struct FlatLists<T> {
    start: Vec<usize>,
    items: Vec<T>,
}

impl<T: Copy> FlatLists<T> {
    fn from_pairs(keys: usize, pairs: &[(usize, T)], fill: T) -> Self {
        let mut start = vec![0usize; keys + 1];
        for &(k, _) in pairs {
            start[k + 1] += 1;
        }
        for k in 0..keys {
            start[k + 1] += start[k];
        }
        let mut items = vec![fill; start[keys]];
        let mut cursor = start.clone();
        for &(k, v) in pairs {
            items[cursor[k]] = v;
            cursor[k] += 1;
        }
        Self { start, items }
    }
}

impl<T> std::ops::Index<usize> for FlatLists<T> {
    type Output = [T];

    fn index(&self, key: usize) -> &[T] {
        &self.items[self.start[key]..self.start[key + 1]]
    }
}

fn allocate_offering(
    f: &Function,
    kinds: Kinds,
    homeless: &[bool],
    every: bool,
    allow_caller_save: bool,
    is_cold: &impl Fn(&Op) -> bool,
) -> Allocation {
    let blocks = f.blocks.len();
    let values = f.types.len();
    let mut steps = 0u64;
    // Where each block starts, counting a place for its parameters, one for
    // each instruction, and one for how it ends.
    let mut base = Vec::with_capacity(blocks);
    let mut total = 0;
    for block in &f.blocks {
        base.push(total);
        total += block.instructions.len() + 2;
    }
    let mut defined_in = vec![NONE; values];
    let mut use_pairs: Vec<(usize, (usize, usize))> = Vec::with_capacity(values * 2);
    let mut pred_pairs: Vec<(usize, usize)> = Vec::with_capacity(blocks * 2);
    // The parameter each value is given to by a jump, preferring the deepest loop.
    let mut fed_to = vec![NONE; values];
    let mut fed_depth = vec![0u32; values];
    let mut operands: Vec<Value> = Vec::new();
    // The number of the register a call passes a value in, or takes it from, or
    // a function gives it back in, for the first it is found in.
    let mut passed_in = vec![NONE; values];
    for (b, block) in f.blocks.iter().enumerate() {
        steps += block.params.len() as u64 + 1;
        for p in &block.params {
            defined_in[p.0] = b;
        }
        for (i, instruction) in block.instructions.iter().enumerate() {
            steps += 1;
            for r in &instruction.results {
                defined_in[r.0] = b;
            }
            instruction.op.operands_into(&mut operands);
            steps += operands.len() as u64;
            for v in &operands {
                if !homeless[v.0] {
                    use_pairs.push((v.0, (b, i + 1)));
                }
            }
        }
        let last = block.instructions.len() + 1;
        block.end.operands_into(&mut operands);
        steps += operands.len() as u64;
        for v in &operands {
            if !homeless[v.0] {
                use_pairs.push((v.0, (b, last)));
            }
        }
        for s in block.end.successors() {
            pred_pairs.push((s, b));
            steps += 1;
        }
        for instruction in &block.instructions {
            if let Op::Call { args, .. } = &instruction.op {
                note_passed(f, Offer::new(kinds), args, &mut passed_in);
                note_passed(f, Offer::new(kinds), &instruction.results, &mut passed_in);
            }
        }
        if let End::Return(values) = &block.end {
            note_passed(f, Offer::new(kinds), values, &mut passed_in);
        }
    }
    let uses = FlatLists::from_pairs(values, &use_pairs, (0, 0));
    drop(use_pairs);
    let preds = FlatLists::from_pairs(blocks, &pred_pairs, 0);
    drop(pred_pairs);

    let (order, reachable, has_back_edge) = reverse_postorder(&f.blocks);
    let loop_depth = loop_depths(f, &order[..reachable], &preds, has_back_edge);
    let mut max_depth = vec![0u32; values];
    let mut weight = vec![0u64; values];
    let mut add_access = |v: usize, d: u32| {
        if d > max_depth[v] {
            max_depth[v] = d;
        }
        weight[v] = weight[v].saturating_add(depth_weight(d));
    };
    for (b, block) in f.blocks.iter().enumerate() {
        let d = loop_depth[b];
        for p in &block.params {
            add_access(p.0, d);
        }
        for instruction in &block.instructions {
            for r in &instruction.results {
                if !homeless[r.0] {
                    add_access(r.0, d);
                }
            }
        }
        let jumps: &[Jump] = match &block.end {
            End::Jump(jump) => std::slice::from_ref(jump),
            End::Switch { jumps, .. } => jumps,
            End::Return(_) => &[],
        };
        for jump in jumps {
            steps += jump.args.len() as u64;
            for (arg, param) in jump.args.iter().zip(&f.blocks[jump.block].params) {
                add_access(param.0, d);
                if !homeless[arg.0] && (fed_to[arg.0] == NONE || d > fed_depth[arg.0]) {
                    fed_to[arg.0] = param.0;
                    fed_depth[arg.0] = d;
                }
            }
        }
    }
    for v in 0..values {
        let v_uses = &uses[v];
        steps += v_uses.len() as u64;
        for &(b, _) in v_uses {
            add_access(v, loop_depth[b]);
        }
    }

    // Liveness: the blocks each value is alive at the start of, and at the
    // end of.
    let mut live_in: Vec<Vec<Value>> = vec![Vec::new(); blocks];
    let mut live_out: Vec<Vec<Value>> = vec![Vec::new(); blocks];
    let mut seen_in = vec![NONE; blocks];
    let mut seen_out = vec![NONE; blocks];
    // Where each value's last use is, counting a block that it is alive at
    // the end of as using it there.
    let mut last_use = vec![0; values];
    let mut stack = Vec::new();
    for v in 0..values {
        steps += 1;
        for &(b, i) in &uses[v] {
            steps += 1;
            last_use[v] = last_use[v].max(base[b] + i);
            if defined_in[v] != b && seen_in[b] != v {
                seen_in[b] = v;
                live_in[b].push(Value(v));
                stack.push(b);
            }
        }
        while let Some(b) = stack.pop() {
            for &p in &preds[b] {
                steps += 1;
                if seen_out[p] != v {
                    seen_out[p] = v;
                    live_out[p].push(Value(v));
                    last_use[v] = last_use[v].max(base[p] + f.blocks[p].instructions.len() + 1);
                }
                if defined_in[v] != p && seen_in[p] != v {
                    seen_in[p] = v;
                    live_in[p].push(Value(v));
                    stack.push(p);
                }
            }
        }
    }

    // Where each value is last read, and which are never read at all, at
    // each place.
    let mut dying_pairs: Vec<(usize, Value)> = Vec::with_capacity(values);
    let mut dead_pairs: Vec<(usize, Value)> = Vec::new();
    let mut alive = vec![false; values];
    for (b, block) in f.blocks.iter().enumerate() {
        steps += live_out[b].len() as u64;
        for v in &live_out[b] {
            alive[v.0] = true;
        }
        let last = block.instructions.len() + 1;
        block.end.operands_into(&mut operands);
        steps += operands.len() as u64;
        for &v in &operands {
            if !alive[v.0] && !homeless[v.0] {
                alive[v.0] = true;
                dying_pairs.push((base[b] + last, v));
            }
        }
        for (i, instruction) in block.instructions.iter().enumerate().rev() {
            steps += 1;
            for r in &instruction.results {
                if homeless[r.0] {
                    continue;
                }
                if alive[r.0] {
                    alive[r.0] = false;
                } else {
                    dead_pairs.push((base[b] + i + 1, *r));
                }
            }
            instruction.op.operands_into(&mut operands);
            steps += operands.len() as u64;
            for &v in &operands {
                if !alive[v.0] && !homeless[v.0] {
                    alive[v.0] = true;
                    dying_pairs.push((base[b] + i + 1, v));
                }
            }
        }
        steps += block.params.len() as u64;
        for p in &block.params {
            if alive[p.0] {
                alive[p.0] = false;
            } else {
                dead_pairs.push((base[b], *p));
            }
        }
        steps += (live_in[b].len() + live_out[b].len()) as u64;
        for v in live_in[b].iter().chain(&live_out[b]) {
            alive[v.0] = false;
        }
    }
    let dying = FlatLists::from_pairs(total, &dying_pairs, Value(0));
    drop(dying_pairs);
    let dead = FlatLists::from_pairs(total, &dead_pairs, Value(0));
    drop(dead_pairs);

    let kinds_of: Vec<u8> = f.types.iter().map(|ty| kind(*ty) as u8).collect();
    let facts = Facts {
        base: &base,
        live_in: &live_in,
        dying: &dying,
        dead: &dead,
        last_use: &last_use,
        max_depth: &max_depth,
        weight: &weight,
    };
    // A function with no value alive across a call has no use for a register
    // a call does not change, which it would have to save, so it is offered
    // none, unless it calls nothing and has a loop: saving a register costs
    // the same once however many times the loop goes round, and a value in
    // the frame costs a store and a load every round.
    let has_a_call = (f.blocks.iter()).any(|b| b.instructions.iter().any(|i| i.op.is_call()));
    let mut caller_saved: Vec<bool> = Vec::new();
    let mut any_caller_saved = false;
    if allow_caller_save && has_a_call {
        let call_free = has_call_free_path(f);
        caller_saved.resize(total, false);
        for (b, block) in f.blocks.iter().enumerate() {
            let outside_loop = loop_depth[b] == 0;
            for (i, inst) in block.instructions.iter().enumerate() {
                if inst.op.is_call() && ((call_free && outside_loop) || is_cold(&inst.op)) {
                    caller_saved[base[b] + i + 1] = true;
                    any_caller_saved = true;
                }
            }
        }
        if !any_caller_saved {
            caller_saved.clear();
        }
    }
    let across = if every {
        [true; 2]
    } else if has_a_call {
        across_a_call(f, &kinds_of, &facts, homeless, &caller_saved, &mut steps)
    } else {
        [false; 2]
    };
    let offer = Offer::new(kinds);
    let offered = |kind: usize| {
        if across[kind] {
            offer.of(kind)
        } else {
            Registers {
                preserved: 0,
                ..offer.of(kind)
            }
        }
    };
    let kinds = Offer {
        ints: offered(0),
        floats: offered(1),
        ..Offer::new(kinds)
    };
    let count = kinds.count();
    let mut spilled = vec![false; values];
    let mut crosses = vec![false; values];
    spill(
        f,
        kinds,
        &kinds_of,
        &facts,
        &mut spilled,
        &mut crosses,
        homeless,
        &caller_saved,
        &mut steps,
    );

    // Colouring.
    let mut register = vec![NONE; values];
    let mut holder = vec![NONE; count];
    let mut wanted_count = [0u32; 64];
    for b in order {
        holder.fill(NONE);
        steps += live_in[b].len() as u64;
        for v in &live_in[b] {
            if spilled[v.0] {
                continue;
            }
            // A block that nothing reaches may read a value that no path
            // from its definition leads to, so that it was never alive
            // there, or one defined in another such block, taken later.
            // Such a value may have no register yet, or the register of
            // another that the block reads. It goes to the frame.
            match register[v.0] {
                NONE => spilled[v.0] = true,
                r if holder[r] != NONE => spilled[v.0] = true,
                r => holder[r] = v.0,
            }
        }
        let block = &f.blocks[b];
        let in_loop = loop_depth[b] > 0;
        let arrival = if b == 0 {
            arrivals(f, kinds, block)
        } else {
            Vec::new()
        };
        for (i, p) in block.params.iter().enumerate() {
            steps += 1;
            if spilled[p.0] {
                continue;
            }
            // Only the function's own parameters arrive in registers.
            let arrives = if b == 0 { arrival[i] } else { None };
            let mut prefer_preserved = false;
            let mut preserved_weight = 0u64;
            let mut caller_weight = 0u64;
            let near = if arrives.is_some() {
                Near::none()
            } else {
                // The values the jumps into the block give this parameter,
                // weighted by the predecessor block's loop nesting depth.
                let given = preds[b].iter().flat_map(|&pred| {
                    let w = depth_weight(loop_depth[pred]);
                    let jumps: &[Jump] = match &f.blocks[pred].end {
                        End::Jump(jump) => std::slice::from_ref(jump),
                        End::Switch { jumps, .. } => jumps,
                        End::Return(_) => &[],
                    };
                    jumps
                        .iter()
                        .filter(|j| j.block == b)
                        .map(move |j| (j.args[i], w))
                });
                Near::of_weighted(
                    given.inspect(|&(v, w)| {
                        if !spilled[v.0] {
                            if crosses[v.0] {
                                prefer_preserved = true;
                                preserved_weight = preserved_weight.saturating_add(w);
                            }
                            let r = register[v.0];
                            if r != NONE && !kinds.is_preserved(r) {
                                caller_weight = caller_weight.max(w);
                            }
                        }
                    }),
                    &register,
                    &spilled,
                    passed_in[p.0],
                    &mut steps,
                )
            };
            let prefer_preserved_over_caller = prefer_preserved && preserved_weight > caller_weight;
            colour(
                kinds,
                &mut holder,
                &mut register,
                &mut spilled,
                &crosses,
                (*p, kind(f.types[p.0])),
                arrives,
                near.registers(),
                0,
                prefer_preserved,
                prefer_preserved_over_caller,
                &mut steps,
            );
        }
        release(&mut holder, &register, &dead[base[b]], &mut steps);
        let mut jump_avoid = 0u64;
        let mut block_avoid = 0u64;
        if in_loop {
            // Avoid registers targeted by already-coloured mismatched jump args
            // (prevents creating swap cycles on sliding-window back-edges).
            for jump in block.end.jumps() {
                for (arg, param) in jump.args.iter().zip(&f.blocks[jump.block].params) {
                    let target_r = register[param.0];
                    if !homeless[arg.0]
                        && !spilled[arg.0]
                        && !spilled[param.0]
                        && target_r != NONE
                        && target_r < 64
                        && register[arg.0] != NONE
                        && register[arg.0] != target_r
                    {
                        jump_avoid |= 1u64 << target_r;
                    }
                }
            }
            if block.instructions.len() > 1 {
                for instruction in &block.instructions {
                    for r in instruction.results.iter().filter(|r| !homeless[r.0]) {
                        if spilled[r.0] {
                            continue;
                        }
                        let target_r = if fed_to[r.0] != NONE && !spilled[fed_to[r.0]] {
                            register[fed_to[r.0]]
                        } else {
                            NONE
                        };
                        let wanted_r = if target_r != NONE {
                            target_r
                        } else {
                            passed_in[r.0]
                        };
                        if wanted_r != NONE && wanted_r < 64 {
                            wanted_count[wanted_r] += 1;
                            block_avoid |= 1u64 << wanted_r;
                        }
                    }
                }
            }
        }
        for (i, instruction) in block.instructions.iter().enumerate() {
            let at = base[b] + i + 1;
            steps += 1;
            release(&mut holder, &register, &dying[at], &mut steps);
            for r in instruction.results.iter().filter(|r| !homeless[r.0]) {
                if spilled[r.0] {
                    continue;
                }
                if block_avoid != 0 {
                    let target_r = if fed_to[r.0] != NONE && !spilled[fed_to[r.0]] {
                        register[fed_to[r.0]]
                    } else {
                        NONE
                    };
                    let wanted_r = if target_r != NONE {
                        target_r
                    } else {
                        passed_in[r.0]
                    };
                    if wanted_r != NONE && wanted_r < 64 && wanted_count[wanted_r] > 0 {
                        wanted_count[wanted_r] -= 1;
                        if wanted_count[wanted_r] == 0 {
                            block_avoid &= !(1u64 << wanted_r);
                        }
                    }
                }
                // The parameter a jump gives the result to.
                let near = if fed_to[r.0] == NONE && passed_in[r.0] == NONE {
                    Near::none()
                } else {
                    let fed = (fed_to[r.0] != NONE).then(|| (Value(fed_to[r.0]), 1u64));
                    Near::of_weighted(
                        fed.into_iter(),
                        &register,
                        &spilled,
                        passed_in[r.0],
                        &mut steps,
                    )
                };
                let avoid = block_avoid | jump_avoid;
                colour(
                    kinds,
                    &mut holder,
                    &mut register,
                    &mut spilled,
                    &crosses,
                    (*r, kind(f.types[r.0])),
                    None,
                    near.registers(),
                    avoid,
                    false,
                    false,
                    &mut steps,
                );
            }
            release(&mut holder, &register, &dead[at], &mut steps);
        }
        while block_avoid != 0 {
            let r = block_avoid.trailing_zeros() as usize;
            wanted_count[r] = 0;
            block_avoid &= block_avoid - 1;
        }
    }

    if (has_back_edge && f.blocks.len() <= 128) || f.blocks.len() <= 32 {
        coalesce_moves(
            f,
            kinds,
            &kinds_of,
            &facts,
            &defined_in,
            &uses,
            &preds,
            &loop_depth,
            &passed_in,
            &spilled,
            &crosses,
            homeless,
            &mut register,
            &mut steps,
        );
    }

    let frame_values: Vec<usize> = (0..values)
        .filter(|&v| !homeless[v] && (register[v] == NONE || spilled[v]))
        .collect();
    steps += (values + frame_values.len()) as u64;
    let (places, frame) = lay_out(frame_values.iter().map(|&v| f.types[v]));
    let mut homes = vec![Home::Frame(0); values];
    for (v, home) in homes.iter_mut().enumerate() {
        if homeless[v] {
            *home = Home::Held;
        } else if register[v] != NONE && !spilled[v] {
            *home = Home::Register(register[v]);
        }
    }
    for (&v, at) in frame_values.iter().zip(places) {
        homes[v] = Home::Frame(at);
    }
    let mut saved: Vec<usize> = homes
        .iter()
        .filter_map(|h| match h {
            Home::Register(r) if kinds.is_preserved(*r) => Some(*r),
            _ => None,
        })
        .collect();
    saved.sort_unstable();
    saved.dedup();
    let (call_saves, call_save_frame) = if any_caller_saved {
        compute_call_saves(
            f,
            offer,
            &facts,
            &homes,
            homeless,
            &caller_saved,
            &mut steps,
        )
    } else {
        (Vec::new(), 0)
    };
    crate::work::alloc_step(steps);
    Allocation {
        homes,
        frame,
        saved,
        call_saves,
        call_save_frame,
    }
}

/// Collects, for each caller-saved call, the live caller-saved registers that
/// must be saved before the call and reloaded after it, with their offsets in
/// the shared call-save area.
fn compute_call_saves(
    f: &Function,
    offer: Offer,
    facts: &Facts,
    homes: &[Home],
    homeless: &[bool],
    caller_saved: &[bool],
    steps: &mut u64,
) -> (Vec<CallSave>, u32) {
    let values = f.types.len();
    let mut in_alive = vec![false; values];
    let mut present: Vec<usize> = Vec::new();
    let mut last_here = vec![NONE; values];
    let mut call_saves = Vec::new();
    let mut max_frame = 0u32;

    for (b, block) in f.blocks.iter().enumerate() {
        let block_has_cs = block
            .instructions
            .iter()
            .enumerate()
            .any(|(i, _)| caller_saved[facts.base[b] + i + 1]);
        if !block_has_cs {
            continue;
        }
        *steps += present.len() as u64;
        for v in present.drain(..) {
            in_alive[v] = false;
        }
        let add = |v: Value, in_alive: &mut [bool], present: &mut Vec<usize>| {
            if !in_alive[v.0] {
                in_alive[v.0] = true;
                present.push(v.0);
            }
        };
        for v in facts.live_in[b].iter().chain(&block.params) {
            add(*v, &mut in_alive, &mut present);
        }
        for v in &facts.dead[facts.base[b]] {
            in_alive[v.0] = false;
        }
        for (i, instruction) in block.instructions.iter().enumerate() {
            let at = facts.base[b] + i + 1;
            *steps += 1;
            if caller_saved[at] {
                for v in &facts.dying[at] {
                    last_here[v.0] = at;
                }
                let mut regs: Vec<(usize, Type)> = Vec::new();
                for &v in &present {
                    if in_alive[v]
                        && last_here[v] != at
                        && let Home::Register(r) = homes[v]
                        && (!offer.is_preserved(r) || is_lost_by_calls(f.types[v]))
                    {
                        regs.push((r, f.types[v]));
                    }
                }
                if !regs.is_empty() {
                    regs.sort_unstable_by_key(|&(r, _)| r);
                    regs.dedup_by_key(|&mut (r, _)| r);
                    let slot_ty = |r: usize, ty: Type| {
                        if r < offer.float_base {
                            Type::Int(crate::scalar::Bits::B64)
                        } else {
                            ty
                        }
                    };
                    let (places, size) = lay_out(regs.iter().map(|&(r, ty)| slot_ty(r, ty)));
                    max_frame = max_frame.max(size);
                    let with_places: Vec<(usize, Type, u32)> = regs
                        .into_iter()
                        .zip(places)
                        .map(|((r, ty), place)| (r, ty, place))
                        .collect();
                    call_saves.push(CallSave {
                        block: b,
                        instruction: i,
                        regs: with_places,
                    });
                }
            }
            for v in &facts.dying[at] {
                in_alive[v.0] = false;
            }
            for r in instruction.results.iter().filter(|r| !homeless[r.0]) {
                add(*r, &mut in_alive, &mut present);
            }
            for v in &facts.dead[at] {
                in_alive[v.0] = false;
            }
        }
    }
    (call_saves, max_frame)
}

/// What liveness found, by place.
struct Facts<'a> {
    base: &'a [usize],
    live_in: &'a [Vec<Value>],
    dying: &'a FlatLists<Value>,
    dead: &'a FlatLists<Value>,
    last_use: &'a [usize],
    max_depth: &'a [u32],
    weight: &'a [u64],
}

/// The values held in registers that are alive at one point.
struct Held<'a> {
    values: Vec<Value>,
    at: Vec<usize>,
    /// The kind of register each value is held in.
    kind: &'a [u8],
    /// How many of the values are of each kind.
    counts: [usize; 2],
}

impl<'a> Held<'a> {
    fn new(kind: &'a [u8], values: usize) -> Held<'a> {
        Held {
            values: Vec::new(),
            at: vec![NONE; values],
            kind,
            counts: [0; 2],
        }
    }

    fn add(&mut self, v: Value) {
        if self.at[v.0] == NONE {
            self.at[v.0] = self.values.len();
            self.values.push(v);
            self.counts[usize::from(self.kind[v.0])] += 1;
        }
    }

    fn remove(&mut self, v: Value) {
        let at = self.at[v.0];
        if at != NONE {
            self.values.swap_remove(at);
            if let Some(moved) = self.values.get(at) {
                self.at[moved.0] = at;
            }
            self.at[v.0] = NONE;
            self.counts[usize::from(self.kind[v.0])] -= 1;
        }
    }

    fn clear(&mut self) {
        for v in self.values.drain(..) {
            self.at[v.0] = NONE;
        }
        self.counts = [0; 2];
    }
}

/// For each kind of register, whether any value held in one is alive across a
/// call: alive before it and after it, and not read last by it.
fn across_a_call(
    f: &Function,
    kinds_of: &[u8],
    facts: &Facts,
    homeless: &[bool],
    caller_saved: &[bool],
    steps: &mut u64,
) -> [bool; 2] {
    let values = f.types.len();
    let mut crosses = [false; 2];
    let mut in_alive = vec![false; values];
    let mut present: Vec<usize> = Vec::new();
    let add =
        |v: Value, in_alive: &mut [bool], present: &mut Vec<usize>, eligible: &mut [usize; 2]| {
            if !in_alive[v.0] {
                in_alive[v.0] = true;
                present.push(v.0);
                if !is_lost_by_calls(f.types[v.0]) {
                    eligible[usize::from(kinds_of[v.0])] += 1;
                }
            }
        };
    let remove = |v: Value, in_alive: &mut [bool], eligible: &mut [usize; 2]| {
        if in_alive[v.0] {
            in_alive[v.0] = false;
            if !is_lost_by_calls(f.types[v.0]) {
                eligible[usize::from(kinds_of[v.0])] -= 1;
            }
        }
    };
    for (b, block) in f.blocks.iter().enumerate() {
        *steps += present.len() as u64;
        for v in present.drain(..) {
            in_alive[v] = false;
        }
        // How many alive values of each kind may be kept in a register across a
        // call (all values except vectors).
        let mut eligible = [0usize; 2];
        *steps += (facts.live_in[b].len() + block.params.len()) as u64;
        for v in facts.live_in[b].iter().chain(&block.params) {
            add(*v, &mut in_alive, &mut present, &mut eligible);
        }
        *steps += facts.dead[facts.base[b]].len() as u64;
        for v in &facts.dead[facts.base[b]] {
            remove(*v, &mut in_alive, &mut eligible);
        }
        for (i, instruction) in block.instructions.iter().enumerate() {
            let at = facts.base[b] + i + 1;
            *steps += 1;
            if instruction.op.is_call() && !caller_saved.get(at).copied().unwrap_or(false) {
                let mut dying_eligible = [0usize; 2];
                *steps += facts.dying[at].len() as u64;
                for v in &facts.dying[at] {
                    if in_alive[v.0] && !is_lost_by_calls(f.types[v.0]) {
                        dying_eligible[usize::from(kinds_of[v.0])] += 1;
                    }
                }
                for k in 0..2 {
                    if eligible[k] > dying_eligible[k] {
                        crosses[k] = true;
                    }
                }
                if crosses == [true, true] {
                    return crosses;
                }
            }
            *steps += facts.dying[at].len() as u64;
            for v in &facts.dying[at] {
                remove(*v, &mut in_alive, &mut eligible);
            }
            for r in instruction.results.iter().filter(|r| !homeless[r.0]) {
                *steps += 1;
                add(*r, &mut in_alive, &mut present, &mut eligible);
            }
            *steps += facts.dead[at].len() as u64;
            for v in &facts.dead[at] {
                remove(*v, &mut in_alive, &mut eligible);
            }
        }
    }
    crosses
}

/// Notes, for the values a call or a return passes in order, the number of the
/// register each is passed in, for those that go in one: the k-th of a kind in
/// the k-th register of the kind, while the chip has one.
fn note_passed(f: &Function, kinds: Offer, values: &[Value], passed_in: &mut [usize]) {
    let mut seen = [0usize; 2];
    for v in values {
        let kind = kind(f.types[v.0]);
        let k = seen[kind];
        seen[kind] += 1;
        if k < kinds.of(kind).passed && passed_in[v.0] == NONE {
            passed_in[v.0] = kinds.first(kind) + k;
        }
    }
}

/// For each parameter of the function's first block, the number of the
/// register it arrives in, if it arrives in one.
fn arrivals(f: &Function, kinds: Offer, block: &crate::scalar::Block) -> Vec<Option<usize>> {
    let mut seen = [0usize; 2];
    block
        .params
        .iter()
        .map(|p| {
            let kind = kind(f.types[p.0]);
            let k = seen[kind];
            seen[kind] += 1;
            (k < kinds.of(kind).passed).then(|| kinds.first(kind) + k)
        })
        .collect()
}

/// Sends values to the frame until, at every point, no more are held in
/// registers than the chip offers, and no more are held across a call in
/// registers than a call leaves alone.
#[allow(clippy::too_many_arguments)]
fn spill(
    f: &Function,
    kinds: Offer,
    kinds_of: &[u8],
    facts: &Facts,
    spilled: &mut [bool],
    crosses: &mut [bool],
    homeless: &[bool],
    caller_saved: &[bool],
    steps: &mut u64,
) {
    let values = f.types.len();
    let mut held = Held::new(kinds_of, values);
    // Whether a value is read last at the place being looked at.
    let mut last_here = vec![NONE; values];
    let mut candidates: Vec<Value> = Vec::new();
    // Smaller key is spilled first: lowest loop depth, then lowest
    // loop-weighted access count, then furthest last use, then value index.
    let spill_key = |v: Value| {
        (
            facts.max_depth[v.0],
            facts.weight[v.0],
            std::cmp::Reverse(facts.last_use[v.0]),
            v.0,
        )
    };
    let spill_excess = |candidates: &mut [Value],
                        limit: usize,
                        spilled: &mut [bool],
                        held: &mut Held,
                        steps: &mut u64| {
        if candidates.len() <= limit {
            return;
        }
        let excess = candidates.len() - limit;
        if excess == 1 {
            *steps += candidates.len() as u64;
            let mut best = 0;
            let mut best_key = spill_key(candidates[0]);
            for (i, &v) in candidates.iter().enumerate().skip(1) {
                let k = spill_key(v);
                if k < best_key {
                    best = i;
                    best_key = k;
                }
            }
            let v = candidates[best];
            spilled[v.0] = true;
            held.remove(v);
        } else {
            candidates.select_nth_unstable_by(excess - 1, |&a, &b| {
                *steps += 1;
                spill_key(a).cmp(&spill_key(b))
            });
            *steps += excess as u64;
            for &v in &candidates[..excess] {
                spilled[v.0] = true;
                held.remove(v);
            }
        }
    };
    for (b, block) in f.blocks.iter().enumerate() {
        *steps += held.values.len() as u64;
        held.clear();
        *steps += facts.live_in[b].len() as u64;
        for v in &facts.live_in[b] {
            if !spilled[v.0] {
                held.add(*v);
            }
        }
        let mut squeeze = |held: &mut Held, spilled: &mut [bool], steps: &mut u64| {
            for kind_of in 0..2 {
                let limit = kinds.of(kind_of).count();
                if held.counts[kind_of] <= limit {
                    continue;
                }
                *steps += held.values.len() as u64;
                candidates.clear();
                candidates.extend(
                    held.values
                        .iter()
                        .copied()
                        .filter(|v| usize::from(kinds_of[v.0]) == kind_of),
                );
                spill_excess(&mut candidates, limit, spilled, held, steps);
            }
        };
        *steps += block.params.len() as u64;
        for p in &block.params {
            if !spilled[p.0] {
                held.add(*p);
            }
        }
        squeeze(&mut held, spilled, steps);
        *steps += facts.dead[facts.base[b]].len() as u64;
        for v in &facts.dead[facts.base[b]] {
            held.remove(*v);
        }
        for (i, instruction) in block.instructions.iter().enumerate() {
            let at = facts.base[b] + i + 1;
            *steps += 1;
            if instruction.op.is_call() && !caller_saved.get(at).copied().unwrap_or(false) {
                *steps += (facts.dying[at].len() + held.values.len()) as u64;
                for v in &facts.dying[at] {
                    last_here[v.0] = at;
                }
                let mut across: Vec<Value> = (held.values.iter().copied())
                    .filter(|v| last_here[v.0] != at)
                    .collect();
                for v in &across {
                    crosses[v.0] = true;
                }
                // A vector alive across a call is in the frame.
                for v in across.iter().filter(|v| is_lost_by_calls(f.types[v.0])) {
                    spilled[v.0] = true;
                    held.remove(*v);
                }
                across.retain(|v| !spilled[v.0]);
                for kind_of in 0..2 {
                    let limit = kinds.of(kind_of).preserved;
                    let mut of_kind: Vec<Value> = (across.iter().copied())
                        .filter(|v| usize::from(kinds_of[v.0]) == kind_of)
                        .collect();
                    spill_excess(&mut of_kind, limit, spilled, &mut held, steps);
                }
            }
            *steps += facts.dying[at].len() as u64;
            for v in &facts.dying[at] {
                held.remove(*v);
            }
            for r in &instruction.results {
                if !spilled[r.0] && !homeless[r.0] {
                    held.add(*r);
                }
            }
            squeeze(&mut held, spilled, steps);
            *steps += facts.dead[at].len() as u64;
            for v in &facts.dead[at] {
                held.remove(*v);
            }
        }
    }
}

/// The registers that the values given to a parameter, or the parameters a
/// value is given to, are in so far, ordered by loop-weighted affinity, and
/// then the one a call passes the value in or takes it from, if it has one.
/// A value that moves in or out of the register of the one it is given to or
/// takes is not moved at the jump.
struct Near {
    registers: [usize; Near::MOST],
    count: usize,
}

impl Near {
    const MOST: usize = 5;

    fn of_weighted(
        others: impl Iterator<Item = (Value, u64)>,
        register: &[usize],
        spilled: &[bool],
        passed: usize,
        steps: &mut u64,
    ) -> Near {
        let mut found = [(NONE, 0u64); Near::MOST];
        let mut kinds = 0;
        for (v, w) in others {
            *steps += 1;
            let r = register[v.0];
            if r == NONE || spilled[v.0] {
                continue;
            }
            match found[..kinds].iter_mut().find(|(seen, _)| *seen == r) {
                Some((_, total)) => *total = total.saturating_add(w),
                None if kinds < Near::MOST - 1 => {
                    found[kinds] = (r, w);
                    kinds += 1;
                }
                None => {}
            }
        }
        // The sort keeps the order they were found in among those that tie.
        found[..kinds].sort_by_key(|&(_, w)| std::cmp::Reverse(w));
        let mut near = Near {
            registers: [NONE; Near::MOST],
            count: kinds,
        };
        for (slot, (r, _)) in near.registers.iter_mut().zip(&found[..kinds]) {
            *slot = *r;
        }
        if passed != NONE && !near.registers[..near.count].contains(&passed) {
            near.registers[near.count] = passed;
            near.count += 1;
        }
        near
    }

    fn none() -> Near {
        Near {
            registers: [NONE; Near::MOST],
            count: 0,
        }
    }

    fn registers(&self) -> &[usize] {
        &self.registers[..self.count]
    }
}

/// Gives the value the register it arrives in, if it has one and may have it
/// and no value alive holds it, and otherwise the first of the registers
/// `near` that it may have and no value alive holds (respecting
/// `prefer_preserved_over_caller` when a higher-weight loop back-edge needs a
/// preserved register), and otherwise a free register outside `avoid_mask`,
/// falling back to any free register from those it may have, or sending it to
/// the frame when there is none.
#[allow(clippy::too_many_arguments)]
fn colour(
    kinds: Offer,
    holder: &mut [usize],
    register: &mut [usize],
    spilled: &mut [bool],
    crosses: &[bool],
    (v, of_kind): (Value, usize),
    arrives: Option<usize>,
    near: &[usize],
    avoid_mask: u64,
    prefer_preserved: bool,
    prefer_preserved_over_caller: bool,
    steps: &mut u64,
) {
    if spilled[v.0] {
        return;
    }
    let offered = kinds.of(of_kind);
    let first = kinds.first(of_kind);
    let preserved_from = first + offered.changed;
    let from = if crosses[v.0] { preserved_from } else { first };
    let to = first + offered.count();
    let free = |r: usize| r >= from && r < to && holder[r] == NONE;
    let avoided = |r: usize| r < 64 && (avoid_mask & (1u64 << r)) != 0;
    let pick_range = |lo: usize, hi: usize, steps: &mut u64| {
        (lo..hi)
            .find(|&r| {
                *steps += 1;
                holder[r] == NONE && !avoided(r)
            })
            .or_else(|| {
                (lo..hi).find(|&r| {
                    *steps += 1;
                    holder[r] == NONE
                })
            })
    };
    *steps += 1;
    let chosen = arrives
        .filter(|&r| free(r))
        .or_else(|| {
            if prefer_preserved_over_caller && !crosses[v.0] && preserved_from < to {
                near.iter()
                    .copied()
                    .find(|&r| free(r) && r >= preserved_from)
                    .or_else(|| pick_range(preserved_from, to, steps))
                    .or_else(|| near.iter().copied().find(|&r| free(r)))
            } else {
                near.iter().copied().find(|&r| free(r))
            }
        })
        .or_else(|| {
            if crosses[v.0] {
                pick_range(from, to, steps)
            } else if prefer_preserved {
                pick_range(preserved_from, to, steps)
                    .or_else(|| pick_range(from, preserved_from, steps))
            } else {
                pick_range(from, preserved_from, steps)
                    .or_else(|| pick_range(preserved_from, to, steps))
            }
        });
    match chosen {
        Some(r) => {
            holder[r] = v.0;
            register[v.0] = r;
        }
        None => spilled[v.0] = true,
    }
}

/// Post-colouring move coalescing: for any remaining register-to-register jump
/// copy `(arg -> param)` with `register[arg] != register[param]`, tries to
/// recolour `arg` to `register[param]` or `param` to `register[arg]` when the
/// target register is legal, completely interference-free across the value's
/// live range, and strictly reduces total loop-weighted move cost.
#[allow(clippy::too_many_arguments)]
fn coalesce_moves(
    f: &Function,
    kinds: Offer,
    kinds_of: &[u8],
    facts: &Facts,
    defined_in: &[usize],
    uses: &FlatLists<(usize, usize)>,
    preds: &FlatLists<usize>,
    loop_depth: &[u32],
    passed_in: &[usize],
    spilled: &[bool],
    crosses: &[bool],
    homeless: &[bool],
    register: &mut [usize],
    steps: &mut u64,
) {
    let small_fn = f.blocks.len() <= 32;
    let mut uncoalesced: Vec<(usize, usize, u64)> = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        let d = loop_depth[b];
        if d == 0 && !small_fn {
            continue;
        }
        let w = depth_weight(d);
        for jump in block.end.jumps() {
            for (arg, param) in jump.args.iter().zip(&f.blocks[jump.block].params) {
                let a = arg.0;
                let p = param.0;
                if a == p || homeless[a] || spilled[a] || spilled[p] {
                    continue;
                }
                let ra = register[a];
                let rp = register[p];
                if ra != NONE && rp != NONE && ra != rp && kinds_of[a] == kinds_of[p] {
                    uncoalesced.push((a, p, w));
                }
            }
        }
    }
    if uncoalesced.is_empty() {
        return;
    }

    // Map only values participating in uncoalesced edges to compact slots.
    let values = f.types.len();
    let mut slot = vec![NONE; values];
    let mut slot_count = 0usize;
    for &(a, p, _) in &uncoalesced {
        if slot[a] == NONE {
            slot[a] = slot_count;
            slot_count += 1;
        }
        if slot[p] == NONE {
            slot[p] = slot_count;
            slot_count += 1;
        }
    }
    let mut adj: Vec<Vec<(usize, u64)>> = vec![Vec::new(); slot_count];
    for (b, block) in f.blocks.iter().enumerate() {
        let w = depth_weight(loop_depth[b]);
        for jump in block.end.jumps() {
            *steps += jump.args.len() as u64;
            for (arg, param) in jump.args.iter().zip(&f.blocks[jump.block].params) {
                let a = arg.0;
                let p = param.0;
                if a == p || homeless[a] || spilled[a] || spilled[p] || kinds_of[a] != kinds_of[p] {
                    continue;
                }
                if register[a] != NONE && register[p] != NONE {
                    if slot[a] != NONE {
                        adj[slot[a]].push((p, w));
                    }
                    if slot[p] != NONE {
                        adj[slot[p]].push((a, w));
                    }
                }
            }
        }
    }

    // Prioritize innermost-loop moves first (deterministic tie-break).
    uncoalesced.sort_unstable_by(|&(a1, p1, w1), &(a2, p2, w2)| {
        w2.cmp(&w1)
            .then_with(|| a1.cmp(&a2))
            .then_with(|| p1.cmp(&p2))
    });

    let arrival = arrivals(f, kinds, &f.blocks[0]);
    let is_pinned = |v: usize, cur_r: usize| -> bool {
        if defined_in[v] != 0 {
            return false;
        }
        f.blocks[0]
            .params
            .iter()
            .zip(&arrival)
            .any(|(p, a)| p.0 == v && *a == Some(cur_r))
    };

    let mut seen = vec![0usize; f.blocks.len()];
    let mut mark = 0usize;
    let mut stack = Vec::new();
    let mut live_blocks = Vec::new();
    let mut block_budget = 2 * f.blocks.len().clamp(16, 64);

    let is_legal = |v: usize, new_r: usize| -> bool {
        let of_kind = usize::from(kinds_of[v]);
        let offered = kinds.of(of_kind);
        let first = kinds.first(of_kind);
        let from = if crosses[v] {
            first + offered.changed
        } else {
            first
        };
        let to = first + offered.count();
        new_r >= from && new_r < to
    };

    let profitable = |v: usize, old_r: usize, new_r: usize, register: &[usize]| -> bool {
        let mut gain = 0u64;
        let mut loss = 0u64;
        for &(other, w) in &adj[slot[v]] {
            let ro = register[other];
            if ro == new_r {
                gain = gain.saturating_add(w);
            } else if ro == old_r {
                loss = loss.saturating_add(w);
            }
        }
        if passed_in[v] != NONE {
            let pw = if defined_in[v] != NONE {
                depth_weight(loop_depth[defined_in[v]])
            } else {
                1
            };
            if passed_in[v] == new_r {
                gain = gain.saturating_add(pw);
            } else if passed_in[v] == old_r {
                loss = loss.saturating_add(pw);
            }
        }
        gain > loss
    };

    for (a, p, _) in uncoalesced {
        if block_budget == 0 {
            break;
        }
        let ra = register[a];
        let rp = register[p];
        if ra == rp {
            continue;
        }
        // Try recolouring `a` -> `rp` first, then `p` -> `ra`.
        for (v, old_r, new_r) in [(a, ra, rp), (p, rp, ra)] {
            if block_budget == 0 {
                break;
            }
            if is_pinned(v, old_r) || !is_legal(v, new_r) || !profitable(v, old_r, new_r, register)
            {
                continue;
            }
            mark += 1;
            if can_recolour(
                f,
                facts,
                defined_in,
                uses,
                preds,
                spilled,
                homeless,
                register,
                v,
                new_r,
                &mut seen,
                mark,
                &mut stack,
                &mut live_blocks,
                &mut block_budget,
                steps,
            ) {
                register[v] = new_r;
                break;
            }
        }
    }
}

/// Checks whether value `v` does not interfere with any other value currently
/// assigned to `new_r` across every block where `v` is live.
#[allow(clippy::too_many_arguments)]
fn can_recolour(
    f: &Function,
    facts: &Facts,
    defined_in: &[usize],
    uses: &FlatLists<(usize, usize)>,
    preds: &FlatLists<usize>,
    spilled: &[bool],
    homeless: &[bool],
    register: &[usize],
    v: usize,
    new_r: usize,
    seen: &mut [usize],
    mark: usize,
    stack: &mut Vec<usize>,
    live_blocks: &mut Vec<usize>,
    block_budget: &mut usize,
    steps: &mut u64,
) -> bool {
    let def_b = defined_in[v];
    if def_b == NONE {
        return false;
    }
    stack.clear();
    live_blocks.clear();
    seen[def_b] = mark;
    live_blocks.push(def_b);
    for &(b, _) in &uses[v] {
        *steps += 1;
        if seen[b] != mark {
            seen[b] = mark;
            live_blocks.push(b);
            if b != def_b {
                stack.push(b);
            }
        }
    }
    while let Some(b) = stack.pop() {
        for &p in &preds[b] {
            *steps += 1;
            if seen[p] != mark {
                seen[p] = mark;
                live_blocks.push(p);
                if p != def_b {
                    stack.push(p);
                }
            }
        }
    }
    if live_blocks.len() > *block_budget {
        *block_budget = 0;
        return false;
    }
    *block_budget -= live_blocks.len();

    for &b in live_blocks.iter() {
        let block = &f.blocks[b];
        let mut v_live = false;
        let mut r_holder = NONE;
        *steps += (facts.live_in[b].len() + block.params.len()) as u64;
        for u in facts.live_in[b].iter().chain(&block.params) {
            if u.0 == v {
                v_live = true;
            } else if !spilled[u.0] && register[u.0] == new_r {
                r_holder = u.0;
            }
        }
        if v_live && r_holder != NONE {
            return false;
        }
        for u in &facts.dead[facts.base[b]] {
            if u.0 == v {
                v_live = false;
            } else if u.0 == r_holder {
                r_holder = NONE;
            }
        }
        for (i, instruction) in block.instructions.iter().enumerate() {
            let at = facts.base[b] + i + 1;
            *steps += 1;
            for u in &facts.dying[at] {
                if u.0 == v {
                    v_live = false;
                } else if u.0 == r_holder {
                    r_holder = NONE;
                }
            }
            for res in instruction.results.iter().filter(|r| !homeless[r.0]) {
                if spilled[res.0] {
                    continue;
                }
                if res.0 == v {
                    v_live = true;
                } else if register[res.0] == new_r {
                    r_holder = res.0;
                }
            }
            if v_live && r_holder != NONE {
                return false;
            }
            for u in &facts.dead[at] {
                if u.0 == v {
                    v_live = false;
                } else if u.0 == r_holder {
                    r_holder = NONE;
                }
            }
        }
    }
    true
}

fn release(holder: &mut [usize], register: &[usize], values: &[Value], steps: &mut u64) {
    *steps += values.len() as u64;
    for v in values {
        let r = register[v.0];
        if r != NONE && holder[r] == v.0 {
            holder[r] = NONE;
        }
    }
}

/// Whether a block that the first reaches can be reached again from itself:
/// a walk from the first block comes to a jump to a block it is still inside.
fn has_a_loop(blocks: &[crate::scalar::Block]) -> bool {
    // 0 not yet reached, 1 inside the walk, 2 left.
    let mut state = vec![0u8; blocks.len()];
    state[0] = 1;
    let mut stack = vec![(0, 0)];
    while let Some((b, i)) = stack.last_mut() {
        if let Some(s) = blocks[*b].end.jumps().get(*i).map(|j| j.block) {
            *i += 1;
            match state[s] {
                1 => return true,
                0 => {
                    state[s] = 1;
                    stack.push((s, 0));
                }
                _ => {}
            }
        } else {
            state[*b] = 2;
            stack.pop();
        }
    }
    false
}

/// Weight of a single definition or use at the given loop nesting depth.
fn depth_weight(depth: u32) -> u64 {
    1u64 << (4 * depth.min(12))
}

/// The blocks in reverse postorder of a walk from the first, so each comes
/// after every block that it can only be reached through, then the blocks
/// that nothing reaches, in order. Also returns how many blocks are reachable
/// from block 0 and whether the reachable part contains any back-edge.
fn reverse_postorder(blocks: &[crate::scalar::Block]) -> (Vec<usize>, usize, bool) {
    // 0 not yet reached, 1 on the walk stack, 2 finished.
    let mut state = vec![0u8; blocks.len()];
    let mut post = Vec::with_capacity(blocks.len());
    let mut order = Vec::with_capacity(blocks.len());
    let mut reachable = 0;
    let mut has_back_edge = false;
    for root in 0..blocks.len() {
        if state[root] != 0 {
            continue;
        }
        let from = post.len();
        state[root] = 1;
        let mut stack = vec![(root, 0)];
        while let Some((b, i)) = stack.last_mut() {
            if let Some(s) = blocks[*b].end.jumps().get(*i).map(|j| j.block) {
                *i += 1;
                match state[s] {
                    0 => {
                        state[s] = 1;
                        stack.push((s, 0));
                    }
                    1 if root == 0 => {
                        has_back_edge = true;
                    }
                    _ => {}
                }
            } else {
                state[*b] = 2;
                post.push(*b);
                stack.pop();
            }
        }
        order.extend(post[from..].iter().rev());
        if root == 0 {
            reachable = order.len();
        }
    }
    (order, reachable, has_back_edge)
}

/// Natural loop nesting depth of each block. Returns all zeros immediately
/// when the function has no back-edge.
fn loop_depths(
    f: &Function,
    rpo: &[usize],
    preds: &FlatLists<usize>,
    has_back_edge: bool,
) -> Vec<u32> {
    let blocks = f.blocks.len();
    let mut depth = vec![0u32; blocks];
    if !has_back_edge || rpo.is_empty() {
        return depth;
    }

    let mut rpo_pos = vec![NONE; blocks];
    for (pos, &b) in rpo.iter().enumerate() {
        rpo_pos[b] = pos;
    }

    // Immediate dominators via Cooper, Harvey, and Kennedy.
    let mut idom = vec![NONE; blocks];
    idom[rpo[0]] = rpo[0];
    let meet = |idom: &[usize], mut a: usize, mut b: usize| {
        while a != b {
            while rpo_pos[a] > rpo_pos[b] {
                a = idom[a];
            }
            while rpo_pos[b] > rpo_pos[a] {
                b = idom[b];
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &rpo[1..] {
            let mut done = preds[b].iter().copied().filter(|&p| idom[p] != NONE);
            let first = done.next().expect("reachable block has a predecessor");
            let new = done.fold(first, |a, p| meet(&idom, a, p));
            if idom[b] != new {
                idom[b] = new;
                changed = true;
            }
        }
    }

    // Dominator tree entry/exit times for O(1) dominance checks.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); blocks];
    for &b in &rpo[1..] {
        children[idom[b]].push(b);
    }
    let mut dom_in = vec![0usize; blocks];
    let mut dom_out = vec![0usize; blocks];
    let mut clock = 0usize;
    let mut walk = vec![(rpo[0], 0usize)];
    while let Some((b, next)) = walk.last_mut() {
        let b = *b;
        if let Some(&c) = children[b].get(*next) {
            *next += 1;
            clock += 1;
            dom_in[c] = clock;
            walk.push((c, 0));
        } else {
            dom_out[b] = clock;
            walk.pop();
        }
    }
    let dominates = |a: usize, b: usize| dom_in[a] <= dom_in[b] && dom_in[b] <= dom_out[a];

    // Group natural loop latches by header.
    let mut latches: Vec<Vec<usize>> = vec![Vec::new(); blocks];
    for &u in rpo {
        for h in f.blocks[u].end.successors() {
            if rpo_pos[h] != NONE && dominates(h, u) {
                latches[h].push(u);
            }
        }
    }

    // Mark each natural loop body using a reusable timestamp array.
    let mut seen_loop = vec![NONE; blocks];
    let mut work = Vec::new();
    for &h in rpo {
        if latches[h].is_empty() {
            continue;
        }
        seen_loop[h] = h;
        depth[h] += 1;
        work.clear();
        for &u in &latches[h] {
            if seen_loop[u] != h {
                seen_loop[u] = h;
                depth[u] += 1;
                work.push(u);
            }
        }
        while let Some(b) = work.pop() {
            for &p in &preds[b] {
                if rpo_pos[p] != NONE && seen_loop[p] != h {
                    seen_loop[p] = h;
                    depth[p] += 1;
                    work.push(p);
                }
            }
        }
    }
    depth
}
