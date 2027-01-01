//! Automatic per-iteration loop scratch reclamation and overwritten
//! loop-carried `mut` storage reclamation (`#1932`):
//! - Iteration-local temporaries (`str`, `List`, and boxed arrays) allocated
//!   inside a `loop` without `with arena()` are reclaimed at every back-edge
//!   and loop exit, even when other values in the same loop escape the round.
//! - Loop-carried `mut` variables overwritten on later rounds (direct
//!   overwrites, conditional overwrites, and 1-step shift registers) reclaim
//!   or reuse their dead previous storage in bounded memory.
//! - Values that escape a loop (kept across conditional branches, accumulated
//!   in an outer `List`, returned after `break`, or chained in a recursive
//!   structure) remain valid and uncorrupted under poison-on-free checking and
//!   across every runnable target.

use smith::scalar::{self, handler};
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;
use crate::clock::output_within;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "loop_temporaries_reclaim_in_bounded_memory_without_with_arena",
        loop_temporaries_reclaim_in_bounded_memory_without_with_arena,
    ),
    (
        "overwritten_loop_carried_muts_reclaim_in_bounded_memory",
        overwritten_loop_carried_muts_reclaim_in_bounded_memory,
    ),
    (
        "escaping_loop_values_remain_intact_under_reclamation",
        escaping_loop_values_remain_intact_under_reclamation,
    ),
    (
        "nested_loops_and_early_exits_reclaim_without_corruption",
        nested_loops_and_early_exits_reclaim_without_corruption,
    ),
    (
        "nested_loops_and_early_exits_escaping_carry_ring_into_outer_releasing_loop",
        nested_loops_and_early_exits_escaping_carry_ring_into_outer_releasing_loop,
    ),
    (
        "overwritten_loop_carried_muts_conditional_depth2_shift_does_not_uaf",
        overwritten_loop_carried_muts_conditional_depth2_shift_does_not_uaf,
    ),
    (
        "escaping_loop_values_option_str_aliased_from_helper_does_not_uaf",
        escaping_loop_values_option_str_aliased_from_helper_does_not_uaf,
    ),
    (
        "loop_with_readonly_copy_helper_and_match_break_reclaims",
        loop_with_readonly_copy_helper_and_match_break_reclaims,
    ),
    (
        "conditional_carry_ring_with_entry_root_and_struct_array_index_reclaims",
        conditional_carry_ring_with_entry_root_and_struct_array_index_reclaims,
    ),
    (
        "transitive_store_through_callee_into_outer_container_does_not_uaf",
        transitive_store_through_callee_into_outer_container_does_not_uaf,
    ),
    (
        "constant_first_param_in_mutated_arg_group_does_not_uaf",
        constant_first_param_in_mutated_arg_group_does_not_uaf,
    ),
    (
        "callee_mutating_container_loaded_from_local_box_does_not_uaf",
        callee_mutating_container_loaded_from_local_box_does_not_uaf,
    ),
    (
        "unbounded_loop_unreclaimed_allocations_emit_diagnostic_naming_binding",
        unbounded_loop_unreclaimed_allocations_emit_diagnostic_naming_binding,
    ),
    (
        "bounded_reclaiming_and_accumulating_loops_emit_zero_arena_warnings",
        bounded_reclaiming_and_accumulating_loops_emit_zero_arena_warnings,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "loop_reclamation_matches_evaluator_on_every_runnable_target",
        loop_reclamation_matches_evaluator_on_every_runnable_target,
    ),
    (
        "large_multimegabyte_arrays_in_loop_run_cleanly_on_host",
        large_multimegabyte_arrays_in_loop_run_cleanly_on_host,
    ),
];

/// Lowers `source`, checks well-formedness, runs both plain and poisoned
/// (`poison_freed` + freed-frame checking), and returns `(stdout, peak_bytes)`.
fn run_checked(source: &str) -> (Vec<u8>, usize) {
    let mut program = lower(source.as_bytes())
        .unwrap_or_else(|e| panic!("failed to compile:\n{e:?}\n--- source ---\n{source}"));
    assert_eq!(
        scalar::check(&program),
        Ok(()),
        "malformed IR for:\n{source}"
    );
    let (plain, peak) = scalar::run_peak_memory(&program, usize::MAX);
    assert_eq!(plain.status, 0, "plain run failed for:\n{source}");
    let passed = scalar::passes(&program);
    assert_eq!(
        scalar::run(&passed).stdout,
        plain.stdout,
        "passes output differed for:\n{source}"
    );
    handler::poison_freed(&mut program);
    assert_eq!(scalar::check(&program), Ok(()));
    let (poisoned, _) = scalar::run_poisoning_freed_frames(&program, usize::MAX);
    assert_eq!(poisoned.status, 0, "poisoned run failed for:\n{source}");
    assert_eq!(
        poisoned.stdout, plain.stdout,
        "poisoned output differed for:\n{source}"
    );
    (plain.stdout, peak)
}

