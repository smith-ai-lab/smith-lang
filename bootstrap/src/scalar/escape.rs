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

/// Per-function slice metadata into the flat tables of [`CallSummaries`].
struct FnMeta {
    np: usize,
    nr: usize,
    a2r_off: usize,
    r2r_off: usize,
    stored_off: usize,
    fresh_off: usize,
}

/// Interprocedural aliasing and mutation summary for every function in a
/// program, so `grouped_with` does not merge read-only arguments with fresh
/// allocations returned by a call.
pub struct CallSummaries {
    meta: Vec<FnMeta>,
    /// Per function: whether it is conservatively forced (e.g. a task poll).
    forced: Vec<bool>,
    /// Flat `[a * nr + r]` per function: whether result `r` can alias or hold
    /// memory reachable from parameter `a`.
    arg_to_result: Vec<bool>,
    /// Flat `[r1 * nr + r2]` per function: whether result `r1` and result `r2`
    /// can alias or share memory.
    result_to_result: Vec<bool>,
    /// Flat `[a]` per function: whether the function (or a callee) stores an
    /// address or 64-bit word into memory reachable from parameter `a`.
    arg_stored: Vec<bool>,
    /// Flat `[a]` per function: whether memory reachable from parameter `a`
    /// had an address or 64-bit word loaded out of it that was subsequently
    /// mutated.
    arg_loaded_mutated: Vec<bool>,
    /// Per function: canonical sorted parameter-index groups (len >= 2) whose
    /// parameters share an equivalence class inside the function and at least
    /// one of which is mutated (`arg_stored`).
    mutated_arg_groups: Vec<Vec<Vec<usize>>>,
    /// Flat `[r]` per function: whether result `r` (when `Type::Address`)
    /// cannot alias any input parameter of the function.
    result_fresh: Vec<bool>,
    /// Flat `[r]` per function: whether result `r` (when `Type::Address`) can
    /// hold memory allocated on the region stack (`Allocate` / `OwnedFreeze` /
    /// allocating callee) by this function or its callees, as opposed to purely
    /// passing through an input parameter or constant.
    result_allocs: Vec<bool>,
}

