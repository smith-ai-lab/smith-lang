//! Which of a function's values can be, or hold, memory that the function
//! gives back as its result.
//!
//! The handler of `alloc` builds a function's result in its caller's memory
//! and its other lists and texts in memory it gives up when it returns. Which
//! is which is decided here, for each value, from the function alone.
//!
//! Two values are put in one group when memory that one is, or holds, can be
//! reached through the other: an address and the address moved from it, an
//! address and the addresses held at it, a value and what a block it jumps to
//! calls it, and every address a call takes or gives. A group is *given back*
//! when it has an address the function returns. The test errs towards giving
//! back: it never says a value stays when it may not, and a word of 8 bytes
//! that is no address is taken for one only where it moves through memory,
//! which is how a copy of a list's elements moves an address. A value that
//! holds no address is never in a group, and neither is a constant, which
//! names memory but is none the function made.

use super::common::dominated;
use super::graph::jumps;
use super::{Bits, Constant, End, Function, Instruction, Op, Program, System, Type, Value};

/// Interprocedural aliasing and mutation summary for every function in a
/// program, so `grouped_with` does not merge read-only arguments with fresh
/// allocations returned by a call.
pub struct CallSummaries {
    /// For each function `k`, `arg_to_result[k][a][r]` is whether result `r`
    /// can alias or hold memory reachable from parameter `a`.
    arg_to_result: Vec<Vec<Vec<bool>>>,
    /// For each function `k`, `result_to_result[k][r1][r2]` is whether result
    /// `r1` and result `r2` can alias or share memory.
    result_to_result: Vec<Vec<Vec<bool>>>,
    /// For each function `k`, `arg_stored[k][a]` is whether `k` (or a callee)
    /// stores an address or 64-bit word into memory reachable from parameter `a`.
    arg_stored: Vec<Vec<bool>>,
    /// For each function `k`, `result_fresh[k][r]` is whether result `r`
    /// (when `Type::Address`) cannot alias any input parameter of `k`.
    result_fresh: Vec<Vec<bool>>,
}