/// Temporary strings, `List`s, and boxed arrays allocated inside a loop without
/// `with arena()` stay in bounded constant peak memory across 10x more rounds,
/// even when the loop also updates a carried `mut`.
fn loop_temporaries_reclaim_in_bounded_memory_without_with_arena() {
    let make = |n: usize| {
        format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn make_box(seed: f32) -> [4, 4, 2]f32 <Alloc> {{
  for i, j, k {{ seed + float(i) + float(j) + float(k) }}
}}

fn sum_box(b: [4, 4, 2]f32) -> f32 {{
  b[0, 0, 0] + b[3, 3, 1]
}}

fn main() <Console, Alloc> {{
  mut acc: u64 = 0
  mut last_s: str = "init"
  loop i in 0..{n} {{
    tmp_s = "temporary_payload_{{i}}_padding_0123456789"
    mut tmp_xs: List[u64] = []
    push(mut tmp_xs, i)
    push(mut tmp_xs, wrapping_add(i, 1))
    tmp_arr = make_box(float(i))
    _v = sum_box(tmp_arr)
    acc = wrapping_add(acc, wrapping_add(tmp_s.size, tmp_xs.size))
    last_s = "carried_{{i}}"
  }}
  print("{{acc}} {{last_s}}")
}}
"#
        )
    };
    let (out_small, peak_small) = run_checked(&make(10));
    let (out_large, peak_large) = run_checked(&make(80));
    assert!(
        String::from_utf8_lossy(&out_small).contains("carried_9"),
        "unexpected small output: {:?}",
        String::from_utf8_lossy(&out_small)
    );
    assert!(
        String::from_utf8_lossy(&out_large).contains("carried_79"),
        "unexpected large output: {:?}",
        String::from_utf8_lossy(&out_large)
    );
    assert_eq!(
        peak_small, peak_large,
        "peak memory grew with iterations: 10 rounds = {peak_small} B, 80 rounds = {peak_large} B"
    );
}

/// Overwritten loop-carried `mut` variables holding `str`, `List`, and boxed
/// arrays — including conditional overwrites and 1-step shift registers
/// (`prev = cur; cur = fresh`) — stay in bounded constant peak memory.
fn overwritten_loop_carried_muts_reclaim_in_bounded_memory() {
    let make = |n: usize| {
        format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn next_frame(prev: [4, 4, 2]f32, step: u64) -> [4, 4, 2]f32 <Alloc> {{
  base = prev[0, 0, 0] * 0.0 + float(step)
  for i, j, k {{ base + float(i) + float(j) + float(k) }}
}}

fn make_list(step: u64) -> List[u64] <Alloc> {{
  mut xs: List[u64] = []
  loop j in 0..4 {{
    push(mut xs, wrapping_add(step, j))
  }}
  xs
}}

fn main() <Console, Alloc> {{
  mut frame: [4, 4, 2]f32 = for _i, _j, _k {{ 0.0 }}
  mut prev_s: str = "init_prev"
  mut cur_s: str = "init_cur"
  mut xs: List[u64] = []
  loop i in 0..{n} {{
    frame = next_frame(frame, i)
    xs = make_list(i)
    if i % 2 == 0 {{
      prev_s = cur_s
      cur_s = "even_step_{{i}}_payload_0123456789"
    }}
  }}
  print("{{prev_s}}|{{cur_s}}|{{xs.size}}|{{frame[0, 0, 0]}}")
}}
"#
        )
    };
    let (out_small, peak_small) = run_checked(&make(10));
    let (out_large, peak_large) = run_checked(&make(80));
    assert!(
        String::from_utf8_lossy(&out_small)
            .starts_with("even_step_6_payload_0123456789|even_step_8_payload_0123456789|4|"),
        "unexpected small output: {:?}",
        String::from_utf8_lossy(&out_small)
    );
    assert!(
        String::from_utf8_lossy(&out_large)
            .starts_with("even_step_76_payload_0123456789|even_step_78_payload_0123456789|4|"),
        "unexpected large output: {:?}",
        String::from_utf8_lossy(&out_large)
    );
    assert_eq!(
        peak_small, peak_large,
        "peak memory grew with overwritten muts: 10 rounds = {peak_small} B, 80 rounds = {peak_large} B"
    );
}