impl CallSummaries {
    /// Computes interprocedural aliasing and mutation summaries to fixed point.
    pub fn compute(program: &Program, forced: &[bool]) -> CallSummaries {
        let nf = program.functions.len();
        let mut meta = Vec::with_capacity(nf);
        let mut total_a2r = 0usize;
        let mut total_r2r = 0usize;
        let mut total_stored = 0usize;
        let mut total_fresh = 0usize;
        for f in &program.functions {
            let np = f.blocks.first().map_or(0, |b| b.params.len());
            let nr = f.results.len();
            meta.push(FnMeta {
                np,
                nr,
                a2r_off: total_a2r,
                r2r_off: total_r2r,
                stored_off: total_stored,
                fresh_off: total_fresh,
            });
            total_a2r += np * nr;
            total_r2r += nr * nr;
            total_stored += np;
            total_fresh += nr;
        }
        let mut summaries = CallSummaries {
            meta,
            forced: forced.to_vec(),
            arg_to_result: vec![false; total_a2r],
            result_to_result: vec![false; total_r2r],
            arg_stored: vec![false; total_stored],
            arg_loaded_mutated: vec![false; total_stored],
            mutated_arg_groups: vec![Vec::new(); nf],
            result_fresh: vec![false; total_fresh],
            result_allocs: vec![false; total_fresh],
        };
        for (k, &is_forced) in forced.iter().enumerate() {
            if is_forced {
                let m = &summaries.meta[k];
                summaries.arg_to_result[m.a2r_off..m.a2r_off + m.np * m.nr].fill(true);
                summaries.result_to_result[m.r2r_off..m.r2r_off + m.nr * m.nr].fill(true);
                summaries.arg_stored[m.stored_off..m.stored_off + m.np].fill(true);
                summaries.arg_loaded_mutated[m.stored_off..m.stored_off + m.np].fill(true);
                summaries.result_allocs[m.fresh_off..m.fresh_off + m.nr].fill(true);
            }
        }
        // Build CSR reverse call graph (`callee -> callers`) with O(1) heap
        // allocations so fixed-point iterations only re-analyze functions whose
        // callees changed.
        let mut caller_counts = vec![0usize; nf];
        for f in &program.functions {
            for block in &f.blocks {
                for i in &block.instructions {
                    if let Op::Call { function, .. } = i.op
                        && function < nf
                    {
                        caller_counts[function] += 1;
                    }
                }
            }
        }
        let mut caller_offsets = vec![0usize; nf + 1];
        for k in 0..nf {
            caller_offsets[k + 1] = caller_offsets[k] + caller_counts[k];
        }
        let mut caller_list = vec![0usize; caller_offsets[nf]];
        let mut cursor = caller_offsets[..nf].to_vec();
        for (k, f) in program.functions.iter().enumerate() {
            for block in &f.blocks {
                for i in &block.instructions {
                    if let Op::Call { function, .. } = i.op
                        && function < nf
                    {
                        caller_list[cursor[function]] = k;
                        cursor[function] += 1;
                    }
                }
            }
        }

        let holds_ty = |ty: Type| ty == Type::Address || ty == Type::Int(Bits::B64);
        let is_opaque_runtime =
            |f: &Function| f.name.starts_with("<gpu_") || f.name.starts_with("<window_");
        let mut dirty: Vec<bool> = (0..nf)
            .map(|k| {
                !forced[k]
                    && !program.functions[k].blocks.is_empty()
                    && !is_opaque_runtime(&program.functions[k])
            })
            .collect();
        let mut next_dirty = vec![false; nf];
        let mut return_groups: Vec<(usize, usize)> = Vec::new();
        loop {
            let mut any_changed = false;
            next_dirty.fill(false);
            for (k, f) in program.functions.iter().enumerate() {
                if !dirty[k] {
                    continue;
                }
                let mut fn_changed = false;
                let (mut groups, constant, _) = grouped_with(f, Some(&summaries));
                let (mutated, loaded_mutated_group) =
                    mutated_values(f, &mut groups, &constant, &summaries);
                let m_np = summaries.meta[k].np;
                let m_nr = summaries.meta[k].nr;
                let a2r_off = summaries.meta[k].a2r_off;
                let r2r_off = summaries.meta[k].r2r_off;
                let stored_off = summaries.meta[k].stored_off;
                let params = &f.blocks[0].params;
                let mut param_groups: Vec<(usize, usize, bool)> = Vec::new();
                for (a, p) in params.iter().enumerate() {
                    if !holds_ty(f.types[p.0]) {
                        continue;
                    }
                    let ga = groups.find(p.0);
                    if mutated[p.0] && !summaries.arg_stored[stored_off + a] {
                        summaries.arg_stored[stored_off + a] = true;
                        fn_changed = true;
                    }
                    if loaded_mutated_group[ga] && !summaries.arg_loaded_mutated[stored_off + a] {
                        summaries.arg_loaded_mutated[stored_off + a] = true;
                        fn_changed = true;
                    }
                    param_groups.push((ga, a, mutated[p.0]));
                    for block in &f.blocks {
                        if let End::Return(values) = &block.end {
                            for (r, rv) in values.iter().enumerate() {
                                if holds_ty(f.types[rv.0])
                                    && !constant[rv.0]
                                    && groups.find(rv.0) == ga
                                {
                                    let idx = a2r_off + a * m_nr + r;
                                    if !summaries.arg_to_result[idx] {
                                        summaries.arg_to_result[idx] = true;
                                        fn_changed = true;
                                    }
                                }
                            }
                        }
                    }
                }
                if param_groups.len() > 1 {
                    param_groups.sort_unstable();
                    let mut new_groups: Vec<Vec<usize>> = Vec::new();
                    let mut start = 0;
                    while start < param_groups.len() {
                        let g = param_groups[start].0;
                        let mut end = start + 1;
                        while end < param_groups.len() && param_groups[end].0 == g {
                            end += 1;
                        }
                        if end - start > 1 && param_groups[start..end].iter().any(|&(_, _, m)| m) {
                            let grp: Vec<usize> = param_groups[start..end]
                                .iter()
                                .map(|&(_, a, _)| a)
                                .collect();
                            new_groups.push(grp);
                        }
                        start = end;
                    }
                    new_groups.sort_unstable();
                    if new_groups != summaries.mutated_arg_groups[k] {
                        summaries.mutated_arg_groups[k] = new_groups;
                        fn_changed = true;
                    }
                }
                if m_nr > 1 {
                    return_groups.clear();
                    for block in &f.blocks {
                        if let End::Return(values) = &block.end {
                            for (r, rv) in values.iter().enumerate() {
                                if holds_ty(f.types[rv.0]) && !constant[rv.0] {
                                    return_groups.push((groups.find(rv.0), r));
                                }
                            }
                        }
                    }
                    return_groups.sort_unstable();
                    return_groups.dedup();
                    let mut start = 0;
                    while start < return_groups.len() {
                        let g = return_groups[start].0;
                        let mut end = start + 1;
                        while end < return_groups.len() && return_groups[end].0 == g {
                            end += 1;
                        }
                        for i in start..end {
                            let r1 = return_groups[i].1;
                            for &(_, r2) in &return_groups[(i + 1)..end] {
                                let idx1 = r2r_off + r1 * m_nr + r2;
                                if !summaries.result_to_result[idx1] {
                                    summaries.result_to_result[idx1] = true;
                                    summaries.result_to_result[r2r_off + r2 * m_nr + r1] = true;
                                    fn_changed = true;
                                }
                            }
                        }
                        start = end;
                    }
                }
                if m_nr > 0 && f.name != "<gpu_init>" {
                    let fresh_off = summaries.meta[k].fresh_off;
                    let mut alloc_group = vec![false; f.types.len()];
                    let mut any_alloc_in_fn = false;
                    for block in &f.blocks {
                        for i in &block.instructions {
                            match &i.op {
                                Op::System {
                                    call: System::Allocate | System::OwnedFreeze,
                                    ..
                                } => {
                                    alloc_group[groups.find(i.results[0].0)] = true;
                                    any_alloc_in_fn = true;
                                }
                                Op::Call { function, .. } => {
                                    for (ri, r) in i.results.iter().enumerate() {
                                        if holds_ty(f.types[r.0])
                                            && !constant[r.0]
                                            && summaries.result_allocs(*function, ri)
                                        {
                                            alloc_group[groups.find(r.0)] = true;
                                            any_alloc_in_fn = true;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    if any_alloc_in_fn {
                        for block in &f.blocks {
                            if let End::Return(values) = &block.end {
                                for (r, rv) in values.iter().enumerate() {
                                    if holds_ty(f.types[rv.0])
                                        && !constant[rv.0]
                                        && alloc_group[groups.find(rv.0)]
                                        && !summaries.result_allocs[fresh_off + r]
                                    {
                                        summaries.result_allocs[fresh_off + r] = true;
                                        fn_changed = true;
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = m_np;
                if fn_changed {
                    any_changed = true;
                    for &caller in &caller_list[caller_offsets[k]..caller_offsets[k + 1]] {
                        if !forced[caller]
                            && !program.functions[caller].blocks.is_empty()
                            && !is_opaque_runtime(&program.functions[caller])
                        {
                            next_dirty[caller] = true;
                        }
                    }
                }
            }
            if !any_changed {
                break;
            }
            std::mem::swap(&mut dirty, &mut next_dirty);
        }
        for (k, f) in program.functions.iter().enumerate() {
            if forced[k] || f.blocks.is_empty() || is_opaque_runtime(f) {
                continue;
            }
            let m_np = summaries.meta[k].np;
            let m_nr = summaries.meta[k].nr;
            let a2r_off = summaries.meta[k].a2r_off;
            let fresh_off = summaries.meta[k].fresh_off;
            for (r, &ty) in f.results.iter().enumerate() {
                if ty == Type::Address {
                    let aliases_any =
                        (0..m_np).any(|a| summaries.arg_to_result[a2r_off + a * m_nr + r]);
                    summaries.result_fresh[fresh_off + r] = !aliases_any;
                }
            }
        }
        summaries
    }

    pub fn is_forced(&self, function: usize) -> bool {
        self.forced.get(function).copied().unwrap_or(true)
    }

    pub fn mutated_arg_groups(&self, function: usize) -> &[Vec<usize>] {
        self.mutated_arg_groups
            .get(function)
            .map_or(&[], Vec::as_slice)
    }

    pub fn arg_loaded_mutated(&self, function: usize, arg_idx: usize) -> bool {
        let Some(m) = self.meta.get(function) else {
            return true;
        };
        if arg_idx >= m.np {
            return false;
        }
        self.arg_loaded_mutated[m.stored_off + arg_idx]
    }

    pub fn result_is_fresh(&self, function: usize, result_idx: usize) -> bool {
        let Some(m) = self.meta.get(function) else {
            return false;
        };
        if result_idx >= m.nr {
            return false;
        }
        self.result_fresh[m.fresh_off + result_idx]
    }

    pub fn result_allocs(&self, function: usize, result_idx: usize) -> bool {
        let Some(m) = self.meta.get(function) else {
            return true;
        };
        if result_idx >= m.nr {
            return false;
        }
        self.result_allocs[m.fresh_off + result_idx]
    }

    pub fn arg_stored(&self, function: usize, arg_idx: usize) -> bool {
        let Some(m) = self.meta.get(function) else {
            return true;
        };
        if arg_idx >= m.np {
            return true;
        }
        self.arg_stored[m.stored_off + arg_idx]
    }

    pub fn arg_to_result(&self, function: usize, arg_idx: usize, result_idx: usize) -> bool {
        let Some(m) = self.meta.get(function) else {
            return true;
        };
        if arg_idx >= m.np || result_idx >= m.nr {
            return true;
        }
        self.arg_to_result[m.a2r_off + arg_idx * m.nr + result_idx]
    }

    pub fn result_to_result(&self, function: usize, r1: usize, r2: usize) -> bool {
        let Some(m) = self.meta.get(function) else {
            return true;
        };
        if r1 >= m.nr || r2 >= m.nr {
            return true;
        }
        self.result_to_result[m.r2r_off + r1 * m.nr + r2]
    }
}

/// Dominator tree entry/exit timestamps for O(1) dominance queries.
pub struct DomTree {
    tin: Vec<u32>,
    tout: Vec<u32>,
}

impl DomTree {
    fn from_children(tree: &[Vec<usize>]) -> (DomTree, Vec<bool>) {
        let n = tree.len();
        let mut tin = vec![0u32; n];
        let mut tout = vec![0u32; n];
        let mut reached = vec![false; n];
        let mut timer = 0u32;
        if n > 0 {
            let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
            reached[0] = true;
            timer += 1;
            tin[0] = timer;
            while let Some((b, idx)) = stack.last_mut() {
                let b = *b;
                if *idx < tree[b].len() {
                    let c = tree[b][*idx];
                    *idx += 1;
                    reached[c] = true;
                    timer += 1;
                    tin[c] = timer;
                    stack.push((c, 0));
                } else {
                    tout[b] = timer;
                    stack.pop();
                }
            }
        }
        (DomTree { tin, tout }, reached)
    }

    #[inline]
    pub fn dominates(&self, h: usize, b: usize) -> bool {
        self.tin[h] != 0 && self.tin[h] <= self.tin[b] && self.tout[b] <= self.tout[h]
    }
}

/// A natural loop in a function, identified by its dominating header block.
pub struct NaturalLoop {
    pub header: usize,
    pub blocks: Vec<usize>,
    pub back_edges: Vec<(usize, usize)>,
    pub exit_edges: Vec<(usize, usize)>,
    pub entries: Vec<(usize, usize)>,
}

/// Finds all natural loops of `f` in O(B + sum |loop.blocks|) time along with
/// an O(1) dominance query table.
pub fn natural_loops(f: &Function) -> (Vec<NaturalLoop>, DomTree) {
    let n = f.blocks.len();
    let tree = dominated(f);
    let (dom, reached) = DomTree::from_children(&tree);
    let mut header_slot = vec![usize::MAX; n];
    let mut headers: Vec<usize> = Vec::new();
    let mut back_by_header: Vec<Vec<(usize, usize)>> = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        if !reached[b] {
            continue;
        }
        for (j, jump) in jumps(&block.end).iter().enumerate() {
            if reached[jump.block] && dom.dominates(jump.block, b) {
                let slot = if header_slot[jump.block] == usize::MAX {
                    let s = headers.len();
                    header_slot[jump.block] = s;
                    headers.push(jump.block);
                    back_by_header.push(Vec::new());
                    s
                } else {
                    header_slot[jump.block]
                };
                back_by_header[slot].push((b, j));
            }
        }
    }
    if headers.is_empty() {
        return (Vec::new(), dom);
    }
    let mut before: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    for (b, block) in f.blocks.iter().enumerate() {
        if reached[b] {
            for (j, jump) in jumps(&block.end).iter().enumerate() {
                before[jump.block].push((b, j));
            }
        }
    }
    let mut mark = vec![0u32; n];
    let mut stamp = 0u32;
    let mut stack: Vec<usize> = Vec::new();
    let mut loops = Vec::with_capacity(headers.len());
    for (header, back_edges) in headers.into_iter().zip(back_by_header) {
        stamp += 1;
        mark[header] = stamp;
        let mut blocks = vec![header];
        stack.clear();
        for &(b, _) in &back_edges {
            if mark[b] != stamp {
                mark[b] = stamp;
                blocks.push(b);
                stack.push(b);
            }
        }
        while let Some(b) = stack.pop() {
            for &(p, _) in &before[b] {
                if mark[p] != stamp {
                    mark[p] = stamp;
                    blocks.push(p);
                    stack.push(p);
                }
            }
        }
        let mut exit_edges = Vec::new();
        for &b in &blocks {
            for (j, jump) in jumps(&f.blocks[b].end).iter().enumerate() {
                if mark[jump.block] != stamp {
                    exit_edges.push((b, j));
                }
            }
        }
        let mut entries = Vec::new();
        for &(p, j) in &before[header] {
            if mark[p] != stamp {
                entries.push((p, j));
            }
        }
        loops.push(NaturalLoop {
            header,
            blocks,
            back_edges,
            exit_edges,
            entries,
        });
    }
    (loops, dom)
}

/// Reusable O(|loop body|) oracle for checking whether an equivalence group
/// escapes a natural loop's iteration (has a value defined outside the loop or
/// in `header.params`, or has an operand use in a block outside the loop).
struct LoopEscapeOracle {
    total_defs: Vec<u32>,
    total_uses: Vec<u32>,
    in_defs: Vec<u32>,
    in_uses: Vec<u32>,
    touched: Vec<usize>,
    made_stamp: Vec<u32>,
    stamp: u32,
}

impl LoopEscapeOracle {
    fn new(f: &Function, groups: &mut Groups, constant: &[bool]) -> LoopEscapeOracle {
        let n = f.types.len();
        let holds = |v: usize| f.types[v] == Type::Address || f.types[v] == Type::Int(Bits::B64);
        let mut total_defs = vec![0u32; n];
        for v in 0..n {
            if holds(v) && !constant[v] {
                total_defs[groups.find(v)] += 1;
            }
        }
        let mut total_uses = vec![0u32; n];
        for block in &f.blocks {
            for i in &block.instructions {
                for v in i.op.operands() {
                    if holds(v.0) && !constant[v.0] {
                        total_uses[groups.find(v.0)] += 1;
                    }
                }
            }
            for v in block.end.operands() {
                if holds(v.0) && !constant[v.0] {
                    total_uses[groups.find(v.0)] += 1;
                }
            }
        }
        LoopEscapeOracle {
            total_defs,
            total_uses,
            in_defs: vec![0u32; n],
            in_uses: vec![0u32; n],
            touched: Vec::new(),
            made_stamp: vec![0u32; n],
            stamp: 0,
        }
    }

    fn analyze_loop(
        &mut self,
        f: &Function,
        l: &NaturalLoop,
        groups: &mut Groups,
        constant: &[bool],
    ) {
        for g in self.touched.drain(..) {
            self.in_defs[g] = 0;
            self.in_uses[g] = 0;
        }
        self.stamp += 1;
        let stamp = self.stamp;
        let holds = |v: usize| f.types[v] == Type::Address || f.types[v] == Type::Int(Bits::B64);
        for &b in &l.blocks {
            let block = &f.blocks[b];
            if b != l.header {
                for p in &block.params {
                    self.made_stamp[p.0] = stamp;
                    if holds(p.0) && !constant[p.0] {
                        let g = groups.find(p.0);
                        if self.in_defs[g] == 0 && self.in_uses[g] == 0 {
                            self.touched.push(g);
                        }
                        self.in_defs[g] += 1;
                    }
                }
            }
            for i in &block.instructions {
                for r in &i.results {
                    self.made_stamp[r.0] = stamp;
                    if holds(r.0) && !constant[r.0] {
                        let g = groups.find(r.0);
                        if self.in_defs[g] == 0 && self.in_uses[g] == 0 {
                            self.touched.push(g);
                        }
                        self.in_defs[g] += 1;
                    }
                }
                for v in i.op.operands() {
                    if holds(v.0) && !constant[v.0] {
                        let g = groups.find(v.0);
                        if self.in_defs[g] == 0 && self.in_uses[g] == 0 {
                            self.touched.push(g);
                        }
                        self.in_uses[g] += 1;
                    }
                }
            }
            for v in block.end.operands() {
                if holds(v.0) && !constant[v.0] {
                    let g = groups.find(v.0);
                    if self.in_defs[g] == 0 && self.in_uses[g] == 0 {
                        self.touched.push(g);
                    }
                    self.in_uses[g] += 1;
                }
            }
        }
    }

    #[inline]
    fn escapes_iter(&self, g: usize) -> bool {
        self.in_defs[g] < self.total_defs[g] || self.in_uses[g] < self.total_uses[g]
    }

    #[inline]
    fn used_outside(&self, g: usize) -> bool {
        self.in_uses[g] < self.total_uses[g]
    }

    #[inline]
    fn is_made(&self, v: usize) -> bool {
        self.made_stamp[v] == self.stamp
    }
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
        if !loops.is_empty() {
            let mut oracle = LoopEscapeOracle::new(f, &mut groups, &constant);
            for l in &loops {
                oracle.analyze_loop(f, l, &mut groups, &constant);
                let mut has_local_alloc = false;
                for &b in &l.blocks {
                    for i in &f.blocks[b].instructions {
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
                                !back[g] && !oracle.escapes_iter(g)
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
                    for &g in &oracle.touched {
                        if oracle.in_defs[g] > 0 && oracle.escapes_iter(g) {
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
/// `RegionFree` or `RegionMove` of `frame` (or any value aliased with `frame`,
/// such as the original `RegionNew` when `frame` was reloaded from a closure
/// frame). Any block reachable on a path that has already closed `frame`
/// without re-entering `def_block` is marked not live.
fn region_live_end(
    f: &Function,
    frame: Value,
    def_block: usize,
    def_ins: usize,
    group_of: &[usize],
) -> Vec<Option<usize>> {
    let frame_group = group_of[frame.0];
    let mut live_end: Vec<Option<usize>> = vec![None; f.blocks.len()];
    let mut work = vec![(def_block, def_ins)];
    let mut dead_work: Vec<usize> = Vec::new();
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
                } if group_of[args[0].0] == frame_group
            ) {
                end = from + idx;
                closed = true;
                break;
            }
        }
        live_end[b] = Some(end);
        if closed {
            for jump in jumps(&f.blocks[b].end) {
                if jump.block != def_block {
                    dead_work.push(jump.block);
                }
            }
        } else {
            for jump in jumps(&f.blocks[b].end) {
                work.push((jump.block, 0));
            }
        }
    }
    let mut dead_entry = vec![false; f.blocks.len()];
    while let Some(b) = dead_work.pop() {
        if dead_entry[b] || b == def_block {
            continue;
        }
        dead_entry[b] = true;
        live_end[b] = None;
        for jump in jumps(&f.blocks[b].end) {
            dead_work.push(jump.block);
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
    let group_of: Vec<usize> = (0..n).map(|v| groups.find(v)).collect();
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
                let live_end = region_live_end(f, args[0], b, k, &group_of);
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
    arenas_with_open_blocks(f)
        .into_iter()
        .map(|(_, inside)| inside)
        .collect()
}

/// Like [`arenas`], also returning the block index where each `ArenaOpen` lives.
fn arenas_with_open_blocks(f: &Function) -> Vec<(usize, Vec<bool>)> {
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
            found.push((b, inside));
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
    let mut frame_base: Vec<Option<usize>> = vec![None; f.types.len()];
    let mut frame_bytes: Vec<u64> = vec![0; f.types.len()];
    let mut frame_loaded = vec![false; f.types.len()];
    let mut frame_addr_escapes = vec![false; f.types.len()];
    loop {
        let mut changed = false;
        for block in &f.blocks {
            for i in &block.instructions {
                match &i.op {
                    Op::Frame { bytes } => {
                        if frame_base[i.results[0].0] != Some(i.results[0].0) {
                            frame_base[i.results[0].0] = Some(i.results[0].0);
                            frame_bytes[i.results[0].0] = *bytes;
                            changed = true;
                        }
                    }
                    Op::Binary { a, .. } if f.types[i.results[0].0] == Type::Address => {
                        if let Some(fb) = frame_base[a.0]
                            && frame_base[i.results[0].0] != Some(fb)
                        {
                            frame_base[i.results[0].0] = Some(fb);
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            break;
        }
    }
    for block in &f.blocks {
        for i in &block.instructions {
            match &i.op {
                Op::Load { address, .. } => {
                    if let Some(fb) = frame_base[address.0] {
                        frame_loaded[fb] = true;
                    }
                }
                Op::Store { value, .. } => {
                    if let Some(fb) = frame_base[value.0] {
                        frame_addr_escapes[fb] = true;
                    }
                }
                Op::Choose {
                    then, otherwise, ..
                } => {
                    if let Some(fb) = frame_base[then.0] {
                        frame_addr_escapes[fb] = true;
                    }
                    if let Some(fb) = frame_base[otherwise.0] {
                        frame_addr_escapes[fb] = true;
                    }
                }
                Op::Call { function, args } => {
                    for (a, arg) in args.iter().enumerate() {
                        if let Some(fb) = frame_base[arg.0] {
                            let escapes_call = match summaries {
                                None => true,
                                Some(s) => {
                                    s.is_forced(*function)
                                        || s.arg_stored(*function, a)
                                        || s.mutated_arg_groups(*function)
                                            .iter()
                                            .any(|grp| grp.contains(&a))
                                        || (0..i.results.len())
                                            .any(|r| s.arg_to_result(*function, a, r))
                                }
                            };
                            if escapes_call {
                                frame_addr_escapes[fb] = true;
                            }
                        }
                    }
                }
                Op::System { args, .. } => {
                    for arg in args {
                        if let Some(fb) = frame_base[arg.0] {
                            frame_addr_escapes[fb] = true;
                        }
                    }
                }
                _ => {}
            }
        }
        for v in block.end.operands() {
            if let Some(fb) = frame_base[v.0] {
                frame_addr_escapes[fb] = true;
            }
        }
    }
    let is_write_only_frame =
        |v: Value| frame_base[v.0].is_some_and(|fb| !frame_loaded[fb] && !frame_addr_escapes[fb]);
    // A non-escaping `Op::Frame` larger than 8 bytes is a typed aggregate
    // scratch buffer (e.g. dynamic array indexing `[N]Struct`), never an 8-byte
    // `Address <-> Int(B64)` bitcast slot. Keep its `Int(B64)` accesses in a
    // separate per-frame group from its `Address` accesses so scalar fields of
    // a struct do not merge with heap-pointer fields.
    let typed_local_frame =
        |v: Value| frame_base[v.0].filter(|&fb| !frame_addr_escapes[fb] && frame_bytes[fb] > 8);
    let mut frame_b64_rep: Vec<Option<Value>> = vec![None; f.types.len()];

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
                Op::Load { address, .. } if holds(&i.results[0]) => {
                    if f.types[i.results[0].0] == Type::Int(Bits::B64)
                        && let Some(fb) = typed_local_frame(*address)
                    {
                        if let Some(rep) = frame_b64_rep[fb] {
                            join(i.results[0], rep);
                        } else if !constant[i.results[0].0] {
                            frame_b64_rep[fb] = Some(i.results[0]);
                        }
                    } else {
                        join(i.results[0], *address);
                    }
                }
                Op::Store { address, value, .. } if holds(value) => {
                    if !is_write_only_frame(*address) {
                        if f.types[value.0] == Type::Int(Bits::B64)
                            && let Some(fb) = typed_local_frame(*address)
                        {
                            if let Some(rep) = frame_b64_rep[fb] {
                                join(*value, rep);
                            } else if !constant[value.0] {
                                frame_b64_rep[fb] = Some(*value);
                            }
                        } else {
                            join(*value, *address);
                            if !constant[address.0] {
                                stored_values.push(*address);
                            }
                        }
                    }
                }
                Op::Call { function, args } => {
                    if let Some(s) = summaries {
                        if s.is_forced(*function) {
                            let mut first: Option<Value> = None;
                            for v in args.iter().chain(&i.results) {
                                if holds(v) && !constant[v.0] {
                                    if let Some(f0) = first {
                                        join(f0, *v);
                                    } else {
                                        first = Some(*v);
                                    }
                                }
                            }
                            for (a, arg) in args.iter().enumerate() {
                                if s.arg_stored(*function, a) && !constant[arg.0] {
                                    stored_values.push(*arg);
                                }
                            }
                        } else {
                            for grp in s.mutated_arg_groups(*function) {
                                let mut first: Option<Value> = None;
                                for &a in grp {
                                    if a < args.len() && holds(&args[a]) && !constant[args[a].0] {
                                        if let Some(f0) = first {
                                            join(f0, args[a]);
                                        } else {
                                            first = Some(args[a]);
                                        }
                                    }
                                }
                            }
                            for (a, arg) in args.iter().enumerate() {
                                if s.arg_stored(*function, a) && !constant[arg.0] {
                                    stored_values.push(*arg);
                                }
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
                        let mut first: Option<Value> = None;
                        // The first is the one the others are put with, so a
                        // constant is left out: it joins nothing.
                        for v in args.iter().chain(&i.results) {
                            if f.types[v.0] == Type::Address && !constant[v.0] {
                                if let Some(f0) = first {
                                    join(f0, *v);
                                } else {
                                    first = Some(*v);
                                }
                            }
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

/// Computes, for each value `v` of `f`, whether memory reachable from `v` can
/// receive a store of an address or 64-bit word (directly, through a callee
/// with `arg_stored`, or via a task/region move).
///
/// Unlike undirected union-find `groups`, this propagates strictly backward
/// from store *address* operands (and through `Load` -> `Store` only when a
/// loaded value itself flows into a mutated address), so storing a `u64`
/// scalar parameter into a local stack frame or copying a read-only input array
/// into a fresh allocation never marks the parameter as mutated.
fn mutated_values(
    f: &Function,
    groups: &mut Groups,
    constant: &[bool],
    summaries: &CallSummaries,
) -> (Vec<bool>, Vec<bool>) {
    let n = f.types.len();
    let holds = |v: &Value| f.types[v.0] == Type::Address || f.types[v.0] == Type::Int(Bits::B64);
    let mut mutated = vec![false; n];
    let mut loaded_mutated_group = vec![false; n];

    for block in &f.blocks {
        for i in &block.instructions {
            match &i.op {
                Op::Store { address, value, .. } if holds(value) && !constant[address.0] => {
                    mutated[address.0] = true;
                }
                Op::Call { function, args } => {
                    for (a, arg) in args.iter().enumerate() {
                        if holds(arg) && !constant[arg.0] {
                            if summaries.arg_stored(*function, a) {
                                mutated[arg.0] = true;
                            }
                            if summaries.is_forced(*function)
                                || summaries.arg_loaded_mutated(*function, a)
                            {
                                loaded_mutated_group[groups.find(arg.0)] = true;
                            }
                        }
                    }
                }
                Op::System {
                    call: System::RegionKeep | System::TaskMove | System::RegionMove,
                    args,
                } => {
                    for arg in args {
                        if holds(arg) && !constant[arg.0] {
                            mutated[arg.0] = true;
                            loaded_mutated_group[groups.find(arg.0)] = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn mark_val(mutated: &mut [bool], constant: &[bool], changed: &mut bool, v: Value) {
        if !constant[v.0] && !mutated[v.0] {
            mutated[v.0] = true;
            *changed = true;
        }
    }

    loop {
        let mut changed = false;
        for block in &f.blocks {
            for jump in jumps(&block.end) {
                for (arg, param) in jump.args.iter().zip(&f.blocks[jump.block].params) {
                    if holds(param) && mutated[param.0] && holds(arg) {
                        mark_val(&mut mutated, constant, &mut changed, *arg);
                    }
                }
            }
            for i in block.instructions.iter().rev() {
                match &i.op {
                    Op::Binary { a, .. }
                        if f.types[i.results[0].0] == Type::Address && mutated[i.results[0].0] =>
                    {
                        mark_val(&mut mutated, constant, &mut changed, *a);
                    }
                    Op::Choose {
                        then, otherwise, ..
                    } if holds(&i.results[0]) && mutated[i.results[0].0] => {
                        mark_val(&mut mutated, constant, &mut changed, *then);
                        mark_val(&mut mutated, constant, &mut changed, *otherwise);
                    }
                    Op::Load { address, .. } if holds(&i.results[0]) && mutated[i.results[0].0] => {
                        mark_val(&mut mutated, constant, &mut changed, *address);
                        if !constant[address.0] {
                            let g = groups.find(address.0);
                            if !loaded_mutated_group[g] {
                                loaded_mutated_group[g] = true;
                                changed = true;
                            }
                        }
                    }
                    Op::Store { address, value, .. }
                        if holds(value)
                            && !constant[address.0]
                            && loaded_mutated_group[groups.find(address.0)] =>
                    {
                        mark_val(&mut mutated, constant, &mut changed, *value);
                    }
                    Op::System {
                        call: System::OwnedFreeze,
                        args,
                    } if mutated[i.results[0].0] => {
                        mark_val(&mut mutated, constant, &mut changed, args[0]);
                    }
                    Op::Call { function, args } => {
                        for (r, res) in i.results.iter().enumerate() {
                            if holds(res) && mutated[res.0] {
                                for (a, arg) in args.iter().enumerate() {
                                    if holds(arg) && summaries.arg_to_result(*function, a, r) {
                                        mark_val(&mut mutated, constant, &mut changed, *arg);
                                        if !constant[arg.0] {
                                            let g = groups.find(arg.0);
                                            if !loaded_mutated_group[g] {
                                                loaded_mutated_group[g] = true;
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        for grp in summaries.mutated_arg_groups(*function) {
                            let any_loaded = grp.iter().any(|&a| {
                                a < args.len()
                                    && holds(&args[a])
                                    && !constant[args[a].0]
                                    && loaded_mutated_group[groups.find(args[a].0)]
                            });
                            if any_loaded {
                                for &a in grp {
                                    if a < args.len() && holds(&args[a]) {
                                        mark_val(&mut mutated, constant, &mut changed, args[a]);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            break;
        }
    }

    (mutated, loaded_mutated_group)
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
    let (loops, dom) = natural_loops(f);
    if loops.is_empty() {
        return rounds;
    }
    let (mut groups, constant, _) = grouped_with(f, summaries);
    let mut oracle = LoopEscapeOracle::new(f, &mut groups, &constant);
    for l in &loops {
        oracle.analyze_loop(f, l, &mut groups, &constant);
        let mut any = false;
        let mut takes_one = true;
        for &b in &l.blocks {
            for i in &f.blocks[b].instructions {
                if takes(i) {
                    any = true;
                    for r in i.results.iter().filter(|r| f.types[r.0] == Type::Address) {
                        if oracle.escapes_iter(groups.find(r.0)) {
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
                Some(prev_h) if dom.dominates(l.header, prev_h) => {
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

/// Why `carry_rings` could not claim a loop-carried equivalence group in a loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarrySkipReason {
    /// A back-edge value came from an unknown or unanalyzable source.
    UnknownBackEdge,
    /// No header parameter in the group was overwritten with a fresh allocation.
    NotOverwrittenOnBackEdge,
    /// Parameters in the group were aliased together or formed a shift chain deeper than 2.
    ShiftTooDeepOrAliased,
    /// The group shared a multi-result call with an escaping non-eligible result.
    SharedMultiResultCall(usize, usize),
    /// The loop exceeded the per-loop carry-ring cap.
    RingCapReached,
}

/// Identifies all natural loops and overwritten loop-carried equivalence groups
/// in `f` that can safely use ping-pong generation rings (`CarryRing`),
/// optionally recording `(loop_header, group, reason)` for each candidate
/// group that could not be placed in a `CarryRing`.
pub fn carry_rings_with_skips(
    f: &Function,
    forced: bool,
    regions: bool,
    regioned: &Regioned,
    summaries: &CallSummaries,
    allocates_fn: &dyn Fn(usize) -> bool,
    mut skips: Option<&mut Vec<(usize, usize, CarrySkipReason)>>,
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
    let (loops, dom) = natural_loops(f);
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

    // Precompute incoming edges from reachable blocks per block for merge-block
    // tracing (unreachable post-`break` continuations are not in `l.blocks` and
    // can never execute).
    let mut incoming: Vec<Vec<(usize, usize)>> = vec![Vec::new(); f.blocks.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        if dom.tin[b] != 0 {
            for (j, jump) in jumps(&block.end).iter().enumerate() {
                incoming[jump.block].push((b, j));
            }
        }
    }

    struct ClassifyCtx<'a> {
        f: &'a Function,
        def_of: &'a [Option<Def>],
        incoming: &'a [Vec<(usize, usize)>],
        summaries: &'a CallSummaries,
    }

    fn combine_opt(a: Option<BackKind>, b: Option<BackKind>, self_idx: usize) -> Option<BackKind> {
        match (a, b) {
            (Some(x), Some(y)) => Some(combine_back_kind(x, y, self_idx)),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        }
    }

    /// Computes the exact least fixed point of `BackKind` for `root` inside the
    /// natural loop `header` (`in_loop[b] == loop_stamp`).
    ///
    /// First collects the backward-reachable value subgraph from `root` in
    /// O(|V_sub| + |E_sub|), then iterates the height-3 `Option<BackKind>`
    /// lattice to a fixed point. Because each value can ascend the lattice at
    /// most 3 times (`None` -> `Fresh`/`Same` -> `FreshOrSame`/`ShiftedOrSame`
    /// -> `Unknown`), this runs in strictly linear time even on deeply nested
    /// inner loops with sequential `if`/`match` diamonds.
    #[allow(clippy::too_many_arguments)]
    fn classify_arg(
        ctx: &ClassifyCtx<'_>,
        root: Value,
        self_idx: usize,
        header: usize,
        in_loop: &[u32],
        loop_stamp: u32,
        seen_stamp: &mut [u32],
        cur_stamp: u32,
        kind_of: &mut [Option<BackKind>],
        nodes: &mut Vec<usize>,
    ) -> BackKind {
        nodes.clear();
        seen_stamp[root.0] = cur_stamp;
        kind_of[root.0] = None;
        nodes.push(root.0);
        let mut cursor = 0;
        while cursor < nodes.len() {
            let v = nodes[cursor];
            cursor += 1;
            let Some(def) = ctx.def_of[v] else {
                continue;
            };
            let mut push_dep = |u: Value| {
                if seen_stamp[u.0] != cur_stamp {
                    seen_stamp[u.0] = cur_stamp;
                    kind_of[u.0] = None;
                    nodes.push(u.0);
                }
            };
            match def {
                Def::Param(b, pi) if b != header && in_loop[b] == loop_stamp => {
                    for &(pred, j) in &ctx.incoming[b] {
                        if in_loop[pred] == loop_stamp {
                            let jump = &jumps(&ctx.f.blocks[pred].end)[j];
                            push_dep(jump.args[pi]);
                        }
                    }
                }
                Def::Inst(b, ii, ri) if in_loop[b] == loop_stamp => {
                    let inst = &ctx.f.blocks[b].instructions[ii];
                    match &inst.op {
                        Op::Call { function, args }
                            if !ctx.summaries.result_is_fresh(*function, ri)
                                && !ctx.summaries.is_forced(*function) =>
                        {
                            for (a, arg) in args.iter().enumerate() {
                                if ctx.summaries.arg_to_result(*function, a, ri) {
                                    push_dep(*arg);
                                }
                            }
                        }
                        Op::Binary { a, .. } if ctx.f.types[v] == Type::Address => {
                            push_dep(*a);
                        }
                        Op::Choose {
                            then, otherwise, ..
                        } => {
                            push_dep(*then);
                            push_dep(*otherwise);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        loop {
            let mut changed = false;
            for &v in nodes.iter().rev() {
                if kind_of[v] == Some(BackKind::Unknown) {
                    continue;
                }
                let next = match ctx.def_of[v] {
                    None => Some(BackKind::Unknown),
                    Some(Def::Param(b, pi)) => {
                        if b == header {
                            Some(BackKind::Same(pi))
                        } else if in_loop[b] != loop_stamp {
                            Some(BackKind::Unknown)
                        } else {
                            let mut acc: Option<BackKind> = None;
                            for &(pred, j) in &ctx.incoming[b] {
                                if in_loop[pred] != loop_stamp {
                                    acc = Some(BackKind::Unknown);
                                    break;
                                }
                                let jump = &jumps(&ctx.f.blocks[pred].end)[j];
                                acc = combine_opt(acc, kind_of[jump.args[pi].0], self_idx);
                                if acc == Some(BackKind::Unknown) {
                                    break;
                                }
                            }
                            acc
                        }
                    }
                    Some(Def::Inst(b, ii, ri)) => {
                        let inst = &ctx.f.blocks[b].instructions[ii];
                        match &inst.op {
                            Op::Constant(Constant::Data(_) | Constant::Null) => {
                                Some(BackKind::Fresh)
                            }
                            Op::System {
                                call: System::Allocate | System::OwnedFreeze,
                                ..
                            } if in_loop[b] == loop_stamp => Some(BackKind::Fresh),
                            Op::Call { function, args } if in_loop[b] == loop_stamp => {
                                if ctx.summaries.result_is_fresh(*function, ri) {
                                    Some(BackKind::Fresh)
                                } else if !ctx.summaries.is_forced(*function) {
                                    let mut acc = Some(BackKind::Fresh);
                                    for (a, arg) in args.iter().enumerate() {
                                        if ctx.summaries.arg_to_result(*function, a, ri) {
                                            acc = combine_opt(acc, kind_of[arg.0], self_idx);
                                            if acc == Some(BackKind::Unknown) {
                                                break;
                                            }
                                        }
                                    }
                                    acc
                                } else {
                                    Some(BackKind::Unknown)
                                }
                            }
                            Op::Binary { a, .. }
                                if in_loop[b] == loop_stamp && ctx.f.types[v] == Type::Address =>
                            {
                                kind_of[a.0]
                            }
                            Op::Choose {
                                then, otherwise, ..
                            } if in_loop[b] == loop_stamp => {
                                combine_opt(kind_of[then.0], kind_of[otherwise.0], self_idx)
                            }
                            _ => Some(BackKind::Unknown),
                        }
                    }
                };
                let merged = combine_opt(kind_of[v], next, self_idx);
                if merged != kind_of[v] {
                    kind_of[v] = merged;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        kind_of[root.0].unwrap_or(BackKind::Unknown)
    }

    let classify_ctx = ClassifyCtx {
        f,
        def_of: &def_of,
        incoming: &incoming,
        summaries,
    };

    let mut result_rings: Vec<CarryRing> = Vec::new();
    let mut claimed_value = vec![false; n];
    let mut oracle: Option<LoopEscapeOracle> = None;
    let mut parent_loop: Option<Vec<Option<usize>>> = None;
    let mut in_loop = vec![0u32; f.blocks.len()];
    let mut loop_stamp = 0u32;
    let mut forbid_stamp = vec![0u32; n];
    let mut alloc_stamp = vec![0u32; n];
    let mut seen_stamp = vec![0u32; n];
    let mut cur_stamp = 0u32;
    let mut kind_of: Vec<Option<BackKind>> = vec![None; n];
    let mut nodes: Vec<usize> = Vec::new();

    for (li, l) in loops.iter().enumerate() {
        if l.entries.is_empty() || l.back_edges.is_empty() {
            continue;
        }
        // Skip loops with no non-constant `Type::Address` header parameters in
        // O(|header.params|) without touching the loop body or allocating.
        let has_addr_param = f.blocks[l.header]
            .params
            .iter()
            .any(|p| f.types[p.0] == Type::Address && !constant[p.0]);
        if !has_addr_param {
            continue;
        }

        let oracle = oracle.get_or_insert_with(|| LoopEscapeOracle::new(f, &mut groups, &constant));
        oracle.analyze_loop(f, l, &mut groups, &constant);
        loop_stamp += 1;
        for &b in &l.blocks {
            in_loop[b] = loop_stamp;
        }

        // Exclude any group that receives a store into memory NOT made in `l`
        // (e.g. storing into an outer mutable container) OR stores a non-constant
        // `Type::Address` pointer into non-frame memory (which can chain
        // allocations across iterations, as in recursive linked structures).
        let is_local_frame = |mut v: Value| -> bool {
            for _ in 0..8 {
                match def_of[v.0] {
                    Some(Def::Inst(b, ii, _)) => match &f.blocks[b].instructions[ii].op {
                        Op::Frame { .. } => return in_loop[b] == loop_stamp,
                        Op::Binary { a, .. } if f.types[v.0] == Type::Address => v = *a,
                        _ => return false,
                    },
                    _ => return false,
                }
            }
            false
        };
        for &b in &l.blocks {
            for i in &f.blocks[b].instructions {
                match &i.op {
                    Op::Store { address, value, .. }
                        if !constant[address.0]
                            && !is_local_frame(*address)
                            && ((holds(value.0) && !oracle.is_made(address.0))
                                || (f.types[value.0] == Type::Address && !constant[value.0])) =>
                    {
                        forbid_stamp[groups.find(address.0)] = loop_stamp;
                        if !constant[value.0] {
                            forbid_stamp[groups.find(value.0)] = loop_stamp;
                        }
                    }
                    Op::Call { function, args } => {
                        for (a, arg) in args.iter().enumerate() {
                            if summaries.arg_stored(*function, a)
                                && !oracle.is_made(arg.0)
                                && !constant[arg.0]
                            {
                                forbid_stamp[groups.find(arg.0)] = loop_stamp;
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
                forbid_stamp[groups.find(p.0)] = loop_stamp;
            }
        }

        // Collect `header.params` of type `Address` grouped by equivalence class.
        let mut params_by_group: std::collections::BTreeMap<usize, Vec<usize>> =
            std::collections::BTreeMap::new();
        for (pi, p) in f.blocks[l.header].params.iter().enumerate() {
            if f.types[p.0] == Type::Address && !constant[p.0] {
                let g = groups.find(p.0);
                if !forbidden_group[g] && forbid_stamp[g] != loop_stamp {
                    params_by_group.entry(g).or_default().push(pi);
                }
            }
        }
        if params_by_group.is_empty() {
            continue;
        }

        // Find which groups actually allocate inside `l`.
        for &b in &l.blocks {
            for i in &f.blocks[b].instructions {
                match &i.op {
                    Op::System {
                        call: System::Allocate | System::OwnedFreeze,
                        ..
                    } => {
                        for r in i.results.iter().filter(|r| f.types[r.0] == Type::Address) {
                            if !claimed_value[r.0] {
                                alloc_stamp[groups.find(r.0)] = loop_stamp;
                            }
                        }
                    }
                    Op::Call { function, .. } if allocates_fn(*function) => {
                        for (ri, r) in i.results.iter().enumerate() {
                            if f.types[r.0] == Type::Address
                                && !claimed_value[r.0]
                                && summaries.result_allocs(*function, ri)
                            {
                                alloc_stamp[groups.find(r.0)] = loop_stamp;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // Evaluate each candidate group.
        struct EligibleGroup {
            group: usize,
            slots: usize,
            roots: Vec<usize>,
            unconditional_back: Vec<bool>,
            escapes_loop: bool,
        }
        let mut eligible: Vec<EligibleGroup> = Vec::new();
        for (g, param_indices) in params_by_group {
            if alloc_stamp[g] != loop_stamp {
                continue;
            }
            // Classify each param across all back-edges.
            let mut per_param: Vec<Vec<BackKind>> = Vec::with_capacity(param_indices.len());
            let mut ok = true;
            for &pi in &param_indices {
                let mut kinds = Vec::with_capacity(l.back_edges.len());
                for &(b, j) in &l.back_edges {
                    let jump = &jumps(&f.blocks[b].end)[j];
                    cur_stamp += 1;
                    let k = classify_arg(
                        &classify_ctx,
                        jump.args[pi],
                        pi,
                        l.header,
                        &in_loop,
                        loop_stamp,
                        &mut seen_stamp,
                        cur_stamp,
                        &mut kind_of,
                        &mut nodes,
                    );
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
                if let Some(sk) = skips.as_deref_mut() {
                    sk.push((l.header, g, CarrySkipReason::UnknownBackEdge));
                }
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
                if let Some(sk) = skips.as_deref_mut() {
                    sk.push((l.header, g, CarrySkipReason::NotOverwrittenOnBackEdge));
                }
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
                if let Some(sk) = skips.as_deref_mut() {
                    sk.push((l.header, g, CarrySkipReason::ShiftTooDeepOrAliased));
                }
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
                escapes_loop: false,
            });
        }

        if eligible.is_empty() {
            continue;
        }

        // Drop any eligible group that shares a multi-result `Op::Call` with a
        // non-eligible `Type::Address` result that escapes the iteration (or is
        // forbidden), since a call has one `results` stack parameter. Non-escaping
        // iteration-local sibling results are safe to allocate on the ring.
        loop {
            let elig_set: Vec<usize> = eligible.iter().map(|e| e.group).collect();
            let mut drop_group: Option<(usize, usize, usize)> = None;
            'check_calls: for &b in &l.blocks {
                for i in &f.blocks[b].instructions {
                    if let Op::Call { function, .. } = i.op {
                        let addr_groups: Vec<usize> = i
                            .results
                            .iter()
                            .enumerate()
                            .filter(|&(ri, r)| {
                                (f.types[r.0] == Type::Address
                                    || f.types[r.0] == Type::Int(Bits::B64))
                                    && !constant[r.0]
                                    && summaries.result_allocs(function, ri)
                            })
                            .map(|(_, r)| groups.find(r.0))
                            .collect();
                        if addr_groups.len() <= 1 {
                            continue;
                        }
                        let any_in = addr_groups.iter().any(|g| elig_set.contains(g));
                        if !any_in {
                            continue;
                        }
                        let bad_non_elig = addr_groups.iter().copied().find(|&g| {
                            !elig_set.contains(&g)
                                && (oracle.escapes_iter(g) || fn_escapes[g] || forbidden_group[g])
                        });
                        if let Some(bad_g) = bad_non_elig {
                            if let Some(dg) =
                                addr_groups.iter().copied().find(|g| elig_set.contains(g))
                            {
                                drop_group = Some((dg, function, bad_g));
                            }
                            break 'check_calls;
                        }
                    }
                }
            }
            if let Some((dg, callee, bad_g)) = drop_group {
                if let Some(sk) = skips.as_deref_mut() {
                    sk.push((
                        l.header,
                        dg,
                        CarrySkipReason::SharedMultiResultCall(callee, bad_g),
                    ));
                }
                eligible.retain(|e| e.group != dg);
            } else {
                break;
            }
        }
        if eligible.is_empty() {
            continue;
        }

        // Check which eligible groups escape `l` (used outside `l` or returned
        // inside `l`).
        let mut returned_in_loop: Vec<usize> = Vec::new();
        for &b in &l.blocks {
            if let End::Return(values) = &f.blocks[b].end {
                for v in values.iter().filter(|v| f.types[v.0] == Type::Address) {
                    let g = groups.find(v.0);
                    if !returned_in_loop.contains(&g) {
                        returned_in_loop.push(g);
                    }
                }
            }
        }
        for e in &mut eligible {
            e.escapes_loop = oracle.used_outside(e.group) || returned_in_loop.contains(&e.group);
        }

        // Build parent-loop nesting pointers lazily in O(L log L + sum |blocks|).
        let parents = parent_loop.get_or_insert_with(|| {
            let mut order: Vec<usize> = (0..loops.len()).collect();
            order.sort_unstable_by(|&a, &b| loops[b].blocks.len().cmp(&loops[a].blocks.len()));
            let mut innermost: Vec<Option<usize>> = vec![None; f.blocks.len()];
            let mut par: Vec<Option<usize>> = vec![None; loops.len()];
            for idx in order {
                par[idx] = innermost[loops[idx].header];
                for &b in &loops[idx].blocks {
                    innermost[b] = Some(idx);
                }
            }
            par
        });

        // Eligible groups that share a multi-result `Op::Call` must share one
        // `CarryRing` (since the call takes one `results` stack). Build
        // connected components over `eligible` indices.
        let mut comp = Groups::new(eligible.len());
        let elig_index: std::collections::HashMap<usize, usize> = eligible
            .iter()
            .enumerate()
            .map(|(idx, e)| (e.group, idx))
            .collect();
        for &b in &l.blocks {
            for i in &f.blocks[b].instructions {
                if let Op::Call { .. } = i.op {
                    let mut first_idx: Option<usize> = None;
                    for r in &i.results {
                        if f.types[r.0] == Type::Address
                            && !constant[r.0]
                            && let Some(&idx) = elig_index.get(&groups.find(r.0))
                        {
                            if let Some(f0) = first_idx {
                                comp.join(f0, idx);
                            } else {
                                first_idx = Some(idx);
                            }
                        }
                    }
                }
            }
        }
        let mut comp_buckets: std::collections::BTreeMap<usize, Vec<EligibleGroup>> =
            std::collections::BTreeMap::new();
        for (idx, e) in eligible.into_iter().enumerate() {
            comp_buckets.entry(comp.find(idx)).or_default().push(e);
        }

        // Merge all unconditional 2-slot components into one ring; give each
        // remaining component its own ring (up to 32 rings per loop).
        let mut uncond_groups: Vec<EligibleGroup> = Vec::new();
        let mut other_components: Vec<Vec<EligibleGroup>> = Vec::new();
        for (_, group_vec) in comp_buckets {
            if group_vec
                .iter()
                .all(|e| e.slots == 2 && e.unconditional_back.iter().all(|&u| u))
            {
                uncond_groups.extend(group_vec);
            } else {
                other_components.push(group_vec);
            }
        }

        let mut buckets: Vec<Vec<EligibleGroup>> = Vec::new();
        if !uncond_groups.is_empty() {
            buckets.push(uncond_groups);
        }
        for c in other_components {
            if buckets.len() < 32 {
                buckets.push(c);
            } else if let Some(sk) = skips.as_deref_mut() {
                for e in c {
                    sk.push((l.header, e.group, CarrySkipReason::RingCapReached));
                }
            }
        }

        let mut inside_vec: Option<Vec<bool>> = None;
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
            let escapes_loop = bucket.iter().any(|e| e.escapes_loop);
            let mut escapes_function = group_ids.iter().any(|&g| fn_escapes[g]);
            if !escapes_function {
                let mut cur = parents[li];
                while let Some(oi) = cur {
                    oracle.analyze_loop(f, &loops[oi], &mut groups, &constant);
                    if group_ids.iter().any(|&g| oracle.escapes_iter(g)) {
                        escapes_function = true;
                        break;
                    }
                    cur = parents[oi];
                }
            }
            let mut owns = vec![false; n];
            let mut any_owned = false;
            for &b in &l.blocks {
                let block = &f.blocks[b];
                if b != l.header {
                    for p in &block.params {
                        if !claimed_value[p.0]
                            && f.types[p.0] == Type::Address
                            && !constant[p.0]
                            && group_ids.contains(&groups.find(p.0))
                        {
                            owns[p.0] = true;
                            claimed_value[p.0] = true;
                            any_owned = true;
                        }
                    }
                }
                for i in &block.instructions {
                    for r in &i.results {
                        if !claimed_value[r.0]
                            && f.types[r.0] == Type::Address
                            && !constant[r.0]
                            && group_ids.contains(&groups.find(r.0))
                        {
                            owns[r.0] = true;
                            claimed_value[r.0] = true;
                            any_owned = true;
                        }
                    }
                }
            }
            if !any_owned {
                continue;
            }
            let inside = inside_vec
                .get_or_insert_with(|| {
                    let mut v = vec![false; f.blocks.len()];
                    for &b in &l.blocks {
                        v[b] = true;
                    }
                    v
                })
                .clone();
            result_rings.push(CarryRing {
                header: l.header,
                inside,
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

/// Metadata recorded during lowering for an unbounded (`loop { ... }`) loop,
/// used to emit compile-time diagnostics when per-iteration arena memory cannot
/// be reclaimed.
#[derive(Clone, Debug)]
pub struct UnboundedLoop {
    /// Block index of the loop header in the function's scalar IR.
    pub header: usize,
    /// Source position of the `loop` keyword.
    pub pos: crate::diag::Pos,
    /// For each parameter of `header`, the Smith source binding name (if any)
    /// that produced that parameter.
    pub param_names: Vec<Option<String>>,
}

/// Shared program-level analysis context for [`diagnose_unbounded_loops`].
pub struct LoopDiagContext<'a> {
    pub program: &'a Program,
    pub forced: &'a [bool],
    pub polls: &'a [bool],
    pub uses_results: &'a [bool],
    pub owned_alloc_fn: &'a [bool],
    pub summaries: &'a CallSummaries,
}

/// Emits compile-time warnings for any unbounded `loop` in function `k` whose
/// per-iteration arena allocations cannot be reclaimed by `rounds_with`,
/// `carry_rings`, or an explicit loop-local `with arena()`, excluding
/// allocations intentionally accumulated into an outer owned collection.
#[allow(clippy::too_many_arguments)]
pub fn diagnose_unbounded_loops(
    ctx: &LoopDiagContext<'_>,
    k: usize,
    unbounded: &[UnboundedLoop],
    given: &[bool],
    regioned: &Regioned,
    carry: &[CarryRing],
    carry_skips: &[(usize, usize, CarrySkipReason)],
    rounds: &Rounds,
) -> Vec<crate::diag::Error> {
    let f = &ctx.program.functions[k];
    if unbounded.is_empty() || ctx.forced[k] || f.name == "<gpu_init>" || f.blocks.is_empty() {
        return Vec::new();
    }
    let (loops, _) = natural_loops(f);
    if loops.is_empty() {
        return Vec::new();
    }
    let n = f.types.len();
    let (mut groups, constant, _) = grouped_with(f, Some(ctx.summaries));
    let holds = |v: usize| f.types[v] == Type::Address || f.types[v] == Type::Int(Bits::B64);

    // Groups associated with an owned collection (`List` / `Map` via
    // `System::OwnedAlloc` or a mutating call to an owned-allocating callee
    // like `push`). Allocations stored into these groups are intentionally
    // accumulated rather than silently leaked.
    let mut owned_accumulator_group = vec![false; n];
    for block in &f.blocks {
        for i in &block.instructions {
            match &i.op {
                Op::System {
                    call: System::OwnedAlloc,
                    ..
                } => {
                    owned_accumulator_group[groups.find(i.results[0].0)] = true;
                }
                Op::Call { function, args } if ctx.owned_alloc_fn[*function] => {
                    for (a, arg) in args.iter().enumerate() {
                        if !constant[arg.0]
                            && holds(arg.0)
                            && ctx.summaries.arg_stored(*function, a)
                        {
                            owned_accumulator_group[groups.find(arg.0)] = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Explicit `with arena()` scopes in `f`, with the set of groups that
    // escape each scope.
    let explicit_arenas: Vec<(usize, Vec<bool>, Vec<bool>)> = arenas_with_open_blocks(f)
        .into_iter()
        .map(|(open_block, inside)| {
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
            let escaped: Vec<bool> = (0..n).map(|g| within[g] && outside[g]).collect();
            (open_block, inside, escaped)
        })
        .collect();

    // Build definition lookup lazily only if needed for store diagnostics.
    let mut def_of: Option<Vec<Option<(usize, usize)>>> = None;

    let mut oracle = LoopEscapeOracle::new(f, &mut groups, &constant);
    let mut diagnostics = Vec::new();

    for ul in unbounded {
        let Some(l) = loops.iter().find(|l| l.header == ul.header) else {
            continue;
        };
        if l.back_edges.is_empty() {
            continue;
        }
        let mut in_loop = vec![false; f.blocks.len()];
        for &b in &l.blocks {
            in_loop[b] = true;
        }

        // Only blocks that can reach a back-edge of `l` execute repeatedly.
        // Allocations on `break`/`return`-only exit paths run at most once.
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); f.blocks.len()];
        for &b in &l.blocks {
            for jump in jumps(&f.blocks[b].end) {
                if in_loop[jump.block] {
                    preds[jump.block].push(b);
                }
            }
        }
        let mut reaches_back_edge = vec![false; f.blocks.len()];
        let mut work: Vec<usize> = Vec::new();
        for &(b, _) in &l.back_edges {
            if !reaches_back_edge[b] {
                reaches_back_edge[b] = true;
                work.push(b);
            }
        }
        while let Some(b) = work.pop() {
            if b == l.header {
                continue;
            }
            for &p in &preds[b] {
                if !reaches_back_edge[p] {
                    reaches_back_edge[p] = true;
                    work.push(p);
                }
            }
        }

        oracle.analyze_loop(f, l, &mut groups, &constant);
        let rounds_releases = l.back_edges.iter().all(|&(bb, bj)| rounds.release[bb][bj]);

        'scan_loop: for &b in &l.blocks {
            if !reaches_back_edge[b] {
                continue;
            }
            for i in &f.blocks[b].instructions {
                let callee_idx = match &i.op {
                    Op::System {
                        call: System::Allocate | System::OwnedFreeze,
                        ..
                    } => None,
                    Op::Call { function, .. }
                        if ctx.uses_results[*function] && !ctx.polls[*function] =>
                    {
                        Some(*function)
                    }
                    _ => continue,
                };
                for (ri, r) in i.results.iter().enumerate() {
                    if !holds(r.0) || constant[r.0] {
                        continue;
                    }
                    if let Some(func) = callee_idx
                        && !ctx.summaries.result_allocs(func, ri)
                    {
                        continue;
                    }
                    let ring = carry.iter().find(|c| c.owns[r.0]);
                    // 1. Reclaimed by `rounds_with` on every back-edge.
                    if !given[r.0] && !regioned.kept(*r) && ring.is_none() && rounds_releases {
                        continue;
                    }
                    // 2. Reclaimed by a `CarryRing` for this loop (or an inner
                    // loop whose ring frees on exit or moves into this loop's
                    // releasing temporaries).
                    if let Some(c) = ring
                        && (c.header == l.header
                            || !c.escapes_loop
                            || (!c.escapes_function && rounds_releases))
                    {
                        continue;
                    }
                    let g = groups.find(r.0);
                    // 3. Reclaimed by an explicit `with arena()` opened inside
                    // this loop that `r` does not escape.
                    let in_loop_arena = explicit_arenas.iter().any(|(open_b, inside, escaped)| {
                        in_loop[*open_b] && inside[r.0] && !escaped[g]
                    });
                    if in_loop_arena {
                        continue;
                    }
                    // 4. Intentionally accumulated into an outer owned `List`/`Map`.
                    if owned_accumulator_group[g] {
                        continue;
                    }

                    // Found an unreclaimed per-iteration arena allocation!
                    // Determine the exact blocking reason for a clear diagnostic.
                    let mut carried_names: Vec<String> = Vec::new();
                    let mut has_b64_header_param = false;
                    for (pi, p) in f.blocks[l.header].params.iter().enumerate() {
                        if holds(p.0) && !constant[p.0] && groups.find(p.0) == g {
                            if f.types[p.0] == Type::Int(Bits::B64) {
                                has_b64_header_param = true;
                            }
                            if let Some(Some(name)) = ul.param_names.get(pi)
                                && !name.contains('@')
                                && !carried_names.contains(name)
                            {
                                carried_names.push(name.clone());
                            }
                        }
                    }

                    let defs = def_of.get_or_insert_with(|| {
                        let mut d = vec![None; n];
                        for (bi, blk) in f.blocks.iter().enumerate() {
                            for (ii, inst) in blk.instructions.iter().enumerate() {
                                for res in &inst.results {
                                    d[res.0] = Some((bi, ii));
                                }
                            }
                        }
                        d
                    });
                    let is_local_frame = |mut v: Value| -> bool {
                        for _ in 0..8 {
                            match defs[v.0] {
                                Some((bi, ii)) => match &f.blocks[bi].instructions[ii].op {
                                    Op::Frame { .. } => return in_loop[bi],
                                    Op::Binary { a, .. } if f.types[v.0] == Type::Address => v = *a,
                                    _ => return false,
                                },
                                None => return false,
                            }
                        }
                        false
                    };
                    let mut has_blocking_store = false;
                    for &lb in &l.blocks {
                        for li in &f.blocks[lb].instructions {
                            match &li.op {
                                Op::Store { address, value, .. }
                                    if !constant[address.0]
                                        && !is_local_frame(*address)
                                        && ((holds(value.0) && !oracle.is_made(address.0))
                                            || (f.types[value.0] == Type::Address
                                                && !constant[value.0]))
                                        && (groups.find(address.0) == g
                                            || (!constant[value.0]
                                                && groups.find(value.0) == g)) =>
                                {
                                    has_blocking_store = true;
                                    break;
                                }
                                Op::Call { function, args }
                                    if args.iter().enumerate().any(|(a, arg)| {
                                        ctx.summaries.arg_stored(*function, a)
                                            && !oracle.is_made(arg.0)
                                            && !constant[arg.0]
                                            && groups.find(arg.0) == g
                                    }) =>
                                {
                                    has_blocking_store = true;
                                    break;
                                }
                                _ => {}
                            }
                        }
                        if has_blocking_store {
                            break;
                        }
                    }

                    let callee_name = callee_idx.and_then(|idx| {
                        let name = ctx.program.functions[idx].name.as_str();
                        (!name.is_empty() && !name.starts_with('<')).then_some(name)
                    });

                    let skip_reason = carry_skips
                        .iter()
                        .find(|&&(h, grp, _)| h == l.header && groups.find(grp) == g)
                        .map(|&(_, _, reason)| reason);

                    let (message, fix) = if !carried_names.is_empty() {
                        let names_str = carried_names
                            .iter()
                            .map(|name| format!("`{name}`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        if has_b64_header_param {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} holds a tagged value that cannot be reclaimed per iteration"
                                ),
                                "wrap per-iteration work in `with arena()`, or carry a separate `bool` flag alongside the value",
                            )
                        } else if has_blocking_store {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} stores an address into memory that outlives the iteration"
                                ),
                                "wrap per-iteration work in `with arena()`, or avoid storing per-iteration allocations into memory that outlives the iteration",
                            )
                        } else if let Some(CarrySkipReason::SharedMultiResultCall(callee, bad_g)) =
                            skip_reason
                        {
                            let bad_root = groups.find(bad_g);
                            let mut bad_names: Vec<String> = Vec::new();
                            for (pi, p) in f.blocks[l.header].params.iter().enumerate() {
                                if f.types[p.0] == Type::Address
                                    && !constant[p.0]
                                    && groups.find(p.0) == bad_root
                                    && let Some(name) =
                                        ul.param_names.get(pi).and_then(|n| n.as_ref())
                                    && !bad_names.contains(name)
                                {
                                    bad_names.push(name.clone());
                                }
                            }
                            let bad_skip = carry_skips
                                .iter()
                                .find(|&&(h, grp, _)| h == l.header && groups.find(grp) == bad_root)
                                .map(|&(_, _, reason)| reason);
                            let cname = ctx.program.functions[callee].name.as_str();
                            let call_desc = if !cname.is_empty() && !cname.starts_with('<') {
                                format!("multi-result call `{cname}`")
                            } else {
                                "a multi-result call".to_string()
                            };
                            let sibling_desc =
                                if !bad_names.is_empty() && bad_names != carried_names {
                                    let bstr = bad_names
                                        .iter()
                                        .map(|name| format!("`{name}`"))
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    format!("escaping {bstr}")
                                } else if let Some(reason) = bad_skip {
                                    match reason {
                                        CarrySkipReason::UnknownBackEdge => {
                                            "another field whose back-edge origin cannot be tracked"
                                                .to_string()
                                        }
                                        CarrySkipReason::NotOverwrittenOnBackEdge => {
                                            "another field that is not overwritten on back-edges"
                                                .to_string()
                                        }
                                        CarrySkipReason::ShiftTooDeepOrAliased => {
                                            "another aliased or shift-chained field".to_string()
                                        }
                                        CarrySkipReason::SharedMultiResultCall(_, _) => {
                                            "another escaping result".to_string()
                                        }
                                        CarrySkipReason::RingCapReached => {
                                            "another field past the carry-ring limit".to_string()
                                        }
                                    }
                                } else {
                                    "an escaping value".to_string()
                                };
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} shares {call_desc} with {sibling_desc}"
                                ),
                                "wrap per-iteration work in `with arena()`, or split the call so the escaping and reclaimed results are produced separately",
                            )
                        } else if skip_reason == Some(CarrySkipReason::ShiftTooDeepOrAliased) {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} are aliased together or form a shift chain deeper than two iterations"
                                ),
                                "wrap per-iteration work in `with arena()`, or keep at most two iterations of history in unaliased loop-carried bindings",
                            )
                        } else if skip_reason == Some(CarrySkipReason::NotOverwrittenOnBackEdge) {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} is never overwritten with a fresh value on back-edges"
                                ),
                                "wrap per-iteration work in `with arena()`, or avoid aliasing per-iteration allocations with unmodified loop-carried bindings",
                            )
                        } else if skip_reason == Some(CarrySkipReason::UnknownBackEdge) {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} receives a value on a back-edge whose origin cannot be tracked"
                                ),
                                "wrap per-iteration work in `with arena()`, or ensure the loop-carried binding is overwritten cleanly each iteration",
                            )
                        } else if skip_reason == Some(CarrySkipReason::RingCapReached) {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} exceeded the per-loop carry-ring limit"
                                ),
                                "wrap per-iteration work in `with arena()`, or group loop-carried state into fewer independent bindings",
                            )
                        } else if carried_names.len() >= 3 {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} are aliased together or form a shift chain deeper than two iterations"
                                ),
                                "wrap per-iteration work in `with arena()`, or keep at most two iterations of history in unaliased loop-carried bindings",
                            )
                        } else if let Some(callee) = callee_name {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} escapes via `{callee}`"
                                ),
                                "wrap per-iteration work in `with arena()`, or ensure the loop-carried binding is overwritten cleanly each iteration",
                            )
                        } else {
                            (
                                format!(
                                    "unbounded `loop` cannot reclaim per-iteration arena memory: loop-carried {names_str} cannot be reclaimed per iteration"
                                ),
                                "wrap per-iteration work in `with arena()`, or ensure the loop-carried binding is overwritten cleanly each iteration",
                            )
                        }
                    } else if let Some(callee) = callee_name {
                        (
                            format!(
                                "unbounded `loop` cannot reclaim per-iteration arena memory: allocation from `{callee}` escapes the iteration"
                            ),
                            "wrap per-iteration work in `with arena()`, or avoid letting per-iteration allocations escape the loop",
                        )
                    } else {
                        (
                            "unbounded `loop` cannot reclaim per-iteration arena memory: an allocation escapes the iteration into the enclosing arena".to_string(),
                            "wrap per-iteration work in `with arena()`, or avoid letting per-iteration allocations escape the loop",
                        )
                    };

                    diagnostics.push(crate::diag::Error::new(ul.pos, message).with_fix(fix));
                    break 'scan_loop;
                }
            }
        }
    }

    diagnostics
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
