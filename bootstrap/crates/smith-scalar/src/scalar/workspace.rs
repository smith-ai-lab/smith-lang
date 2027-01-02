//! Unified CPU + GPU static workspace planner.
//!
//! Whenever a set of allocations has a statically known byte size and a
//! bounded lifetime (a function body, a loop iteration, or a GPU compute
//! graph inside `std.gpu.run`), this module computes their live intervals and
//! packs non-overlapping allocations into **one** pre-allocated workspace at
//! compile-time static byte offsets so peak workspace bytes equals the maximum
//! live cut rather than the sum of all intermediates:
//!
//! - **Shared planner (`plan_workspace`)**: interval liveness + aligned
//!   offset coloring used identically by both CPU scalar IR and GPU compute
//!   graph lowering.
//! - **CPU backing (`plan_cpu_workspaces`)**: runs before `handler::install`
//!   lowers `System::Allocate` into region stack calls.
//!   - For statically-sized, non-escaping allocations inside a natural loop,
//!     packs them into a single workspace slab hoisted into a loop preheader
//!     so every iteration reuses the same slab at compile-time offsets with
//!     zero per-iteration `System::Allocate` / `<stack_take>` calls.
//!   - For statically-sized, non-escaping multi-stage pipelines in a function
//!     body where interval reuse reduces peak bytes, packs them into one
//!     workspace slab at their common dominator.
//! - **GPU backing**: `check::to_scalar::for_arrays` invokes `plan_workspace`
//!   with [`GPU_WORKSPACE_ALIGN`] for pure intermediate buffers in
//!   `std.gpu.run` / `std.gpu.run_f16`, allocating a single workspace
//!   `MTLBuffer` / `VkBuffer` (recycled through the Slice 2 buffer pool) and
//!   binding each intermediate at its planned static byte offset.
//! - **Dynamic data (`str`, `List`, SQL rows, JSON)** remains on Smith's
//!   scoped arenas and owned freelist allocator untouched.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};

use super::escape::{self, CallSummaries, DomTree, NaturalLoop};
use super::{
    Binary, Bits, Block, Constant, End, Function, Instruction, Jump, Op, Place, Program, System,
    Type, Value,
};

/// Minimum byte alignment for CPU static workspaces (128-bit SIMD vectors).
pub const CPU_WORKSPACE_ALIGN: u64 = 16;

/// Minimum byte alignment for GPU static workspaces.
/// Satisfies both Metal buffer offset alignment and Vulkan's worst-case
/// `minStorageBufferOffsetAlignment <= 256` across all conformant GPUs.
pub const GPU_WORKSPACE_ALIGN: u64 = 256;

/// Upper bound on a single statically-planned CPU workspace allocation
/// (512 MiB) to avoid integer overflow in offset arithmetic.
const MAX_STATIC_ALLOC_BYTES: u64 = 512 * 1024 * 1024;

/// A statically-sized, bounded-lifetime buffer request in a CPU or GPU scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceAlloc {
    /// Caller-supplied identifier (e.g. instruction index, binding, or stage id).
    pub id: usize,
    /// Required byte size (must be > 0).
    pub size: u64,
    /// Required byte alignment (rounded up to a power of two >= 1).
    pub align: u64,
    /// Inclusive start of the live interval in linearized execution order.
    pub start: usize,
    /// Inclusive end of the live interval in linearized execution order.
    pub end: usize,
}

/// Result of [`plan_workspace`]: compile-time static byte offsets and peak
/// memory statistics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspacePlan {
    /// Planned static byte offset for each input allocation (same order as input).
    pub offsets: Vec<u64>,
    /// Peak workspace byte size required (aligned up to `max_align`).
    pub peak_bytes: u64,
    /// Sum of individual allocation sizes (without interval reuse).
    pub total_bytes: u64,
    /// Maximum simultaneously live bytes across all points (the max live cut).
    pub max_live_bytes: u64,
    /// Maximum normalized alignment across all allocations.
    pub max_align: u64,
}

/// Summary statistics returned by [`plan_cpu_workspaces`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuWorkspaceStats {
    /// Number of natural loops whose static scratch buffers were hoisted into a
    /// preheader workspace slab.
    pub loops_hoisted: usize,
    /// Number of function bodies whose non-overlapping static buffers were
    /// packed into a single workspace slab.
    pub functions_packed: usize,
    /// Total individual `System::Allocate` instructions replaced by static
    /// workspace offsets.
    pub allocs_eliminated: usize,
    /// Sum of individual allocation byte sizes before packing.
    pub total_bytes_before: u64,
    /// Sum of planned peak workspace byte sizes after packing.
    pub peak_bytes_after: u64,
}