impl CallSummaries {
    /// Computes interprocedural aliasing and mutation summaries to fixed point.
    pub fn compute(program: &Program, forced: &[bool]) -> CallSummaries {
        let mut summaries = CallSummaries {
            arg_to_result: program
                .functions
                .iter()
                .enumerate()
                .map(|(k, f)| {
                    let np = f.blocks.first().map_or(0, |b| b.params.len());
                    let nr = f.results.len();
                    vec![vec![forced[k]; nr]; np]
                })
                .collect(),
            result_to_result: program
                .functions
                .iter()
                .enumerate()
                .map(|(k, f)| {
                    let nr = f.results.len();
                    vec![vec![forced[k]; nr]; nr]
                })
                .collect(),
            arg_stored: program
                .functions
                .iter()
                .enumerate()
                .map(|(k, f)| {
                    let np = f.blocks.first().map_or(0, |b| b.params.len());
                    vec![forced[k]; np]
                })
                .collect(),
            result_fresh: program
                .functions
                .iter()
                .map(|f| vec![false; f.results.len()])
                .collect(),
        };
        let holds_ty = |ty: Type| ty == Type::Address || ty == Type::Int(Bits::B64);
        loop {
            let mut changed = false;
            for (k, f) in program.functions.iter().enumerate() {
                if forced[k] || f.blocks.is_empty() {
                    continue;
                }
                let (mut groups, constant, stored_groups) = grouped_with(f, Some(&summaries));
                let params = &f.blocks[0].params;
                for (a, p) in params.iter().enumerate() {
                    if !holds_ty(f.types[p.0]) {
                        continue;
                    }
                    let ga = groups.find(p.0);
                    if stored_groups[ga] && !summaries.arg_stored[k][a] {
                        summaries.arg_stored[k][a] = true;
                        changed = true;
                    }
                    for block in &f.blocks {
                        if let End::Return(values) = &block.end {
                            for (r, rv) in values.iter().enumerate() {
                                if holds_ty(f.types[rv.0])
                                    && !constant[rv.0]
                                    && groups.find(rv.0) == ga
                                    && !summaries.arg_to_result[k][a][r]
                                {
                                    summaries.arg_to_result[k][a][r] = true;
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                let nr = f.results.len();
                if nr > 1 {
                    let mut return_groups: Vec<Vec<usize>> = vec![Vec::new(); nr];
                    for block in &f.blocks {
                        if let End::Return(values) = &block.end {
                            for (r, rv) in values.iter().enumerate() {
                                if holds_ty(f.types[rv.0]) && !constant[rv.0] {
                                    let gr = groups.find(rv.0);
                                    if !return_groups[r].contains(&gr) {
                                        return_groups[r].push(gr);
                                    }
                                }
                            }
                        }
                    }
                    for r1 in 0..nr {
                        for r2 in (r1 + 1)..nr {
                            if !summaries.result_to_result[k][r1][r2]
                                && return_groups[r1]
                                    .iter()
                                    .any(|g| return_groups[r2].contains(g))
                            {
                                summaries.result_to_result[k][r1][r2] = true;
                                summaries.result_to_result[k][r2][r1] = true;
                                changed = true;
                            }
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for (k, f) in program.functions.iter().enumerate() {
            if forced[k] || f.blocks.is_empty() {
                continue;
            }
            let np = f.blocks[0].params.len();
            for (r, &ty) in f.results.iter().enumerate() {
                if ty == Type::Address {
                    let aliases_any = (0..np).any(|a| summaries.arg_to_result[k][a][r]);
                    summaries.result_fresh[k][r] = !aliases_any;
                }
            }
        }
        summaries
    }

    pub fn result_is_fresh(&self, function: usize, result_idx: usize) -> bool {
        self.result_fresh
            .get(function)
            .and_then(|v| v.get(result_idx))
            .copied()
            .unwrap_or(false)
    }

    pub fn arg_stored(&self, function: usize, arg_idx: usize) -> bool {
        self.arg_stored
            .get(function)
            .and_then(|v| v.get(arg_idx))
            .copied()
            .unwrap_or(true)
    }

    pub fn arg_to_result(&self, function: usize, arg_idx: usize, result_idx: usize) -> bool {
        self.arg_to_result
            .get(function)
            .and_then(|v| v.get(arg_idx))
            .and_then(|v| v.get(result_idx))
            .copied()
            .unwrap_or(true)
    }

    pub fn result_to_result(&self, function: usize, r1: usize, r2: usize) -> bool {
        self.result_to_result
            .get(function)
            .and_then(|v| v.get(r1))
            .and_then(|v| v.get(r2))
            .copied()
            .unwrap_or(true)
    }
}

/// A natural loop in a function, identified by its dominating header block.
pub struct NaturalLoop {
    pub header: usize,
    pub inside: Vec<bool>,
    pub back_edges: Vec<(usize, usize)>,
    pub exit_edges: Vec<(usize, usize)>,
    pub entries: Vec<(usize, usize)>,
}

/// Finds all natural loops of `f` along with their dominator parent table.
pub fn natural_loops(f: &Function) -> (Vec<NaturalLoop>, Vec<usize>) {
    let n = f.blocks.len();
    let tree = dominated(f);
    let mut parent = vec![usize::MAX; n];
    for (b, children) in tree.iter().enumerate() {
        for &c in children {
            parent[c] = b;
        }
    }
    let reached = {
        let mut done = vec![false; n];
        let mut stack = vec![0];
        while let Some(b) = stack.pop() {
            done[b] = true;
            stack.extend(tree[b].iter().copied());
        }
        done
    };
    let dominates = |h: usize, mut b: usize| -> bool {
        loop {
            if b == h {
                return true;
            }
            if b == 0 || parent[b] == usize::MAX {
                return false;
            }
            b = parent[b];
        }
    };
    let mut headers: Vec<usize> = Vec::new();
    let mut back: Vec<(usize, usize, usize)> = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        if !reached[b] {
            continue;
        }
        for (j, jump) in jumps(&block.end).iter().enumerate() {
            if reached[jump.block] && dominates(jump.block, b) {
                back.push((b, j, jump.block));
                if !headers.contains(&jump.block) {
                    headers.push(jump.block);
                }
            }
        }
    }
    if headers.is_empty() {
        return (Vec::new(), parent);
    }
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, block) in f.blocks.iter().enumerate() {
        if reached[b] {
            for jump in jumps(&block.end) {
                before[jump.block].push(b);
            }
        }
    }
    let mut loops = Vec::with_capacity(headers.len());
    for header in headers {
        let mut inside = vec![false; n];
        inside[header] = true;
        let mut stack: Vec<usize> = Vec::new();
        let mut back_edges = Vec::new();
        for &(b, j, h) in &back {
            if h == header {
                back_edges.push((b, j));
                if !inside[b] {
                    inside[b] = true;
                    stack.push(b);
                }
            }
        }
        while let Some(b) = stack.pop() {
            for &p in &before[b] {
                if !inside[p] {
                    inside[p] = true;
                    stack.push(p);
                }
            }
        }
        let mut exit_edges = Vec::new();
        let mut entries = Vec::new();
        for (b, block) in f.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for (j, jump) in jumps(&block.end).iter().enumerate() {
                if inside[b] && !inside[jump.block] {
                    exit_edges.push((b, j));
                } else if !inside[b] && jump.block == header {
                    entries.push((b, j));
                }
            }
        }
        loops.push(NaturalLoop {
            header,
            inside,
            back_edges,
            exit_edges,
            entries,
        });
    }
    (loops, parent)
}

/// Computes `(made, escapes_iter)` for a natural loop `l`:
/// - `made[v]` is true if `v` is defined inside `l` (excluding `l.header.params`).
/// - `escapes_iter[g]` is true if group `g` contains a value with `!made[v]`
///   (defined outside `l` or in `l.header.params`) OR a value used directly as
///   an operand in a block outside `l`.
fn loop_escape_groups(
    f: &Function,
    l: &NaturalLoop,
    groups: &mut Groups,
    constant: &[bool],
) -> (Vec<bool>, Vec<bool>) {
    let holds = |v: usize| f.types[v] == Type::Address || f.types[v] == Type::Int(Bits::B64);
    let mut made = vec![false; f.types.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        if !l.inside[b] {
            continue;
        }
        if b != l.header {
            for p in &block.params {
                made[p.0] = true;
            }
        }
        for i in &block.instructions {
            for r in &i.results {
                made[r.0] = true;
            }
        }
    }
    let mut escapes_iter = vec![false; f.types.len()];
    for v in 0..f.types.len() {
        if !made[v] && holds(v) && !constant[v] {
            escapes_iter[groups.find(v)] = true;
        }
    }
    for (b, block) in f.blocks.iter().enumerate() {
        if l.inside[b] {
            continue;
        }
        for i in &block.instructions {
            for v in i.op.operands() {
                if holds(v.0) && !constant[v.0] {
                    escapes_iter[groups.find(v.0)] = true;
                }
            }
        }
        for v in block.end.operands() {
            if holds(v.0) && !constant[v.0] {
                escapes_iter[groups.find(v.0)] = true;
            }
        }
    }
    (made, escapes_iter)
}

/// For each value of the function, whether it is in a group that the function
/// gives back through an address it returns, using interprocedural `summaries`
/// and promoting values that escape a natural loop iteration out of the
/// per-iteration scratch stack whenever that loop has iteration-local
/// allocations to reclaim.
pub fn given_back_with(
    f: &Function,
    regions: bool,
    summaries: Option<&CallSummaries>,
    allocates_fn: &dyn Fn(usize) -> bool,
) -> Vec<bool> {
    let (mut groups, constant, _) = grouped_with(f, summaries);
    let mut back = vec![false; f.types.len()];
    for block in &f.blocks {
        if let End::Return(values) = &block.end {
            for v in values.iter().filter(|v| f.types[v.0] == Type::Address) {
                back[groups.find(v.0)] = true;
            }
        }
    }
    // What a region keeps is built in the region, which is where a function
    // builds what it returns, so it is given back as that is.
    if regions {
        for i in f.blocks.iter().flat_map(|b| &b.instructions) {
            if let Op::System {
                call: System::RegionKeep,
                args,
            } = &i.op
            {
                for v in args[2..].iter().filter(|v| f.types[v.0] == Type::Address) {
                    back[groups.find(v.0)] = true;
                }
            }
        }
    }
    // A value of an arena that is, or is held with, a value that is made
    // outside it is read after it ends, so it is built in the memory outside.
    let holds = |v: usize| f.types[v] == Type::Address || f.types[v] == Type::Int(Bits::B64);
    for inside in arenas(f) {
        let mut within = vec![false; f.types.len()];
        let mut outside = vec![false; f.types.len()];
        for v in (0..f.types.len()).filter(|v| holds(*v) && !constant[*v]) {
            let group = groups.find(v);
            if inside[v] {
                within[group] = true;
            } else {
                outside[group] = true;
            }
        }
        for g in 0..f.types.len() {
            if within[g] && outside[g] {
                back[g] = true;
            }
        }
    }
    // For each natural loop that has at least one iteration-local allocation,
    // promote allocations that cross the iteration boundary out of the
    // per-iteration scratch stack so the loop can reset `temporaries` on every
    // back-edge and exit.
    if summaries.is_some() && f.name != "<gpu_init>" {
        let (loops, _) = natural_loops(f);
        for l in &loops {
            let (made, escapes_iter) = loop_escape_groups(f, l, &mut groups, &constant);
            let mut has_local_alloc = false;
            for (b, block) in f.blocks.iter().enumerate() {
                if !l.inside[b] {
                    continue;
                }
                for i in &block.instructions {
                    let is_alloc = match &i.op {
                        Op::System {
                            call: System::Allocate | System::OwnedFreeze,
                            ..
                        } => true,
                        Op::Call { function, .. } => allocates_fn(*function),
                        _ => false,
                    };
                    if !is_alloc {
                        continue;
                    }
                    let all_local = i
                        .results
                        .iter()
                        .filter(|r| f.types[r.0] == Type::Address)
                        .all(|r| {
                            let g = groups.find(r.0);
                            !back[g] && !escapes_iter[g]
                        });
                    if all_local {
                        has_local_alloc = true;
                        break;
                    }
                }
                if has_local_alloc {
                    break;
                }
            }
            if has_local_alloc {
                for v in 0..f.types.len() {
                    if made[v] && holds(v) && !constant[v] {
                        let g = groups.find(v);
                        if escapes_iter[g] {
                            back[g] = true;
                        }
                    }
                }
            }
        }
    }
    (0..f.types.len())
        .map(|v| !constant[v] && back[groups.find(v)])
        .collect()
}

/// A region frame's definition site and the per-block upper bound of instructions
/// at which the frame is still live (before any `RegionFree` or `RegionMove`
/// ends it).
struct RegionFrame {
    frame: Value,
    def_block: usize,
    def_ins: usize,
    live_end: Vec<Option<usize>>,
}

/// Which memory of a function is kept in the region of a handler's state, and where
/// the frame of that region is at each place of the function.
pub struct Regioned {
    /// For each value, the region it is built in, by how many handlers that have a
    /// region it is inside, when it is an address that is in a group with a value
    /// that a `RegionKeep` keeps, so that it is read after the function, and the
    /// child that runs it, has ended. A group that is kept in two regions is built
    /// in the outer, which is given back last.
    of: Vec<Option<u64>>,
    /// For each region, the names of its frame that the function has, where they
    /// are made, and where they remain live before `RegionFree` or `RegionMove`.
    frames: std::collections::HashMap<u64, Vec<RegionFrame>>,
    /// The block that immediately dominates each block.
    idom: Vec<usize>,
}

impl Regioned {
    /// Whether the value is kept by a region, wherever in the function it is built.
    pub fn kept(&self, v: Value) -> bool {
        self.of[v.0].is_some()
    }

    /// Whether the value is built in a region at the place, which is the
    /// instruction `at` of the block.
    pub fn holds(&self, v: Value, block: usize, at: usize) -> bool {
        self.frame_at(v, block, at).is_some()
    }

    /// The frame of the region the value is built in at the place, which is the
    /// instruction `at` of the block, as a name that is made before the place and
    /// has not yet been ended by `RegionFree` or `RegionMove`.
    /// A value that a region keeps has no frame at a place that no live frame of
    /// the region covers, as the places of a function that installs one handler
    /// after the other, or after the region has been moved or freed, and is built
    /// there as a value that no region keeps is.
    pub fn frame_at(&self, v: Value, block: usize, at: usize) -> Option<Value> {
        let depth = self.of[v.0]?;
        let dominates = |db: usize, di: usize| {
            if db == block {
                return di <= at;
            }
            let mut b = block;
            while b != 0 && self.idom[b] != usize::MAX {
                b = self.idom[b];
                if b == db {
                    return true;
                }
            }
            false
        };
        self.frames
            .get(&depth)?
            .iter()
            .find(|rf| {
                dominates(rf.def_block, rf.def_ins)
                    && rf.live_end[block].is_some_and(|end| at < end)
            })
            .map(|rf| rf.frame)
    }
}

/// Computes, for each block of `f`, the instruction index up to which `frame`
/// remains live when reached from `(def_block, def_ins)` without passing a
/// `RegionFree` or `RegionMove` of `frame`.
fn region_live_end(
    f: &Function,
    frame: Value,
    def_block: usize,
    def_ins: usize,
) -> Vec<Option<usize>> {
    let mut live_end: Vec<Option<usize>> = vec![None; f.blocks.len()];
    let mut work = vec![(def_block, def_ins)];
    while let Some((b, from)) = work.pop() {
        if from == 0 && live_end[b].is_some() {
            continue;
        }
        let mut end = f.blocks[b].instructions.len();
        let mut closed = false;
        for (idx, ins) in f.blocks[b].instructions[from..].iter().enumerate() {
            if matches!(
                &ins.op,
                Op::System {
                    call: System::RegionFree | System::RegionMove,
                    args,
                } if args[0] == frame
            ) {
                end = from + idx;
                closed = true;
                break;
            }
        }
        live_end[b] = Some(end);
        if !closed {
            for jump in jumps(&f.blocks[b].end) {
                work.push((jump.block, 0));
            }
        }
    }
    live_end
}

/// `regioned`, where the program starts tasks, and none of it is in a region where
/// it does not.
pub fn regioned_if(f: &Function, tasks: bool) -> Regioned {
    if tasks {
        regioned(f)
    } else {
        Regioned {
            of: vec![None; f.types.len()],
            frames: Default::default(),
            idom: Vec::new(),
        }
    }
}

/// For each value of the function, whether its memory is built in the region of a
/// handler's state: it is in a group with a value that a `RegionKeep` keeps.
pub fn regioned(f: &Function) -> Regioned {
    let (mut groups, constant) = grouped(f);
    let n = f.types.len();
    let mut numbers: std::collections::HashMap<usize, u64> = std::collections::HashMap::new();
    let mut at_of: Vec<Option<(usize, usize)>> = vec![None; n];
    for (b, block) in f.blocks.iter().enumerate() {
        for p in &block.params {
            at_of[p.0] = Some((b, 0));
        }
        for (k, i) in block.instructions.iter().enumerate() {
            for r in &i.results {
                at_of[r.0] = Some((b, k + 1));
            }
            if let Op::Constant(Constant::Int(c)) = &i.op {
                numbers.insert(i.results[0].0, *c);
            }
        }
    }
    let mut frames: std::collections::HashMap<u64, Vec<RegionFrame>> = Default::default();
    let mut kept_in: std::collections::HashMap<usize, u64> = std::collections::HashMap::new();
    for i in f.blocks.iter().flat_map(|b| &b.instructions) {
        if let Op::System {
            call: System::RegionKeep,
            args,
        } = &i.op
        {
            let depth = numbers[&args[1].0];
            let (b, k) = at_of[args[0].0].expect("a frame that is made");
            let entry = frames.entry(depth).or_default();
            if !entry.iter().any(|rf| rf.frame == args[0]) {
                let live_end = region_live_end(f, args[0], b, k);
                entry.push(RegionFrame {
                    frame: args[0],
                    def_block: b,
                    def_ins: k,
                    live_end,
                });
            }
            for v in args[2..]
                .iter()
                .filter(|v| f.types[v.0] == Type::Address && !constant[v.0])
            {
                let g = groups.find(v.0);
                let now = kept_in.entry(g).or_insert(depth);
                *now = (*now).min(depth);
            }
        }
    }
    let of = (0..n)
        .map(|v| {
            (f.types[v] == Type::Address && !constant[v])
                .then(|| kept_in.get(&groups.find(v)).copied())
                .flatten()
        })
        .collect();
    let mut idom = vec![usize::MAX; f.blocks.len()];
    for (b, children) in dominated(f).iter().enumerate() {
        for &c in children {
            idom[c] = b;
        }
    }
    Regioned { of, frames, idom }
}

/// For each arena the function opens, the values that are made between its
/// opening and its closing: those of the instructions that can be reached from
/// the opening without passing the closing that takes its token, and the
/// parameters of the blocks entered on the way.
fn arenas(f: &Function) -> Vec<Vec<bool>> {
    let mut found = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        for (k, i) in block.instructions.iter().enumerate() {
            if !matches!(
                i.op,
                Op::System {
                    call: System::ArenaOpen,
                    ..
                }
            ) {
                continue;
            }
            let token = i.results[0];
            let mut inside = vec![false; f.types.len()];
            let mut entered = vec![false; f.blocks.len()];
            let mut work = vec![(b, k + 1)];
            while let Some((b, from)) = work.pop() {
                if from == 0 {
                    if entered[b] {
                        continue;
                    }
                    entered[b] = true;
                    for p in &f.blocks[b].params {
                        inside[p.0] = true;
                    }
                }
                let mut closed = false;
                for i in &f.blocks[b].instructions[from..] {
                    if matches!(&i.op, Op::System { call: System::ArenaClose, args } if args[0] == token)
                    {
                        closed = true;
                        break;
                    }
                    for r in &i.results {
                        inside[r.0] = true;
                    }
                }
                if !closed {
                    for jump in jumps(&f.blocks[b].end) {
                        work.push((jump.block, 0));
                    }
                }
            }
            found.push(inside);
        }
    }
    found
}

/// The groups of the function's values, and which values are constants.
fn grouped(f: &Function) -> (Groups, Vec<bool>) {
    let (groups, constant, _) = grouped_with(f, None);
    (groups, constant)
}

/// The groups of the function's values, which values are constants, and which
/// groups have an address or 64-bit word stored into them.
fn grouped_with(f: &Function, summaries: Option<&CallSummaries>) -> (Groups, Vec<bool>, Vec<bool>) {
    let mut groups = Groups::new(f.types.len());
    let holds = |v: &Value| f.types[v.0] == Type::Address || f.types[v.0] == Type::Int(Bits::B64);
    let mut constant = vec![false; f.types.len()];
    for i in f.blocks.iter().flat_map(|b| &b.instructions) {
        if let Op::Constant(Constant::Int(_) | Constant::Null | Constant::Data(_)) = i.op {
            constant[i.results[0].0] = true;
        }
    }
    let mut stored_values: Vec<Value> = Vec::new();
    let mut join = |a: Value, b: Value| {
        if !constant[a.0] && !constant[b.0] {
            groups.join(a.0, b.0);
        }
    };
    for block in &f.blocks {
        for i in &block.instructions {
            match &i.op {
                Op::Binary { a, .. } if f.types[i.results[0].0] == Type::Address => {
                    join(i.results[0], *a)
                }
                Op::Choose {
                    then, otherwise, ..
                } if holds(&i.results[0]) => {
                    join(i.results[0], *then);
                    join(i.results[0], *otherwise);
                }
                Op::Load { address, .. } if holds(&i.results[0]) => join(i.results[0], *address),
                Op::Store { address, value, .. } if holds(value) => {
                    join(*value, *address);
                    if !constant[address.0] {
                        stored_values.push(*address);
                    }
                }
                Op::Call { function, args } => {
                    if let Some(s) = summaries {
                        let any_stored =
                            (0..args.len()).any(|a| holds(&args[a]) && s.arg_stored(*function, a));
                        if any_stored {
                            let held: Vec<Value> = (args.iter().chain(&i.results))
                                .filter(|v| holds(v) && !constant[v.0])
                                .copied()
                                .collect();
                            for v in held.iter().skip(1) {
                                join(held[0], *v);
                            }
                            for (a, arg) in args.iter().enumerate() {
                                if s.arg_stored(*function, a) && !constant[arg.0] {
                                    stored_values.push(*arg);
                                }
                            }
                        } else {
                            for (a, arg) in args.iter().enumerate() {
                                if !holds(arg) || constant[arg.0] {
                                    continue;
                                }
                                for (r, res) in i.results.iter().enumerate() {
                                    if holds(res)
                                        && !constant[res.0]
                                        && s.arg_to_result(*function, a, r)
                                    {
                                        join(*arg, *res);
                                    }
                                }
                            }
                            for (r1, res1) in i.results.iter().enumerate() {
                                if !holds(res1) || constant[res1.0] {
                                    continue;
                                }
                                for (r2, res2) in i.results.iter().enumerate().skip(r1 + 1) {
                                    if holds(res2)
                                        && !constant[res2.0]
                                        && s.result_to_result(*function, r1, r2)
                                    {
                                        join(*res1, *res2);
                                    }
                                }
                            }
                        }
                    } else {
                        let held: Vec<Value> = (args.iter().chain(&i.results))
                            .filter(|v| f.types[v.0] == Type::Address && !constant[v.0])
                            .copied()
                            .collect();
                        // The first is the one the others are put with, so a
                        // constant is left out: it joins nothing.
                        for v in held.iter().skip(1) {
                            join(held[0], *v);
                        }
                    }
                }
                Op::System {
                    call: System::OwnedFreeze,
                    args,
                } => {
                    join(i.results[0], args[0]);
                }
                Op::System {
                    call: System::RegionKeep | System::TaskMove | System::RegionMove,
                    args,
                } => {
                    for arg in args {
                        if holds(arg) && !constant[arg.0] {
                            stored_values.push(*arg);
                        }
                    }
                }
                _ => {}
            }
        }
        for jump in jumps(&block.end) {
            for (arg, param) in jump.args.iter().zip(&f.blocks[jump.block].params) {
                if holds(param) {
                    join(*arg, *param);
                }
            }
        }
    }
    let mut stored_groups = vec![false; f.types.len()];
    for v in stored_values {
        stored_groups[groups.find(v.0)] = true;
    }
    (groups, constant, stored_groups)
}

/// The rounds of the function's loops that end by releasing what they took.
pub struct Rounds {
    /// For each block, for each jump it ends with, whether the jump goes back
    /// to the start of a round that hands nothing on, so that what the round
    /// took from the stack for temporaries is released by it.
    pub release: Vec<Vec<bool>>,
    /// For each block, for each jump it ends with, the header of the outermost
    /// releasing loop that the jump exits, so its scratch temporaries are
    /// released immediately on loop exit (`break` or normal termination).
    pub exit_release: Vec<Vec<Option<usize>>>,
    /// For each block, whether a jump of it enters a loop of those.
    pub enter: Vec<bool>,
}

/// Which loops of the function hand nothing they take from the stack for
/// temporaries on to their next round, and where those rounds end, using
/// interprocedural `summaries` for precise call aliasing.
pub fn rounds_with(
    f: &Function,
    takes: &dyn Fn(&Instruction) -> bool,
    summaries: Option<&CallSummaries>,
) -> Rounds {
    let n = f.blocks.len();
    let mut rounds = Rounds {
        release: f
            .blocks
            .iter()
            .map(|b| vec![false; jumps(&b.end).len()])
            .collect(),
        exit_release: f
            .blocks
            .iter()
            .map(|b| vec![None; jumps(&b.end).len()])
            .collect(),
        enter: vec![false; n],
    };
    let (loops, parent) = natural_loops(f);
    if loops.is_empty() {
        return rounds;
    }
    let dominates = |h: usize, mut b: usize| -> bool {
        loop {
            if b == h {
                return true;
            }
            if b == 0 || parent[b] == usize::MAX {
                return false;
            }
            b = parent[b];
        }
    };
    let (mut groups, constant, _) = grouped_with(f, summaries);
    for l in &loops {
        let (_, handed_on) = loop_escape_groups(f, l, &mut groups, &constant);
        let mut any = false;
        let mut takes_one = true;
        for (b, block) in f.blocks.iter().enumerate() {
            if !l.inside[b] {
                continue;
            }
            for i in &block.instructions {
                if takes(i) {
                    any = true;
                    for r in i.results.iter().filter(|r| f.types[r.0] == Type::Address) {
                        if handed_on[groups.find(r.0)] {
                            takes_one = false;
                        }
                    }
                }
            }
        }
        if !any || !takes_one {
            continue;
        }
        for &(b, j) in &l.back_edges {
            rounds.release[b][j] = true;
        }
        for &(pred, _) in &l.entries {
            rounds.enter[pred] = true;
        }
        for &(b, j) in &l.exit_edges {
            match rounds.exit_release[b][j] {
                None => rounds.exit_release[b][j] = Some(l.header),
                Some(prev_h) if dominates(l.header, prev_h) => {
                    rounds.exit_release[b][j] = Some(l.header);
                }
                _ => {}
            }
        }
    }
    rounds
}

/// A ping-pong ring of `slots` (2 or 3) generation stacks for overwritten
/// loop-carried `mut` allocations of a natural loop `header`.
pub struct CarryRing {
    pub header: usize,
    pub inside: Vec<bool>,
    pub back_edges: Vec<(usize, usize)>,
    /// Number of generation slots in the ring (2 for direct overwrite, 3 for
    /// 1-step shift register `prev = cur; cur = fresh`).
    pub slots: usize,
    /// Indices in `header.params` of all depth-1 roots and depth-2 shifted
    /// parameters whose change triggers ring rotation.
    pub roots: Vec<usize>,
    /// For each back-edge (parallel to `back_edges`), whether every depth-1
    /// root is statically guaranteed freshly allocated and every depth-2
    /// shifted parameter is statically guaranteed shifted (no runtime check).
    pub unconditional_back: Vec<bool>,
    /// Whether any value in this ring's groups escapes the loop (used in a
    /// block outside `inside` or returned from the function).
    pub escapes_loop: bool,
    /// Whether any value in this ring's groups escapes the function (returned,
    /// kept in a region, or crosses an explicit `with arena()`) or escapes an
    /// enclosing loop, so on exit the ring's stacks move into `results` rather
    /// than `temporaries`.
    pub escapes_function: bool,
    /// For each value in the function, whether allocations producing it inside
    /// this loop belong to this carry ring.
    pub owns: Vec<bool>,
}

/// How a back-edge argument for a loop header parameter was produced.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BackKind {
    Fresh,
    Same(usize),
    FreshOrSame(usize),
    ShiftedOrSame { from: usize, self_idx: usize },
    Unknown,
}

fn combine_back_kind(a: BackKind, b: BackKind, self_idx: usize) -> BackKind {
    if a == b {
        return a;
    }
    match (a, b) {
        (BackKind::Unknown, _) | (_, BackKind::Unknown) => BackKind::Unknown,
        (BackKind::Fresh, BackKind::Same(i)) | (BackKind::Same(i), BackKind::Fresh)
            if i == self_idx =>
        {
            BackKind::FreshOrSame(i)
        }
        (BackKind::Fresh, BackKind::FreshOrSame(i))
        | (BackKind::FreshOrSame(i), BackKind::Fresh)
            if i == self_idx =>
        {
            BackKind::FreshOrSame(i)
        }
        (BackKind::Same(i), BackKind::FreshOrSame(j))
        | (BackKind::FreshOrSame(j), BackKind::Same(i))
            if i == j && i == self_idx =>
        {
            BackKind::FreshOrSame(i)
        }
        (BackKind::Same(k), BackKind::Same(i)) | (BackKind::Same(i), BackKind::Same(k))
            if i == self_idx && k != self_idx =>
        {
            BackKind::ShiftedOrSame { from: k, self_idx }
        }
        (
            BackKind::Same(x),
            BackKind::ShiftedOrSame {
                from,
                self_idx: s_idx,
            },
        )
        | (
            BackKind::ShiftedOrSame {
                from,
                self_idx: s_idx,
            },
            BackKind::Same(x),
        ) if s_idx == self_idx && (x == from || x == self_idx) => {
            BackKind::ShiftedOrSame { from, self_idx }
        }
        _ => BackKind::Unknown,
    }
}

/// Identifies all natural loops and overwritten loop-carried equivalence groups
/// in `f` that can safely use ping-pong generation rings (`CarryRing`).
pub fn carry_rings(
    f: &Function,
    forced: bool,
    regions: bool,
    regioned: &Regioned,
    summaries: &CallSummaries,
    allocates_fn: &dyn Fn(usize) -> bool,
) -> Vec<CarryRing> {
    if forced || f.name == "<gpu_init>" || f.blocks.is_empty() {
        return Vec::new();
    }
    let has_suspend_or_unwind = f.blocks.iter().flat_map(|b| &b.instructions).any(|i| {
        matches!(
            i.op,
            Op::System {
                call: System::Suspend | System::Unwinding,
                ..
            }
        )
    });
    if has_suspend_or_unwind {
        return Vec::new();
    }
    let (loops, _) = natural_loops(f);
    if loops.is_empty() {
        return Vec::new();
    }
    let n = f.types.len();
    let (mut groups, constant, _) = grouped_with(f, Some(summaries));
    let holds = |v: usize| f.types[v] == Type::Address || f.types[v] == Type::Int(Bits::B64);

    // Groups that escape the function (returned, kept in a region, or crossing
    // an explicit `with arena()`).
    let mut fn_escapes = vec![false; n];
    for block in &f.blocks {
        if let End::Return(values) = &block.end {
            for v in values.iter().filter(|v| f.types[v.0] == Type::Address) {
                fn_escapes[groups.find(v.0)] = true;
            }
        }
    }
    if regions {
        for i in f.blocks.iter().flat_map(|b| &b.instructions) {
            if let Op::System {
                call: System::RegionKeep,
                args,
            } = &i.op
            {
                for v in args[2..].iter().filter(|v| f.types[v.0] == Type::Address) {
                    fn_escapes[groups.find(v.0)] = true;
                }
            }
        }
    }
    for inside in arenas(f) {
        let mut within = vec![false; n];
        let mut outside = vec![false; n];
        for v in (0..n).filter(|v| holds(*v) && !constant[*v]) {
            let g = groups.find(v);
            if inside[v] {
                within[g] = true;
            } else {
                outside[g] = true;
            }
        }
        for g in 0..n {
            if within[g] && outside[g] {
                fn_escapes[g] = true;
            }
        }
    }

    // Groups containing an `OwnedAlloc` (e.g. a `List`) or kept in a task region
    // are never ping-ponged.
    let mut forbidden_group = vec![false; n];
    for v in 0..n {
        if regioned.kept(Value(v)) {
            forbidden_group[groups.find(v)] = true;
        }
    }
    for i in f.blocks.iter().flat_map(|b| &b.instructions) {
        if let Op::System {
            call: System::OwnedAlloc,
            ..
        } = i.op
        {
            forbidden_group[groups.find(i.results[0].0)] = true;
        }
    }

    // Build definition lookup for backward classification of back-edge args.
    #[derive(Clone, Copy)]
    enum Def {
        Param(usize, usize),       // (block, param_idx)
        Inst(usize, usize, usize), // (block, inst_idx, res_idx)
    }
    let mut def_of: Vec<Option<Def>> = vec![None; n];
    for (b, block) in f.blocks.iter().enumerate() {
        for (pi, p) in block.params.iter().enumerate() {
            def_of[p.0] = Some(Def::Param(b, pi));
        }
        for (ii, inst) in block.instructions.iter().enumerate() {
            for (ri, r) in inst.results.iter().enumerate() {
                def_of[r.0] = Some(Def::Inst(b, ii, ri));
            }
        }
    }

    // Precompute incoming edges per block for merge-block tracing.
    let mut incoming: Vec<Vec<(usize, usize)>> = vec![Vec::new(); f.blocks.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        for (j, jump) in jumps(&block.end).iter().enumerate() {
            incoming[jump.block].push((b, j));
        }
    }

    struct ClassifyCtx<'a> {
        f: &'a Function,
        def_of: &'a [Option<Def>],
        incoming: &'a [Vec<(usize, usize)>],
        summaries: &'a CallSummaries,
    }

    fn classify_arg(
        ctx: &ClassifyCtx<'_>,
        v: Value,
        self_idx: usize,
        l: &NaturalLoop,
        visiting: &mut Vec<usize>,
    ) -> BackKind {
        if visiting.contains(&v.0) {
            return BackKind::Unknown;
        }
        let Some(def) = ctx.def_of[v.0] else {
            return BackKind::Unknown;
        };
        match def {
            Def::Param(b, pi) => {
                if b == l.header {
                    return BackKind::Same(pi);
                }
                if !l.inside[b] {
                    return BackKind::Unknown;
                }
                visiting.push(v.0);
                let mut acc: Option<BackKind> = None;
                for &(pred, j) in &ctx.incoming[b] {
                    if !l.inside[pred] {
                        acc = Some(BackKind::Unknown);
                        break;
                    }
                    let jump = &jumps(&ctx.f.blocks[pred].end)[j];
                    let k = classify_arg(ctx, jump.args[pi], self_idx, l, visiting);
                    acc = Some(match acc {
                        None => k,
                        Some(prev) => combine_back_kind(prev, k, self_idx),
                    });
                    if acc == Some(BackKind::Unknown) {
                        break;
                    }
                }
                visiting.pop();
                acc.unwrap_or(BackKind::Unknown)
            }
            Def::Inst(b, ii, ri) => {
                let inst = &ctx.f.blocks[b].instructions[ii];
                match &inst.op {
                    Op::Constant(Constant::Data(_) | Constant::Null) => BackKind::Fresh,
                    Op::System {
                        call: System::Allocate | System::OwnedFreeze,
                        ..
                    } if l.inside[b] => BackKind::Fresh,
                    Op::Call { function, .. }
                        if l.inside[b] && ctx.summaries.result_is_fresh(*function, ri) =>
                    {
                        BackKind::Fresh
                    }
                    Op::Binary { a, .. } if l.inside[b] && ctx.f.types[v.0] == Type::Address => {
                        visiting.push(v.0);
                        let k = classify_arg(ctx, *a, self_idx, l, visiting);
                        visiting.pop();
                        k
                    }
                    Op::Choose {
                        then, otherwise, ..
                    } if l.inside[b] => {
                        visiting.push(v.0);
                        let kt = classify_arg(ctx, *then, self_idx, l, visiting);
                        let ko = classify_arg(ctx, *otherwise, self_idx, l, visiting);
                        visiting.pop();
                        combine_back_kind(kt, ko, self_idx)
                    }
                    _ => BackKind::Unknown,
                }
            }
        }
    }

    let classify_ctx = ClassifyCtx {
        f,
        def_of: &def_of,
        incoming: &incoming,
        summaries,
    };

    let loop_escapes: Vec<Vec<bool>> = loops
        .iter()
        .map(|ol| loop_escape_groups(f, ol, &mut groups, &constant).1)
        .collect();

    let mut result_rings: Vec<CarryRing> = Vec::new();
    let mut claimed_value = vec![false; n];

    for (li, l) in loops.iter().enumerate() {
        if l.entries.is_empty() || l.back_edges.is_empty() {
            continue;
        }
        let mut made = vec![false; n];
        for (b, block) in f.blocks.iter().enumerate() {
            if !l.inside[b] {
                continue;
            }
            if b != l.header {
                for p in &block.params {
                    made[p.0] = true;
                }
            }
            for i in &block.instructions {
                for r in &i.results {
                    made[r.0] = true;
                }
            }
        }

        // Exclude any group that receives a store into memory NOT made in `l`
        // (e.g. storing into an outer mutable container) OR stores a non-constant
        // `Type::Address` pointer into memory (which can chain allocations across
        // iterations, as in recursive linked structures).
        let mut loop_forbidden = forbidden_group.clone();
        for (b, block) in f.blocks.iter().enumerate() {
            if !l.inside[b] {
                continue;
            }
            for i in &block.instructions {
                match &i.op {
                    Op::Store { address, value, .. }
                        if !constant[address.0]
                            && ((holds(value.0) && !made[address.0])
                                || (f.types[value.0] == Type::Address && !constant[value.0])) =>
                    {
                        loop_forbidden[groups.find(address.0)] = true;
                        if !constant[value.0] {
                            loop_forbidden[groups.find(value.0)] = true;
                        }
                    }
                    Op::Call { function, args } => {
                        for (a, arg) in args.iter().enumerate() {
                            if summaries.arg_stored(*function, a)
                                && !made[arg.0]
                                && !constant[arg.0]
                            {
                                loop_forbidden[groups.find(arg.0)] = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // Exclude any group that has a non-constant `Int(B64)` header parameter
        // (e.g. an enum payload such as `Option[str]`), since `CarryRing` only
        // tracks `Type::Address` header parameters.
        for p in &f.blocks[l.header].params {
            if f.types[p.0] == Type::Int(Bits::B64) && !constant[p.0] {
                loop_forbidden[groups.find(p.0)] = true;
            }
        }

        // Collect `header.params` of type `Address` grouped by equivalence class.
        let mut params_by_group: std::collections::BTreeMap<usize, Vec<usize>> =
            std::collections::BTreeMap::new();
        for (pi, p) in f.blocks[l.header].params.iter().enumerate() {
            if f.types[p.0] == Type::Address && !constant[p.0] {
                let g = groups.find(p.0);
                if !loop_forbidden[g] {
                    params_by_group.entry(g).or_default().push(pi);
                }
            }
        }
        if params_by_group.is_empty() {
            continue;
        }

        // Find which groups actually allocate inside `l`.
        let mut allocates_in_loop = vec![false; n];
        for (b, block) in f.blocks.iter().enumerate() {
            if !l.inside[b] {
                continue;
            }
            for i in &block.instructions {
                let is_alloc = match &i.op {
                    Op::System {
                        call: System::Allocate | System::OwnedFreeze,
                        ..
                    } => true,
                    Op::Call { function, .. } => allocates_fn(*function),
                    _ => false,
                };
                if is_alloc {
                    for r in i.results.iter().filter(|r| f.types[r.0] == Type::Address) {
                        if !claimed_value[r.0] {
                            allocates_in_loop[groups.find(r.0)] = true;
                        }
                    }
                }
            }
        }

        // Evaluate each candidate group.
        struct EligibleGroup {
            group: usize,
            slots: usize,
            roots: Vec<usize>,
            unconditional_back: Vec<bool>,
        }
        let mut eligible: Vec<EligibleGroup> = Vec::new();
        for (g, param_indices) in params_by_group {
            if !allocates_in_loop[g] {
                continue;
            }
            // Classify each param across all back-edges.
            let mut per_param: Vec<Vec<BackKind>> = Vec::with_capacity(param_indices.len());
            let mut ok = true;
            for &pi in &param_indices {
                let mut kinds = Vec::with_capacity(l.back_edges.len());
                for &(b, j) in &l.back_edges {
                    let jump = &jumps(&f.blocks[b].end)[j];
                    let mut visiting = Vec::new();
                    let k = classify_arg(&classify_ctx, jump.args[pi], pi, l, &mut visiting);
                    if k == BackKind::Unknown {
                        ok = false;
                        break;
                    }
                    kinds.push(k);
                }
                if !ok {
                    break;
                }
                per_param.push(kinds);
            }
            if !ok {
                continue;
            }

            // Identify depth-1 roots (Fresh or FreshOrSame(pi) on at least one
            // back-edge, and only Fresh / Same(pi) / FreshOrSame(pi) on all).
            let mut roots: Vec<usize> = Vec::new();
            let mut is_root = vec![false; param_indices.len()];
            for (idx, &pi) in param_indices.iter().enumerate() {
                let all_root_like = per_param[idx].iter().all(|k| {
                    *k == BackKind::Fresh
                        || matches!(k, BackKind::Same(x) | BackKind::FreshOrSame(x) if *x == pi)
                });
                let any_fresh = per_param[idx]
                    .iter()
                    .any(|k| matches!(k, BackKind::Fresh | BackKind::FreshOrSame(_)));
                if all_root_like && any_fresh {
                    is_root[idx] = true;
                    roots.push(pi);
                }
            }
            if roots.is_empty() {
                continue;
            }
            // Every non-root param in the group must be a clean depth-2 shift
            // from one of `roots` (Same(pi), Same(root), or ShiftedOrSame).
            let mut max_depth = 1usize;
            for (idx, &pi) in param_indices.iter().enumerate() {
                if is_root[idx] {
                    continue;
                }
                let mut shifted_from: Option<usize> = None;
                let mut valid_shift = true;
                for &k in &per_param[idx] {
                    match k {
                        BackKind::Same(x) if x == pi => {}
                        BackKind::Same(from) if roots.contains(&from) => {
                            if shifted_from.is_some_and(|prev| prev != from) {
                                valid_shift = false;
                                break;
                            }
                            shifted_from = Some(from);
                        }
                        BackKind::ShiftedOrSame { from, self_idx }
                            if self_idx == pi && roots.contains(&from) =>
                        {
                            if shifted_from.is_some_and(|prev| prev != from) {
                                valid_shift = false;
                                break;
                            }
                            shifted_from = Some(from);
                        }
                        _ => {
                            valid_shift = false;
                            break;
                        }
                    }
                }
                if !valid_shift || shifted_from.is_none() {
                    ok = false;
                    break;
                }
                max_depth = 2;
            }
            if !ok {
                continue;
            }
            let unconditional_back: Vec<bool> = (0..l.back_edges.len())
                .map(|bi| {
                    param_indices.iter().enumerate().all(|(idx, &pi)| {
                        if is_root[idx] {
                            per_param[idx][bi] == BackKind::Fresh
                        } else {
                            matches!(per_param[idx][bi], BackKind::Same(from) if from != pi)
                        }
                    })
                })
                .collect();
            eligible.push(EligibleGroup {
                group: g,
                slots: max_depth + 1,
                roots: param_indices,
                unconditional_back,
            });
        }

        if eligible.is_empty() {
            continue;
        }

        // Drop any eligible group that shares a multi-result `Op::Call` with a
        // non-eligible `Type::Address` result (since a call has one `results`
        // stack parameter).
        loop {
            let elig_set: Vec<usize> = eligible.iter().map(|e| e.group).collect();
            let mut drop_group: Option<usize> = None;
            'check_calls: for (b, block) in f.blocks.iter().enumerate() {
                if !l.inside[b] {
                    continue;
                }
                for i in &block.instructions {
                    if let Op::Call { .. } = i.op {
                        let addr_groups: Vec<usize> = i
                            .results
                            .iter()
                            .filter(|r| f.types[r.0] == Type::Address && !constant[r.0])
                            .map(|r| groups.find(r.0))
                            .collect();
                        if addr_groups.len() <= 1 {
                            continue;
                        }
                        let any_in = addr_groups.iter().any(|g| elig_set.contains(g));
                        let all_same = addr_groups.iter().all(|g| *g == addr_groups[0]);
                        if any_in && !all_same {
                            drop_group = addr_groups.into_iter().find(|g| elig_set.contains(g));
                            break 'check_calls;
                        }
                    }
                }
            }
            if let Some(dg) = drop_group {
                eligible.retain(|e| e.group != dg);
            } else {
                break;
            }
        }
        if eligible.is_empty() {
            continue;
        }

        // Check which groups escape `l` (used in a block outside `l` or returned).
        let mut escapes_loop_group = vec![false; n];
        for (b, block) in f.blocks.iter().enumerate() {
            if l.inside[b] {
                if let End::Return(values) = &block.end {
                    for v in values.iter().filter(|v| f.types[v.0] == Type::Address) {
                        escapes_loop_group[groups.find(v.0)] = true;
                    }
                }
                continue;
            }
            for i in &block.instructions {
                for v in i.op.operands() {
                    if holds(v.0) && !constant[v.0] {
                        escapes_loop_group[groups.find(v.0)] = true;
                    }
                }
            }
            for v in block.end.operands() {
                if holds(v.0) && !constant[v.0] {
                    escapes_loop_group[groups.find(v.0)] = true;
                }
            }
        }

        // Merge all unconditional 2-slot groups into one ring; give each
        // remaining group its own ring (up to 6 rings per loop).
        let mut uncond_groups: Vec<EligibleGroup> = Vec::new();
        let mut other_groups: Vec<EligibleGroup> = Vec::new();
        for e in eligible {
            if e.slots == 2 && e.unconditional_back.iter().all(|&u| u) {
                uncond_groups.push(e);
            } else {
                other_groups.push(e);
            }
        }

        let mut buckets: Vec<Vec<EligibleGroup>> = Vec::new();
        if !uncond_groups.is_empty() {
            buckets.push(uncond_groups);
        }
        for e in other_groups {
            if buckets.len() < 6 {
                buckets.push(vec![e]);
            }
        }

        for bucket in buckets {
            let group_ids: Vec<usize> = bucket.iter().map(|e| e.group).collect();
            let slots = bucket.iter().map(|e| e.slots).max().unwrap_or(2);
            let mut roots = Vec::new();
            for e in &bucket {
                roots.extend_from_slice(&e.roots);
            }
            let unconditional_back: Vec<bool> = (0..l.back_edges.len())
                .map(|bi| bucket.iter().all(|e| e.unconditional_back[bi]))
                .collect();
            let escapes_loop = group_ids.iter().any(|&g| escapes_loop_group[g]);
            let escapes_function = group_ids.iter().any(|&g| {
                fn_escapes[g]
                    || loops
                        .iter()
                        .enumerate()
                        .any(|(oi, ol)| oi != li && ol.inside[l.header] && loop_escapes[oi][g])
            });
            let mut owns = vec![false; n];
            for v in 0..n {
                if made[v]
                    && !claimed_value[v]
                    && f.types[v] == Type::Address
                    && !constant[v]
                    && group_ids.contains(&groups.find(v))
                {
                    owns[v] = true;
                    claimed_value[v] = true;
                }
            }
            if !owns.iter().any(|&x| x) {
                continue;
            }
            result_rings.push(CarryRing {
                header: l.header,
                inside: l.inside.clone(),
                back_edges: l.back_edges.clone(),
                slots,
                roots,
                unconditional_back,
                escapes_loop,
                escapes_function,
                owns,
            });
        }
    }

    result_rings
}

/// Groups of values, each by the value that stands for it.
struct Groups(Vec<usize>);

impl Groups {
    fn new(n: usize) -> Groups {
        Groups((0..n).collect())
    }

    fn find(&mut self, mut v: usize) -> usize {
        while self.0[v] != v {
            self.0[v] = self.0[self.0[v]];
            v = self.0[v];
        }
        v
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a] = b;
    }
}