/// Values that escape a loop — returned after `break`, accumulated in an outer
/// `List[str]`, or retained in a `mut` across conditional branches while
/// another `mut` is overwritten every round — remain valid and uncorrupted.
fn escaping_loop_values_remain_intact_under_reclamation() {
    let source = r#"use std.console (Console, print)
use std.list (push)

fn find_after_break() -> str <Alloc> {
  mut best: str = "none"
  loop i in 0..40 {
    _scratch = "discarded_{i}_0123456789"
    best = "best_{i}"
    if i == 25 {
      break
    }
  }
  best
}

fn main() <Console, Alloc> {
  found = find_after_break()
  mut history: List[str] = []
  mut kept: str = "init"
  mut fast: str = "init"
  loop i in 0..60 {
    _tmp = "tmp_{i}_abcdefghijklmnopqrstuvwxyz"
    fast = "fast_{i}"
    if i == 10 {
      kept = "kept_{i}"
    }
    if i % 15 == 0 {
      push(mut history, "hist_{i}")
    }
  }
  if history.size == 4 {
    print("{found}|{kept}|{fast}|{history.size}|{history[0]}|{history[3]}")
  }
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "best_25|kept_10|fast_59|4|hist_0|hist_45\n"
    );
}

/// Nested loops, conditional skips, `break`, early `return`, and `with arena()`
/// inside loops compose cleanly without corrupting live values.
fn nested_loops_and_early_exits_reclaim_without_corruption() {
    let source = r#"use std.alloc (arena)
use std.console (Console, print)
use std.int (wrapping_add)

fn early_return_from_loop(target: u64) -> str <Alloc> {
  mut cur: str = "none"
  loop i in 0..30 {
    cur = "row_{i}"
    if i == target {
      return cur
    }
  }
  cur
}

fn main() <Console, Alloc> {
  mut outer: str = "start"
  mut total: u64 = 0
  loop i in 0..10 {
    mut inner: str = "inner_init"
    loop j in 0..10 {
      if j != 3 {
        inner = "cell_{i}_{j}"
      }
      if j == 7 {
        break
      }
    }
    outer = inner
    with arena()
    scoped = "scoped_{i}_{outer}"
    total = wrapping_add(total, scoped.size)
  }
  ret = early_return_from_loop(12)
  print("{outer}|{ret}|{total}")
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(String::from_utf8_lossy(&stdout), "cell_9_7|row_12|170\n");
}

/// Regression test (Finding 1): an inner loop's `CarryRing` escaping into an
/// outer releasing loop's carried `mut` (`kept = inner`) must move into
/// `results` rather than `temporaries`, so the outer loop's `release_above`
/// does not free `kept` while live.
fn nested_loops_and_early_exits_escaping_carry_ring_into_outer_releasing_loop() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)

fn main() <Console, Alloc> {
  mut kept: str = "init"
  mut acc: u64 = 0
  loop i in 0..8 {
    tmp = "outer_tmp_{i}_0123456789"
    acc = wrapping_add(acc, tmp.size)
    mut inner: str = "inner_init"
    loop j in 0..6 {
      inner = "inner_{i}_{j}_payload"
    }
    if i == 2 {
      kept = inner
    }
  }
  print("{kept}|{acc}")
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(String::from_utf8_lossy(&stdout), "inner_2_5_payload|176\n");
}