/// Packs statically-sized, bounded-lifetime allocations into one contiguous
/// workspace using interval liveness and aligned lowest-offset coloring.
///
/// Two intervals `[s1, e1]` and `[s2, e2]` are treated as closed intervals
/// that conflict whenever `s1 <= e2 && s2 <= e1` (so a stage that reads an
/// input buffer at point `t` while writing an output buffer at point `t` never
/// aliases the two buffers).
fn normalize_align(align: u64) -> u64 {
    align
        .max(1)
        .checked_next_power_of_two()
        .unwrap_or(1u64 << 63)
}

pub fn plan_workspace(allocs: &[WorkspaceAlloc]) -> WorkspacePlan {
    if allocs.is_empty() {
        return WorkspacePlan {
            offsets: Vec::new(),
            peak_bytes: 0,
            total_bytes: 0,
            max_live_bytes: 0,
            max_align: 1,
        };
    }

    let aligns: Vec<u64> = allocs.iter().map(|a| normalize_align(a.align)).collect();
    let max_align = aligns.iter().copied().max().unwrap_or(1);
    let total_bytes: u64 = allocs
        .iter()
        .fold(0u64, |acc, a| acc.saturating_add(a.size));

    // Exact maximum live cut across all interval endpoints.
    let mut events: Vec<(usize, i8, u64)> = Vec::with_capacity(allocs.len() * 2);
    for a in allocs {
        let (s, e) = if a.start <= a.end {
            (a.start, a.end)
        } else {
            (a.end, a.start)
        };
        // Closed intervals: starts (0) before ends (1) at the same point `t`.
        events.push((s, 0, a.size));
        events.push((e, 1, a.size));
    }
    events.sort_unstable_by_key(|&(t, kind, _)| (t, kind));
    let mut cur_live = 0u64;
    let mut max_live_bytes = 0u64;
    for &(_, kind, size) in &events {
        if kind == 0 {
            cur_live = cur_live.saturating_add(size);
            if cur_live > max_live_bytes {
                max_live_bytes = cur_live;
            }
        } else {
            cur_live = cur_live.saturating_sub(size);
        }
    }

    // Order by start ascending, then largest size first so big buffers anchor
    // cleanly at low aligned offsets before smaller buffers fill gaps.
    let mut order: Vec<usize> = (0..allocs.len()).collect();
    order.sort_unstable_by_key(|&idx| {
        let a = allocs[idx];
        let (s, e) = if a.start <= a.end {
            (a.start, a.end)
        } else {
            (a.end, a.start)
        };
        (s, Reverse(a.size), e, idx)
    });

    let mut offsets = vec![0u64; allocs.len()];
    // Placed entries: (alloc_index, byte_offset, byte_end).
    let mut placed: Vec<(usize, u64, u64)> = Vec::with_capacity(allocs.len());
    let mut conflicts: Vec<(u64, u64)> = Vec::new();
    let mut raw_peak = 0u64;

    for idx in order {
        let cur = allocs[idx];
        let align = aligns[idx];
        let (cs, ce) = if cur.start <= cur.end {
            (cur.start, cur.end)
        } else {
            (cur.end, cur.start)
        };

        conflicts.clear();
        for &(other_idx, poff, pend) in &placed {
            let other = allocs[other_idx];
            let (os, oe) = if other.start <= other.end {
                (other.start, other.end)
            } else {
                (other.end, other.start)
            };
            if os <= ce && cs <= oe {
                conflicts.push((poff, pend));
            }
        }
        conflicts.sort_unstable_by_key(|&(poff, pend)| (poff, pend));

        let mut candidate = 0u64;
        for &(poff, pend) in &conflicts {
            let aligned = candidate.next_multiple_of(align);
            if aligned.saturating_add(cur.size) <= poff {
                candidate = aligned;
                break;
            }
            if pend > candidate {
                candidate = pend;
            }
        }
        let offset = candidate.next_multiple_of(align);
        let end_byte = offset.saturating_add(cur.size);
        offsets[idx] = offset;
        placed.push((idx, offset, end_byte));
        if end_byte > raw_peak {
            raw_peak = end_byte;
        }
    }

    let peak_bytes = if raw_peak == 0 {
        0
    } else {
        raw_peak.next_multiple_of(max_align)
    };

    WorkspacePlan {
        offsets,
        peak_bytes,
        total_bytes,
        max_live_bytes,
        max_align,
    }
}