/// Regression test (Finding 2): a 3-slot shift register where `prev` is only
/// conditionally shifted (`if i == 1 { prev = cur }`) while `cur` updates every
/// round must NOT rotate and free slot 2 when `prev` did not shift.
fn overwritten_loop_carried_muts_conditional_depth2_shift_does_not_uaf() {
    let source = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  mut prev: str = "p0"
  mut cur: str = "c0"
  loop i in 0..12 {
    if i == 1 {
      prev = cur
    }
    cur = "gen_{i}_payload_0123456789"
  }
  mut prev2: str = "p0"
  mut cur2: str = "c0"
  loop i in 0..12 {
    if i == 1 or i == 5 {
      prev2 = cur2
    }
    cur2 = "gen2_{i}_payload_0123456789"
  }
  print("{prev}|{cur}|{prev2}|{cur2}")
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "gen_0_payload_0123456789|gen_11_payload_0123456789|gen2_4_payload_0123456789|gen2_11_payload_0123456789\n"
    );
}

/// Regression test (Findings 3 & 4): a loop-carried `Option[str]` populated
/// via a multi-result helper function aliasing an overwritten `str` must not
/// be freed while live.
fn escaping_loop_values_option_str_aliased_from_helper_does_not_uaf() {
    let source = r#"use std.console (Console, print)

fn make_pair(i: u64, keep: bool) -> (str, Option[str]) <Alloc> {
  s = "val_{i}_payload_0123456789"
  if keep {
    (s, .some(s))
  } else {
    (s, .none)
  }
}

fn main() <Console, Alloc> {
  mut cur: str = "init"
  mut saved: Option[str] = .none
  loop i in 0..12 {
    (next, maybe) = make_pair(i, i == 2)
    cur = next
    match maybe {
      .some(v) { saved = .some(v) }
      .none {}
    }
  }
  saved_s = match saved {
    .some(v) { v }
    .none { "missing" }
  }
  print("{saved_s}|{cur}")
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "val_2_payload_0123456789|val_11_payload_0123456789\n"
    );
}

/// Verifies loop reclamation produces identical output to the evaluator on
/// every runnable backend target.
fn loop_reclamation_matches_evaluator_on_every_runnable_target() {
    let source = r#"use std.console (Console, print)
use std.list (push)

fn main() <Console, Alloc> {
  mut prev: str = "p0"
  mut cur: str = "c0"
  mut kept: List[str] = []
  loop i in 0..50 {
    _tmp = "scratch_{i}_0123456789"
    if i % 3 == 0 {
      prev = cur
      cur = "gen_{i}"
    }
    if i == 10 or i == 40 {
      push(mut kept, "keep_{i}")
    }
  }
  if kept.size == 2 {
    print("{prev}|{cur}|{kept[0]}|{kept[1]}")
  }
}
"#;
    let program = lower(source.as_bytes()).expect("compiles");
    let said = scalar::run(&scalar::passes(&program));
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "gen_45|gen_48|keep_10|keep_40\n"
    );
    for &target in &runnable() {
        runs_as(source.as_bytes(), target, &said);
    }
}

/// Compiles and runs a native program with real multi-megabyte arrays
/// (`[480, 640, 3]f32` = 3.69 MB and `[560, 1280, 4]u8` = 2.87 MB) across 80
/// iterations (would leak > 500 MB if unreclaimed) and verifies clean exit and
/// exact checksum.
fn large_multimegabyte_arrays_in_loop_run_cleanly_on_host() {
    let Some(target) = Target::host() else {
        return;
    };
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)

fn make_frame(val: f32) -> [480, 640, 3]f32 <Alloc> {
  for _i, _j, _k { val }
}

fn make_hud(val: u8) -> [560, 1280, 4]u8 <Alloc> {
  for _i, _j, _k { val }
}

fn main() <Console, Alloc> {
  mut frame: [480, 640, 3]f32 = make_frame(0.0)
  mut acc: u64 = 0
  loop i in 0..80 {
    frame = make_frame(float(i))
    hud = make_hud(1)
    if hud[0, 0, 0] == 1 {
      acc = wrapping_add(acc, 1)
    }
  }
  print("{acc} {frame[0, 0, 0]}")
}
"#;
    let bytes = compile(source.as_bytes(), target).expect("compiles");
    let dir = std::env::temp_dir().join(format!("smith-loop-reclaim-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let bin = dir.join("program");
    std::fs::write(&bin, &bytes).expect("write binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
            .expect("chmod binary");
    }
    let out = output_within(&mut std::process::Command::new(&bin), false).expect("run binary");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "program exited with {:?}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "80 79.0\n");
}

/// Regression test for `#1983`: a loop calling a helper that copies a
/// read-only input array into a fresh array and stores a `u64` parameter into a
/// local buffer — inside an event-style `loop` with `match` + `break` and an
/// inner loop — must NOT mark parameters as `arg_stored` or reject `CarryRing`
/// on unreachable post-`break` continuations. Peak memory must stay constant.
fn loop_with_readonly_copy_helper_and_match_break_reclaims() {
    let make = |n: usize| {
        format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn copy_and_tag(src: [4, 4, 2]f32, tag: u64) -> ([4, 4, 2]f32, u64) <Alloc> {{
  mut local: List[u64] = []
  push(mut local, tag)
  res: [4, 4, 2]f32 = for i, j, k {{ src[i, j, k] + float(tag % 5) }}
  v = if local.size > 0 {{ local[0] }} else {{ 0 }}
  (res, wrapping_add(v, 1))
}}

fn main() <Console, Alloc, Diverge> {{
  mut buf: [4, 4, 2]f32 = for _i, _j, _k {{ 0.0 }}
  mut step: u64 = 0
  mut total: u64 = 0
  loop {{
    ev: Option[u64] = if step >= {n} {{ .none }} else {{ .some(step) }}
    match ev {{
      .none {{ break }}
      .some(t) {{
        mut inner_sum: u64 = 0
        loop j in 0..3 {{
          inner_sum = wrapping_add(inner_sum, j)
        }}
        (next_buf, next_tag) = copy_and_tag(buf, wrapping_add(t, inner_sum))
        buf = next_buf
        total = wrapping_add(total, next_tag)
        step = wrapping_add(step, 1)
      }}
    }}
  }}
  print("{{step}}|{{total}}|{{buf[0, 0, 0]}}")
}}
"#
        )
    };
    let (out_small, peak_small) = run_checked(&make(10));
    let (out_large, peak_large) = run_checked(&make(80));
    assert!(
        String::from_utf8_lossy(&out_small).starts_with("10|"),
        "unexpected small output: {:?}",
        String::from_utf8_lossy(&out_small)
    );
    assert!(
        String::from_utf8_lossy(&out_large).starts_with("80|"),
        "unexpected large output: {:?}",
        String::from_utf8_lossy(&out_large)
    );
    assert_eq!(
        peak_small, peak_large,
        "peak memory grew with iterations: 10 rounds = {peak_small} B, 80 rounds = {peak_large} B"
    );
}

/// Regression test for `#1983`:
/// 1. A conditional `CarryRing` with multiple roots where one root remains at
///    its pre-loop entry pointer (`new == entry`) while another root is updated
///    every iteration must still rotate safely (reclaiming in constant peak
///    memory without UAF under poisoned-frame checking).
/// 2. Dynamically indexing a `[4]Struct` containing both `Address` (`str`) and
///    `u64` fields inside the loop must not merge `Address` and `Int(B64)`
///    equivalence classes through the aggregate stack frame.
fn conditional_carry_ring_with_entry_root_and_struct_array_index_reclaims() {
    let make = |n: usize| {
        format!(
            r#"use std.console (Console, print)
use std.int (wrapping_add)

struct Item {{
  label: str
  count: u64
}}

fn update_pair(a: [4, 4, 2]f32, b: [4, 4, 2]f32, touch_b: bool, step: u64) -> ([4, 4, 2]f32, [4, 4, 2]f32) <Alloc> {{
  next_a: [4, 4, 2]f32 = for i, j, k {{ a[i, j, k] * 0.0 + float(step) + float(i + j + k) }}
  next_b = if touch_b {{
    for i, j, k {{ b[i, j, k] * 0.0 + float(step) }}
  }} else {{
    b
  }}
  (next_a, next_b)
}}

fn main() <Console, Alloc> {{
  mut a: [4, 4, 2]f32 = for _i, _j, _k {{ 1.0 }}
  mut b: [4, 4, 2]f32 = for _i, _j, _k {{ 2.0 }}
  items: [4]Item = [
    Item(label: "a", count: 1),
    Item(label: "b", count: 2),
    Item(label: "c", count: 3),
    Item(label: "d", count: 4),
  ]
  mut acc: u64 = 0
  loop i in 0..{n} {{
    idx = i % 4
    picked = items[idx]
    acc = wrapping_add(acc, wrapping_add(picked.count, picked.label.size))
    (na, nb) = update_pair(a, b, false, i)
    a = na
    b = nb
  }}
  print("{{acc}}|{{a[0, 0, 0]}}|{{b[0, 0, 0]}}")
}}
"#
        )
    };
    let (out_small, peak_small) = run_checked(&make(10));
    let (out_large, peak_large) = run_checked(&make(80));
    assert_eq!(String::from_utf8_lossy(&out_small), "33|9.0|2.0\n");
    assert_eq!(String::from_utf8_lossy(&out_large), "280|79.0|2.0\n");
    assert_eq!(
        peak_small, peak_large,
        "peak memory grew with untouched entry root: 10 rounds = {peak_small} B, 80 rounds = {peak_large} B"
    );
}