/// Verifies that every planned offset respects alignment, fits within
/// `plan.peak_bytes`, and never overlaps a concurrently live allocation.
pub fn verify_workspace_plan(
    allocs: &[WorkspaceAlloc],
    plan: &WorkspacePlan,
) -> Result<(), String> {
    if allocs.len() != plan.offsets.len() {
        return Err(format!(
            "offset count {} does not match allocation count {}",
            plan.offsets.len(),
            allocs.len()
        ));
    }
    for (i, a) in allocs.iter().enumerate() {
        let align = normalize_align(a.align);
        let off = plan.offsets[i];
        if !off.is_multiple_of(align) {
            return Err(format!(
                "alloc {} offset {} is not aligned to {}",
                a.id, off, align
            ));
        }
        if off.saturating_add(a.size) > plan.peak_bytes {
            return Err(format!(
                "alloc {} range [{}..{}) exceeds peak_bytes {}",
                a.id,
                off,
                off.saturating_add(a.size),
                plan.peak_bytes
            ));
        }
    }
    for (i, a) in allocs.iter().enumerate() {
        let (s1, e1) = if a.start <= a.end {
            (a.start, a.end)
        } else {
            (a.end, a.start)
        };
        let o1 = plan.offsets[i];
        let end1 = o1.saturating_add(a.size);
        for (j, b) in allocs.iter().enumerate().skip(i + 1) {
            let (s2, e2) = if b.start <= b.end {
                (b.start, b.end)
            } else {
                (b.end, b.start)
            };
            if s1 <= e2 && s2 <= e1 {
                let o2 = plan.offsets[j];
                let end2 = o2.saturating_add(b.size);
                if o1 < end2 && o2 < end1 {
                    return Err(format!(
                        "concurrent allocs {} ([{}..{}]) and {} ([{}..{}]) overlap in memory ([{}..{}) vs [{}..{}))",
                        a.id, s1, e1, b.id, s2, e2, o1, end1, o2, end2
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Plans static CPU workspaces across all non-poll, non-runtime functions in
/// `program` before `handler::install` lowers `System::Allocate` into region
/// stack calls.
///
/// - For each natural loop (innermost to outermost), packs all statically-sized,
///   loop-local non-escaping `System::Allocate(const_size)` calls into a single
///   workspace slab hoisted to a preheader block before the loop.
/// - For function-level non-loop allocations at arena depth 0, packs
///   non-overlapping statically-sized buffers into a single workspace slab when
///   interval reuse reduces peak bytes (`peak_bytes < total_bytes`).
pub fn plan_cpu_workspaces(
    program: &mut Program,
    forced: &[bool],
    tasks: bool,
    summaries: &CallSummaries,
    allocates_fn: &[bool],
) -> CpuWorkspaceStats {
    let mut stats = CpuWorkspaceStats::default();
    for (f, &is_forced) in program.functions.iter_mut().zip(forced.iter()) {
        if is_forced {
            continue;
        }
        if f.blocks.is_empty() || f.name.starts_with('<') {
            continue;
        }
        // Quick skip: functions with no System::Allocate have nothing to plan.
        let has_alloc = f.blocks.iter().any(|b| {
            b.instructions.iter().any(|i| {
                matches!(
                    i.op,
                    Op::System {
                        call: System::Allocate,
                        ..
                    }
                )
            })
        });
        if !has_alloc {
            continue;
        }
        plan_cpu_function(f, tasks, summaries, allocates_fn, &mut stats);
    }
    stats
}

struct CpuCandidate {
    block: usize,
    inst: usize,
    val: Value,
    size: u64,
    derived: HashSet<Value>,
}

fn plan_cpu_function(
    f: &mut Function,
    tasks: bool,
    summaries: &CallSummaries,
    allocates_fn: &[bool],
    stats: &mut CpuWorkspaceStats,
) {
    let mut regioned = escape::regioned_if(f, tasks);
    let mut given = escape::given_back_with(f, tasks, Some(summaries), &|idx| allocates_fn[idx]);
    let (mut loops, _dom) = escape::natural_loops(f);

    // Process natural loops from innermost to outermost so a workspace hoisted
    // into an inner loop's preheader can itself be packed/hoisted by an
    // enclosing outer loop.
    loops.sort_by_key(|l| l.blocks.len());

    let mut loop_idx = 0;
    while loop_idx < loops.len() {
        let header = loops[loop_idx].header;
        let loop_blocks: HashSet<usize> = loops[loop_idx].blocks.iter().copied().collect();

        if header != 0 && !loop_blocks.is_empty() {
            let outside_preds = outside_predecessors(f, header, &loop_blocks);
            if !outside_preds.is_empty() {
                // Never hoist allocations that live inside a strict inner loop:
                // inner-loop-local allocations were already hoisted into their
                // inner loop's preheader (outside `il`, inside `L`), while any
                // allocation remaining inside `il` is loop-carried across
                // `il.header` and must not be aliased into `L`'s preheader.
                let inner_loop_blocks: HashSet<usize> = loops[..loop_idx]
                    .iter()
                    .filter(|il| {
                        il.header != header && il.blocks.iter().all(|b| loop_blocks.contains(b))
                    })
                    .flat_map(|il| il.blocks.iter().copied())
                    .collect();
                let const_ints = collect_const_ints(f);
                let cold_blocks = collect_cold_blocks(f);
                let candidates = collect_scope_candidates(
                    f,
                    &const_ints,
                    &cold_blocks,
                    &given,
                    &regioned,
                    summaries,
                    Some((header, &loop_blocks, &inner_loop_blocks)),
                    None,
                );
                if !candidates.is_empty() {
                    // Build RPO program points within `loop_blocks`.
                    let (rpo, inst_point, block_max_point) =
                        rpo_points_in_scope(f, header, &loop_blocks);
                    let rpo_set: HashSet<usize> = rpo.iter().copied().collect();
                    let inner_loops: Vec<&NaturalLoop> = loops[..loop_idx]
                        .iter()
                        .filter(|il| il.blocks.iter().all(|b| rpo_set.contains(b)))
                        .collect();

                    let allocs = build_interval_allocs(
                        f,
                        &candidates,
                        &inst_point,
                        &block_max_point,
                        &inner_loops,
                        CPU_WORKSPACE_ALIGN,
                    );
                    let plan = plan_workspace(&allocs);
                    debug_assert!(verify_workspace_plan(&allocs, &plan).is_ok());

                    if plan.peak_bytes > 0 {
                        let preheader =
                            insert_loop_preheader(f, header, &outside_preds, plan.peak_bytes);
                        let ws_base = preheader.1;
                        let preheader_blk = preheader.0;

                        replace_allocs_with_offsets(f, &candidates, &plan.offsets, ws_base);

                        // Enclosing outer loops that contain `header` also
                        // contain the newly created `preheader_blk`.
                        for outer in &mut loops[(loop_idx + 1)..] {
                            if outer.blocks.contains(&header)
                                && !outer.blocks.contains(&preheader_blk)
                            {
                                outer.blocks.push(preheader_blk);
                            }
                        }

                        // Refresh `regioned` and `given` for the newly added
                        // preheader/offset `Value` IDs before processing
                        // subsequent or enclosing loops.
                        regioned = escape::regioned_if(f, tasks);
                        given = escape::given_back_with(f, tasks, Some(summaries), &|idx| {
                            allocates_fn[idx]
                        });

                        stats.loops_hoisted += 1;
                        stats.allocs_eliminated += candidates.len();
                        stats.total_bytes_before += plan.total_bytes;
                        stats.peak_bytes_after += plan.peak_bytes;
                    }
                }
            }
        }
        loop_idx += 1;
    }

    // Recompute escape & loop info for function-level packing of top-level
    // (non-loop, arena depth 0) static allocations.
    let regioned = escape::regioned_if(f, tasks);
    let given = escape::given_back_with(f, tasks, Some(summaries), &|idx| allocates_fn[idx]);
    let (loops, dom) = escape::natural_loops(f);
    let in_any_loop: HashSet<usize> = loops
        .iter()
        .flat_map(|l| l.blocks.iter().copied())
        .collect();
    let arena_depth = compute_arena_depths(f);
    let const_ints = collect_const_ints(f);
    let cold_blocks = collect_cold_blocks(f);

    let candidates = collect_scope_candidates(
        f,
        &const_ints,
        &cold_blocks,
        &given,
        &regioned,
        summaries,
        None,
        Some((&in_any_loop, &arena_depth)),
    );

    if candidates.len() >= 2 {
        let all_blocks: HashSet<usize> = (0..f.blocks.len()).collect();
        let (_rpo, inst_point, block_max_point) = rpo_points_in_scope(f, 0, &all_blocks);
        let loop_refs: Vec<&NaturalLoop> = loops.iter().collect();
        let allocs = build_interval_allocs(
            f,
            &candidates,
            &inst_point,
            &block_max_point,
            &loop_refs,
            CPU_WORKSPACE_ALIGN,
        );
        let plan = plan_workspace(&allocs);
        debug_assert!(verify_workspace_plan(&allocs, &plan).is_ok());

        // Pack function-level buffers when interval reuse strictly reduces peak
        // memory relative to separate allocations.
        if plan.peak_bytes > 0 && plan.peak_bytes < plan.total_bytes {
            let lcd = lowest_common_dominator(&dom, f.blocks.len(), &candidates);
            if !in_any_loop.contains(&lcd) && arena_depth.get(lcd).copied().unwrap_or(1) == 0 {
                let insert_at = candidates
                    .iter()
                    .filter(|c| c.block == lcd)
                    .map(|c| c.inst)
                    .min()
                    .unwrap_or(f.blocks[lcd].instructions.len());
                let ws_base = insert_workspace_alloc_at(f, lcd, insert_at, plan.peak_bytes);

                // Shift instruction indices in `lcd` for candidates at or after `insert_at`
                // because we inserted 2 instructions (`Constant`, `System::Allocate`).
                let shifted: Vec<CpuCandidate> = candidates
                    .into_iter()
                    .map(|mut c| {
                        if c.block == lcd && c.inst >= insert_at {
                            c.inst += 2;
                        }
                        c
                    })
                    .collect();

                replace_allocs_with_offsets(f, &shifted, &plan.offsets, ws_base);

                stats.functions_packed += 1;
                stats.allocs_eliminated += shifted.len();
                stats.total_bytes_before += plan.total_bytes;
                stats.peak_bytes_after += plan.peak_bytes;
            }
        }
    }
}

fn collect_const_ints(f: &Function) -> Vec<Option<u64>> {
    let mut out = vec![None; f.types.len()];
    for b in &f.blocks {
        for i in &b.instructions {
            if let Op::Constant(Constant::Int(n)) = i.op
                && let Some(&v) = i.results.first()
                && v.0 < out.len()
            {
                out[v.0] = Some(n);
            }
        }
    }
    out
}

fn collect_cold_blocks(f: &Function) -> HashSet<usize> {
    let mut cold = HashSet::new();
    for (b_idx, b) in f.blocks.iter().enumerate() {
        let ends_fatal = b.instructions.iter().any(|i| {
            matches!(
                i.op,
                Op::System {
                    call: System::Fail | System::Exit,
                    ..
                }
            )
        });
        if ends_fatal {
            cold.insert(b_idx);
        }
    }
    cold
}

fn compute_arena_depths(f: &Function) -> Vec<usize> {
    let mut depth = vec![0usize; f.blocks.len()];
    let mut visited = vec![false; f.blocks.len()];
    let mut queue = VecDeque::new();
    if !f.blocks.is_empty() {
        visited[0] = true;
        queue.push_back((0usize, 0usize));
    }
    while let Some((b_idx, d_in)) = queue.pop_front() {
        depth[b_idx] = d_in;
        let mut d = d_in;
        for i in &f.blocks[b_idx].instructions {
            match i.op {
                Op::System {
                    call: System::ArenaOpen,
                    ..
                } => d += 1,
                Op::System {
                    call: System::ArenaClose,
                    ..
                } => d = d.saturating_sub(1),
                _ => {}
            }
        }
        for j in f.blocks[b_idx].end.jumps() {
            if j.block < f.blocks.len() && !visited[j.block] {
                visited[j.block] = true;
                queue.push_back((j.block, d));
            }
        }
    }
    depth
}

fn outside_predecessors(f: &Function, header: usize, loop_blocks: &HashSet<usize>) -> Vec<usize> {
    let mut preds = Vec::new();
    for (b_idx, b) in f.blocks.iter().enumerate() {
        if loop_blocks.contains(&b_idx) {
            continue;
        }
        if b.end.jumps().iter().any(|j| j.block == header) {
            preds.push(b_idx);
        }
    }
    preds
}

#[allow(clippy::too_many_arguments)]
fn collect_scope_candidates(
    f: &Function,
    const_ints: &[Option<u64>],
    cold_blocks: &HashSet<usize>,
    given: &[bool],
    regioned: &escape::Regioned,
    summaries: &CallSummaries,
    loop_scope: Option<(usize, &HashSet<usize>, &HashSet<usize>)>,
    fn_filter: Option<(&HashSet<usize>, &[usize])>,
) -> Vec<CpuCandidate> {
    let mut candidates = Vec::new();
    let null_vals: HashSet<Value> = f
        .blocks
        .iter()
        .flat_map(|b| b.instructions.iter())
        .filter_map(|i| match i.op {
            Op::Constant(Constant::Null) => i.results.first().copied(),
            _ => None,
        })
        .collect();
    let trace_loop_scope = loop_scope.map(|(h, lb, _)| (h, lb));

    for (b_idx, block) in f.blocks.iter().enumerate() {
        if cold_blocks.contains(&b_idx) {
            continue;
        }
        if let Some((_, lblocks, inner_blocks)) = loop_scope {
            if !lblocks.contains(&b_idx) || inner_blocks.contains(&b_idx) {
                continue;
            }
        } else if let Some((in_any_loop, arena_depth)) = fn_filter
            && (in_any_loop.contains(&b_idx) || arena_depth[b_idx] != 0)
        {
            continue;
        }

        // Track arena depth within the block for function-level candidates.
        let mut local_arena_depth = 0usize;
        for (i_idx, inst) in block.instructions.iter().enumerate() {
            match inst.op {
                Op::System {
                    call: System::ArenaOpen,
                    ..
                } => {
                    local_arena_depth += 1;
                    continue;
                }
                Op::System {
                    call: System::ArenaClose,
                    ..
                } => {
                    local_arena_depth = local_arena_depth.saturating_sub(1);
                    continue;
                }
                _ => {}
            }
            if fn_filter.is_some() && local_arena_depth != 0 {
                continue;
            }
            let Op::System {
                call: System::Allocate,
                ref args,
            } = inst.op
            else {
                continue;
            };
            let Some(&res) = inst.results.first() else {
                continue;
            };
            let Some(&sz_val) = args.first() else {
                continue;
            };
            let Some(size) = const_ints.get(sz_val.0).copied().flatten() else {
                continue;
            };
            if size == 0 || size > MAX_STATIC_ALLOC_BYTES {
                continue;
            }
            if res.0 < given.len() && given[res.0] {
                continue;
            }
            if regioned.kept(res) {
                continue;
            }

            if let Some(derived) =
                trace_non_escaping(f, res, &null_vals, summaries, trace_loop_scope)
            {
                candidates.push(CpuCandidate {
                    block: b_idx,
                    inst: i_idx,
                    val: res,
                    size,
                    derived,
                });
            }
        }
    }
    candidates
}

/// Traces all SSA values derived from `root` (pointer arithmetic, `Choose`,
/// block-parameter forwarding, and non-escaping `arg_to_result` calls).
/// Returns `Some(derived_set)` if `root` does not escape the requested scope,
/// or `None` if it might escape.
fn trace_non_escaping(
    f: &Function,
    root: Value,
    null_vals: &HashSet<Value>,
    summaries: &CallSummaries,
    loop_scope: Option<(usize, &HashSet<usize>)>,
) -> Option<HashSet<Value>> {
    let mut derived = HashSet::new();
    derived.insert(root);

    let mut changed = true;
    while changed {
        changed = false;
        for (b_idx, block) in f.blocks.iter().enumerate() {
            for inst in &block.instructions {
                let uses_derived = inst.op.operands().any(|v| derived.contains(&v));
                if !uses_derived {
                    continue;
                }
                if let Some((_, lblocks)) = loop_scope
                    && !lblocks.contains(&b_idx)
                {
                    return None;
                }
                match &inst.op {
                    Op::Load { .. } => {
                        // Reading from a derived address does not escape it.
                    }
                    Op::Store { value, .. } => {
                        // Storing a derived pointer itself into memory escapes it.
                        if derived.contains(value) {
                            return None;
                        }
                    }
                    Op::Binary {
                        op: Binary::Add,
                        a,
                        b,
                        ..
                    } => {
                        if derived.contains(b) {
                            return None;
                        }
                        if derived.contains(a)
                            && let Some(&r) = inst.results.first()
                            && derived.insert(r)
                        {
                            changed = true;
                        }
                    }
                    Op::Choose {
                        on,
                        then,
                        otherwise,
                        ..
                    } => {
                        if derived.contains(on) {
                            return None;
                        }
                        if (derived.contains(then) || derived.contains(otherwise))
                            && let Some(&r) = inst.results.first()
                            && derived.insert(r)
                        {
                            changed = true;
                        }
                    }
                    Op::Compare { a, b, .. } => {
                        // Pointer comparison against non-null could observe
                        // address identity; conservatively exclude.
                        let a_in = derived.contains(a);
                        let b_in = derived.contains(b);
                        let other_is_null =
                            (a_in && null_vals.contains(b)) || (b_in && null_vals.contains(a));
                        if !other_is_null {
                            return None;
                        }
                    }
                    Op::Call { function, args } => {
                        if summaries.is_forced(*function) {
                            return None;
                        }
                        for (arg_idx, arg) in args.iter().enumerate() {
                            if !derived.contains(arg) {
                                continue;
                            }
                            if summaries.arg_stored(*function, arg_idx) {
                                return None;
                            }
                            for (res_idx, &res) in inst.results.iter().enumerate() {
                                if summaries.arg_to_result(*function, arg_idx, res_idx)
                                    && derived.insert(res)
                                {
                                    changed = true;
                                }
                            }
                        }
                    }
                    Op::System {
                        call: System::Write(_) | System::Read | System::Entropy,
                        ..
                    } => {}
                    _ => {
                        // Any other op consuming a derived address (e.g. bitcast
                        // or unknown op) conservatively escapes.
                        return None;
                    }
                }
            }

            match &block.end {
                End::Return(vals) => {
                    if vals.iter().any(|v| derived.contains(v)) {
                        return None;
                    }
                }
                End::Jump(j) => {
                    if !propagate_jump(f, j, &mut derived, loop_scope, &mut changed) {
                        return None;
                    }
                }
                End::Switch { on, jumps } => {
                    if derived.contains(on) {
                        return None;
                    }
                    for j in jumps {
                        if !propagate_jump(f, j, &mut derived, loop_scope, &mut changed) {
                            return None;
                        }
                    }
                }
            }
        }
    }

    Some(derived)
}

fn propagate_jump(
    f: &Function,
    j: &Jump,
    derived: &mut HashSet<Value>,
    loop_scope: Option<(usize, &HashSet<usize>)>,
    changed: &mut bool,
) -> bool {
    for (idx, arg) in j.args.iter().enumerate() {
        if !derived.contains(arg) {
            continue;
        }
        if let Some((header, lblocks)) = loop_scope {
            // Crossing the back-edge to `header` or exiting the loop means
            // the allocation lives past a single iteration.
            if j.block == header || !lblocks.contains(&j.block) {
                return false;
            }
        }
        if let Some(&param) = f.blocks.get(j.block).and_then(|b| b.params.get(idx))
            && derived.insert(param)
        {
            *changed = true;
        }
    }
    true
}

/// Computes RPO over `scope_blocks` starting from `entry`, returning:
/// - `rpo`: blocks in reverse post-order
/// - `inst_point`: `(block, inst_idx) -> linear program point`
/// - `block_max_point`: `block -> maximum program point in that block`
#[allow(clippy::type_complexity)]
fn rpo_points_in_scope(
    f: &Function,
    entry: usize,
    scope_blocks: &HashSet<usize>,
) -> (
    Vec<usize>,
    HashMap<(usize, usize), usize>,
    HashMap<usize, usize>,
) {
    let mut visited = HashSet::new();
    let mut postorder = Vec::new();
    let mut stack: Vec<(usize, usize)> = vec![(entry, 0)];
    visited.insert(entry);

    while let Some((b_idx, next_edge)) = stack.last_mut() {
        let cur = *b_idx;
        let jumps = f.blocks[cur].end.jumps();
        if *next_edge < jumps.len() {
            let target = jumps[*next_edge].block;
            *next_edge += 1;
            if scope_blocks.contains(&target) && visited.insert(target) {
                stack.push((target, 0));
            }
        } else {
            postorder.push(cur);
            stack.pop();
        }
    }
    postorder.reverse();
    let rpo = postorder;

    let mut inst_point = HashMap::new();
    let mut block_max_point = HashMap::new();
    let mut pt = 0usize;
    for &b_idx in &rpo {
        let b = &f.blocks[b_idx];
        let start_pt = pt;
        for i_idx in 0..b.instructions.len() {
            inst_point.insert((b_idx, i_idx), pt);
            pt += 1;
        }
        // Terminator gets its own program point.
        let end_pt = pt;
        pt += 1;
        block_max_point.insert(b_idx, end_pt.max(start_pt));
    }

    (rpo, inst_point, block_max_point)
}

fn build_interval_allocs(
    f: &Function,
    candidates: &[CpuCandidate],
    inst_point: &HashMap<(usize, usize), usize>,
    block_max_point: &HashMap<usize, usize>,
    inner_loops: &[&NaturalLoop],
    align: u64,
) -> Vec<WorkspaceAlloc> {
    candidates
        .iter()
        .enumerate()
        .map(|(idx, c)| {
            let start = inst_point.get(&(c.block, c.inst)).copied().unwrap_or(0);
            let mut end = start;
            let mut use_blocks = HashSet::new();
            use_blocks.insert(c.block);

            for (&(b_idx, i_idx), &pt) in inst_point {
                let inst = &f.blocks[b_idx].instructions[i_idx];
                if inst.op.operands().any(|v| c.derived.contains(&v)) {
                    if pt > end {
                        end = pt;
                    }
                    use_blocks.insert(b_idx);
                }
            }
            for (&b_idx, &term_pt) in block_max_point {
                if f.blocks[b_idx]
                    .end
                    .operands()
                    .any(|v| c.derived.contains(&v))
                {
                    if term_pt > end {
                        end = term_pt;
                    }
                    use_blocks.insert(b_idx);
                }
            }

            // If `c` is defined outside an inner loop and used inside it, keep
            // `c` live across the entire inner loop's RPO range.
            for il in inner_loops {
                if !il.blocks.contains(&c.block) && il.blocks.iter().any(|b| use_blocks.contains(b))
                {
                    for &lb in &il.blocks {
                        if let Some(&mp) = block_max_point.get(&lb)
                            && mp > end
                        {
                            end = mp;
                        }
                    }
                }
            }

            WorkspaceAlloc {
                id: idx,
                size: c.size,
                align,
                start,
                end,
            }
        })
        .collect()
}

fn insert_loop_preheader(
    f: &mut Function,
    header: usize,
    outside_preds: &[usize],
    peak_bytes: u64,
) -> (usize, Value) {
    let header_param_types: Vec<Type> = f.blocks[header]
        .params
        .iter()
        .map(|p| f.types[p.0])
        .collect();
    let mut pre_params = Vec::with_capacity(header_param_types.len());
    for ty in header_param_types {
        f.types.push(ty);
        pre_params.push(Value(f.types.len() - 1));
    }

    f.types.push(Type::Int(Bits::B64));
    let sz_val = Value(f.types.len() - 1);
    f.types.push(Type::Address);
    let ws_base = Value(f.types.len() - 1);

    let preheader_idx = f.blocks.len();
    let preheader = Block {
        params: pre_params.clone(),
        instructions: vec![
            Instruction {
                results: vec![sz_val],
                op: Op::Constant(Constant::Int(peak_bytes)),
                at: Place::of("<workspace>"),
            },
            Instruction {
                results: vec![ws_base],
                op: Op::System {
                    call: System::Allocate,
                    args: vec![sz_val],
                },
                at: Place::of("<workspace>"),
            },
        ],
        end: End::Jump(Jump {
            block: header,
            args: pre_params,
        }),
    };
    f.blocks.push(preheader);

    for &pred in outside_preds {
        match &mut f.blocks[pred].end {
            End::Jump(j) => {
                if j.block == header {
                    j.block = preheader_idx;
                }
            }
            End::Switch { jumps, .. } => {
                for j in jumps {
                    if j.block == header {
                        j.block = preheader_idx;
                    }
                }
            }
            End::Return(_) => {}
        }
    }

    (preheader_idx, ws_base)
}

fn insert_workspace_alloc_at(
    f: &mut Function,
    block: usize,
    insert_at: usize,
    peak_bytes: u64,
) -> Value {
    f.types.push(Type::Int(Bits::B64));
    let sz_val = Value(f.types.len() - 1);
    f.types.push(Type::Address);
    let ws_base = Value(f.types.len() - 1);

    let insts = &mut f.blocks[block].instructions;
    insts.insert(
        insert_at,
        Instruction {
            results: vec![ws_base],
            op: Op::System {
                call: System::Allocate,
                args: vec![sz_val],
            },
            at: Place::of("<workspace>"),
        },
    );
    insts.insert(
        insert_at,
        Instruction {
            results: vec![sz_val],
            op: Op::Constant(Constant::Int(peak_bytes)),
            at: Place::of("<workspace>"),
        },
    );
    ws_base
}

fn replace_allocs_with_offsets(
    f: &mut Function,
    candidates: &[CpuCandidate],
    offsets: &[u64],
    ws_base: Value,
) {
    // Group replacements by block and apply in descending instruction index
    // order so earlier insertions do not shift remaining indices.
    let mut by_block: HashMap<usize, Vec<(usize, Value, u64)>> = HashMap::new();
    for (c, &off) in candidates.iter().zip(offsets.iter()) {
        by_block
            .entry(c.block)
            .or_default()
            .push((c.inst, c.val, off));
    }
    for (b_idx, mut reps) in by_block {
        reps.sort_unstable_by_key(|&(i_idx, _, _)| Reverse(i_idx));
        for (i_idx, res_val, off) in reps {
            f.types.push(Type::Int(Bits::B64));
            let off_val = Value(f.types.len() - 1);
            let at = f.blocks[b_idx].instructions[i_idx].at;
            f.blocks[b_idx].instructions[i_idx] = Instruction {
                results: vec![res_val],
                op: Op::Binary {
                    op: Binary::Add,
                    a: ws_base,
                    b: off_val,
                    secret: false,
                },
                at,
            };
            f.blocks[b_idx].instructions.insert(
                i_idx,
                Instruction {
                    results: vec![off_val],
                    op: Op::Constant(Constant::Int(off)),
                    at,
                },
            );
        }
    }
}

fn lowest_common_dominator(dom: &DomTree, num_blocks: usize, candidates: &[CpuCandidate]) -> usize {
    let mut cur = candidates[0].block;
    for c in &candidates[1..] {
        while !dom.dominates(cur, c.block) {
            if cur == 0 {
                return 0;
            }
            cur = dom_parent(dom, num_blocks, cur);
        }
    }
    cur
}

fn dom_parent(dom: &DomTree, num_blocks: usize, block: usize) -> usize {
    // Walk immediate dominator using `DomTree::dominates` (strict dominator
    // that is dominated by every other strict dominator).
    let mut best = 0usize;
    for candidate in 0..num_blocks {
        if candidate != block && dom.dominates(candidate, block) && dom.dominates(best, candidate) {
            best = candidate;
        }
    }
    best
}