/// Regression test for soundness of `mutated_values` and `is_write_only_frame`:
/// storing an iteration-local string into an outer container transitively
/// through a callee (both directly via a helper and through an intermediate
/// local container/struct) must keep the stored string alive past loop
/// reclamation under poisoned-frame checking (`run_checked`).
fn transitive_store_through_callee_into_outer_container_does_not_uaf() {
    let source = r#"use std.console (Console, print)
use std.list (push)

struct BoxStr {
  val: str
}

fn push_into(dst: mut List[str], item: str) <Alloc> {
  push(mut dst, item)
}

fn relay_push(dst: mut List[str], boxed: BoxStr) <Alloc> {
  push_into(mut dst, boxed.val)
}

fn relay_from_list(dst: mut List[str], src: List[str]) <Alloc> {
  if src.size > 0 {
    push_into(mut dst, src[0])
  }
}

fn main() <Console, Alloc> {
  mut kept: List[str] = []
  mut kept2: List[str] = []
  loop i in 0..16 {
    _scratch = "scratch_{i}_0123456789_padding"
    s1 = "item_{i}_payload_abcdef"
    b = BoxStr(val: s1)
    relay_push(mut kept, b)

    mut local_src: List[str] = []
    push(mut local_src, "list_{i}_payload_xyz")
    relay_from_list(mut kept2, local_src)
  }
  if kept.size == 16 and kept2.size == 16 {
    print("{kept[0]}|{kept[15]}|{kept2[0]}|{kept2[15]}")
  }
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "item_0_payload_abcdef|item_15_payload_abcdef|list_0_payload_xyz|list_15_payload_xyz\n"
    );
}

/// Regression test for constant hub in `mutated_arg_groups`: when the lowest
/// parameter index in a mutated argument group receives a constant (`""`) at a
/// call site, the remaining non-constant arguments in that group (`s` and
/// `kept`) must still be joined so `s` is not reclaimed while held in `kept`.
fn constant_first_param_in_mutated_arg_group_does_not_uaf() {
    let source = r#"use std.console (Console, print)
use std.list (push)

fn pick_and_push(a: str, b: str, dst: mut List[str], take_first: bool) <Alloc> {
  chosen = if take_first { a } else { b }
  push(mut dst, chosen)
}

fn main() <Console, Alloc> {
  mut kept: List[str] = []
  loop i in 0..16 {
    _scratch = "scratch_{i}_0123456789_padding"
    s = "picked_{i}_payload_abcdef"
    pick_and_push("", s, mut kept, false)
  }
  if kept.size == 16 {
    print("{kept[0]}|{kept[15]}")
  }
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "picked_0_payload_abcdef|picked_15_payload_abcdef\n"
    );
}

/// Regression test for `arg_loaded_mutated`: when `wrapper` stores `dst` into a
/// local container and passes that container to a callee that loads `dst` out
/// and mutates it, `wrapper` must still propagate `arg_stored` to `dst` so
/// callers do not reclaim values stored into `dst`.
fn callee_mutating_container_loaded_from_local_box_does_not_uaf() {
    let source = r#"use std.console (Console, print)
use std.list (push)

struct Boxed {
  items: List[str]
}

fn push_into_box(b: mut Boxed, item: str) <Alloc> {
  push(mut b.items, item)
}

fn wrapper(dst: take List[str], item: str) -> List[str] <Alloc> {
  mut b = Boxed(items: dst)
  push_into_box(mut b, item)
  b.items
}

fn main() <Console, Alloc> {
  mut kept: List[str] = []
  loop i in 0..16 {
    _scratch = "scratch_{i}_0123456789_padding"
    s = "boxed_{i}_payload_abcdef"
    kept = wrapper(take kept, s)
  }
  if kept.size == 16 {
    print("{kept[0]}|{kept[15]}")
  }
}
"#;
    let (stdout, _) = run_checked(source);
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "boxed_0_payload_abcdef|boxed_15_payload_abcdef\n"
    );
}

/// Finds the 1-based `(line, col)` of the first `loop {` in `source`.
fn open_loop_pos(source: &str) -> smith::diag::Pos {
    for (idx, line) in source.lines().enumerate() {
        if let Some(col) = line.find("loop {") {
            return smith::diag::Pos {
                line: idx + 1,
                col: col + 1,
            };
        }
    }
    panic!("no `loop {{` found in:\n{source}");
}

/// An unbounded `loop { ... }` whose per-iteration arena allocations cannot be
/// reclaimed emits a compile-time warning pointing at the `loop` header and
/// naming the escaping binding, and resolving the escape silences it.
fn unbounded_loop_unreclaimed_allocations_emit_diagnostic_naming_binding() {
    // 1. Recursive loop-carried chain (`chain = .cons("step_{i}", chain)`)
    //    stores per-iteration addresses into heap nodes that outlive the
    //    iteration, so neither `rounds_with` nor `CarryRing` can reclaim them.
    let chain_leak = r#"use std.console (Console, print)
use std.int (wrapping_add)

enum Chain {
  empty
  node: (str, Chain)
}

fn main() <Console, Alloc, Diverge> {
  mut chain: Chain = .empty
  mut i: u64 = 0
  loop {
    if i == 4 { break }
    chain = .node(("step_{i}", chain))
    i = wrapping_add(i, 1)
  }
  match chain {
    .node((s, _)) { print(s) }
    .empty { }
  }
}
"#;
    let warnings =
        smith::check(chain_leak.as_bytes()).unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    let expected_pos = open_loop_pos(chain_leak);
    assert_eq!(
        warnings.len(),
        1,
        "expected one loop-arena warning, got: {warnings:?}"
    );
    assert_eq!(warnings[0].pos, expected_pos);
    assert!(
        warnings[0].message.contains("`chain`"),
        "warning should name escaping binding `chain`, got: {}",
        warnings[0].message
    );
    assert!(
        warnings[0]
            .fix
            .as_deref()
            .is_some_and(|f| f.contains("with arena()")),
        "warning should suggest `with arena()`, got: {:?}",
        warnings[0].fix
    );

    // 2. Depth-3 shift register (`a`, `b`, `c`) exceeds `CarryRing`'s 2-step
    //    depth and leaks into the enclosing arena.
    let shift3_leak = r#"use std.console (Console, print)
use std.int (wrapping_add)

fn main() <Console, Alloc, Diverge> {
  mut a: str = "init"
  mut b: str = "init"
  mut c: str = "init"
  mut i: u64 = 0
  loop {
    if i == 4 { break }
    c = b
    b = a
    a = "step_{i}"
    i = wrapping_add(i, 1)
  }
  print("{a}|{b}|{c}")
}
"#;
    let warnings =
        smith::check(shift3_leak.as_bytes()).unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    assert_eq!(
        warnings.len(),
        1,
        "expected one loop-arena warning for depth-3 shift, got: {warnings:?}"
    );
    assert_eq!(warnings[0].pos, open_loop_pos(shift3_leak));
    for name in ["`a`", "`b`", "`c`"] {
        assert!(
            warnings[0].message.contains(name),
            "warning should name {name}, got: {}",
            warnings[0].message
        );
    }

    // 3. Allocation returned from a helper call that escapes via `break`
    //    aliasing into a loop-carried binding.
    let call_escape_leak = r#"use std.console (Console, print)
use std.int (wrapping_add)

fn make_tag(n: u64) -> str <Alloc> {
  "tag_{n}"
}

fn main() <Console, Alloc, Diverge> {
  mut found: str = ""
  mut i: u64 = 0
  loop {
    line = make_tag(i)
    if i == 3 {
      found = line
      break
    }
    i = wrapping_add(i, 1)
  }
  print(found)
}
"#;
    let warnings = smith::check(call_escape_leak.as_bytes())
        .unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    assert_eq!(
        warnings.len(),
        1,
        "expected one loop-arena warning for call escape, got: {warnings:?}"
    );
    assert_eq!(warnings[0].pos, open_loop_pos(call_escape_leak));
    assert!(
        warnings[0].message.contains("`found`") || warnings[0].message.contains("make_tag"),
        "warning should name `found` or `make_tag`, got: {}",
        warnings[0].message
    );
}

/// Bounded loops, clean reclaiming unbounded loops, `with arena()` loops,
/// break-only allocations, and intentionally accumulating `List` loops must
/// produce zero warnings.
fn bounded_reclaiming_and_accumulating_loops_emit_zero_arena_warnings() {
    // 1. Bounded range loop with `Option[str]` and depth-3 shift: zero warnings.
    let bounded_range = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  mut last: Option[str] = .none
  mut a: str = "init"
  mut b: str = "init"
  mut c: str = "init"
  loop i in 0..4 {
    last = .some("step_{i}")
    c = b
    b = a
    a = "shift_{i}"
  }
  match last {
    .some(s) { print("{s}|{a}|{b}|{c}") }
    .none { }
  }
}
"#;
    let warnings = smith::check(bounded_range.as_bytes())
        .unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    assert!(
        warnings.is_empty(),
        "bounded range loop must not warn, got: {warnings:?}"
    );

    // 2. Bounded `loop decreases` with `Option[str]`: zero warnings.
    let bounded_decreases = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  mut left: u64 = 4
  mut last: Option[str] = .none
  loop decreases left {
    if left == 0 { break }
    last = .some("left_{left}")
    left = left - 1
  }
  match last {
    .some(s) { print(s) }
    .none { }
  }
}
"#;
    let warnings = smith::check(bounded_decreases.as_bytes())
        .unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    assert!(
        warnings.is_empty(),
        "`loop decreases` must not warn, got: {warnings:?}"
    );

    // 3. Clean reclaiming unbounded loop: scratch `str`, `CarryRing` overwritten
    //    `str` + depth-2 shift + separate `bool` flag, and break-only alloc.
    let clean_unbounded = r#"use std.console (Console, print)
use std.int (wrapping_add)

fn main() <Console, Alloc, Diverge> {
  mut has_last = false
  mut last: str = ""
  mut prev: str = "init"
  mut cur: str = "init"
  mut done_msg: str = ""
  mut i: u64 = 0
  loop {
    scratch = "scratch_{i}"
    if i == 4 {
      done_msg = "finished_{i}"
      break
    }
    _ = scratch.size
    prev = cur
    cur = "cur_{i}"
    last = "last_{i}"
    has_last = true
    i = wrapping_add(i, 1)
  }
  if has_last {
    print(last)
    print(prev)
    print(cur)
    print(done_msg)
  }
}
"#;
    let warnings = smith::check(clean_unbounded.as_bytes())
        .unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    assert!(
        warnings.is_empty(),
        "clean reclaiming unbounded loop must not warn, got: {warnings:?}"
    );

    // 4. Unbounded loop with explicit `with arena()` inside the body.
    let explicit_arena_loop = r#"use std.alloc (arena)
use std.console (Console, print)
use std.int (wrapping_add)

fn step_work(i: u64) -> u64 <Alloc> {
  with arena()
  s = "work_{i}"
  s.size
}

fn main() <Console, Alloc, Diverge> {
  mut total: u64 = 0
  mut i: u64 = 0
  loop {
    if i == 4 { break }
    total = wrapping_add(total, step_work(i))
    i = wrapping_add(i, 1)
  }
  print("{total}")
}
"#;
    let warnings = smith::check(explicit_arena_loop.as_bytes())
        .unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    assert!(
        warnings.is_empty(),
        "`with arena()` unbounded loop must not warn, got: {warnings:?}"
    );

    // 5. Intentionally accumulating unbounded loop pushing into an outer `List[str]`.
    let accumulating_list = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn collect_all() -> List[str] <Alloc, Diverge> {
  mut items: List[str] = []
  mut i: u64 = 0
  loop {
    if i == 4 { break }
    push(mut items, "item_{i}")
    i = wrapping_add(i, 1)
  }
  items
}

fn main() <Console, Alloc, Diverge> {
  xs = collect_all()
  print("{xs.size}")
}
"#;
    let warnings = smith::check(accumulating_list.as_bytes())
        .unwrap_or_else(|e| panic!("unexpected errors: {e:?}"));
    assert!(
        warnings.is_empty(),
        "intentionally accumulating `List` loop must not warn, got: {warnings:?}"
    );
}
