//! Owned-value memory allocation and deterministic drop (`#518`):
//! - Every death point of an owned value (`List`, or struct/enum/tuple holding
//!   one) returns its buffer to the power-of-two freelist allocator (or directly
//!   to the system via `Deallocate` above 2 MB).
//! - `freeze` copies nothing and attaches the owned block to the region stack so
//!   `Slice`, `str`, and sub-slices keep it alive until the region ends.
//! - Poisoning every freed block with `0xDE` before reuse or `Deallocate`
//!   verifies zero use-after-free in both the evaluator and on native targets.
//! - Peak memory stays O(1) across loop iterations, helper calls, and replaced
//!   structs for both small (freelist) and oversized (> 2 MB) lists.

use std::process::Command;

use smith::scalar::{self, handler};
use smith::target::Target;

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "every_death_point_frees_owned_list_memory_without_use_after_free",
        every_death_point_frees_owned_list_memory_without_use_after_free,
    ),
    (
        "freeze_copies_nothing_and_keeps_slice_str_and_subslice_alive",
        freeze_copies_nothing_and_keeps_slice_str_and_subslice_alive,
    ),
    (
        "generated_programs_with_poison_on_free_print_identical_output",
        generated_programs_with_poison_on_free_print_identical_output,
    ),
    (
        "peak_memory_is_bounded_for_small_and_large_lists_in_loop_helper_and_struct",
        peak_memory_is_bounded_for_small_and_large_lists_in_loop_helper_and_struct,
    ),
    (
        "early_free_fault_is_caught_by_poison_mode",
        early_free_fault_is_caught_by_poison_mode,
    ),
    (
        "break_and_return_in_place_do_not_drop_outer_temporaries",
        break_and_return_in_place_do_not_drop_outer_temporaries,
    ),
    (
        "consumed_match_list_pattern_fallthrough_keeps_list_alive",
        consumed_match_list_pattern_fallthrough_keeps_list_alive,
    ),
    (
        "indexing_temporary_container_of_owned_values_is_refused_when_bound",
        indexing_temporary_container_of_owned_values_is_refused_when_bound,
    ),
    (
        "list_element_assignment_from_mut_call_result_frees_old_element",
        list_element_assignment_from_mut_call_result_frees_old_element,
    ),
    (
        "copy_field_of_temporary_struct_frees_owned_fields",
        copy_field_of_temporary_struct_frees_owned_fields,
    ),
    (
        "reassigning_mut_to_lent_value_is_refused",
        reassigning_mut_to_lent_value_is_refused,
    ),
    (
        "chained_field_move_from_temporary_struct_keeps_moved_list_alive",
        chained_field_move_from_temporary_struct_keeps_moved_list_alive,
    ),
    (
        "loop_over_mutated_list_snapshots_elements_without_uaf_or_leak",
        loop_over_mutated_list_snapshots_elements_without_uaf_or_leak,
    ),
    (
        "mutating_list_of_owned_elements_inside_loop_is_refused",
        mutating_list_of_owned_elements_inside_loop_is_refused,
    ),
    (
        "multi_branch_if_list_join_and_nested_struct_no_uaf",
        multi_branch_if_list_join_and_nested_struct_no_uaf,
    ),
    (
        "pushing_lent_copy_structs_from_loop_into_secondary_lists_no_uaf_or_leak",
        pushing_lent_copy_structs_from_loop_into_secondary_lists_no_uaf_or_leak,
    ),
    (
        "mixed_if_arms_and_nested_field_temp_match_no_uaf_or_leak",
        mixed_if_arms_and_nested_field_temp_match_no_uaf_or_leak,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "poisoned_owned_programs_print_identical_output_on_host_target",
        poisoned_owned_programs_print_identical_output_on_host_target,
    ),
    (
        "multi_branch_list_join_and_lent_push_compiled_and_staticlib",
        multi_branch_list_join_and_lent_push_compiled_and_staticlib,
    ),
];

/// Lowers `source`, runs both unpoisoned and with `poison_freed` + freed-frame
/// checking in the evaluator, and asserts identical status 0 and stdout.
fn run_poisoned(source: &str) -> Vec<u8> {
    let mut program = smith::lower(source.as_bytes())
        .unwrap_or_else(|e| panic!("failed to compile:\n{e:?}\n--- source ---\n{source}"));
    let plain = scalar::run(&program);
    assert_eq!(plain.status, 0, "unpoisoned failed for:\n{source}");
    handler::poison_freed(&mut program);
    assert_eq!(scalar::check(&program), Ok(()));
    let (poisoned, _) = scalar::run_poisoning_freed_frames(&program, usize::MAX);
    assert_eq!(poisoned.status, 0, "poisoned failed for:\n{source}");
    assert_eq!(
        poisoned.stdout, plain.stdout,
        "poisoned output differed for:\n{source}"
    );
    poisoned.stdout
}

fn every_death_point_frees_owned_list_memory_without_use_after_free() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

struct Boxed {
  items: List[u64]
  tag: u64
}

enum MaybeList {
  some: List[u64]
  none
}

fn at_or(xs: List[u64], idx: u64) -> u64 {
  if idx < xs.size { xs[idx] } else { 0 }
}

fn make_list(base: u64, n: u64) -> List[u64] <Alloc> {
  mut xs: List[u64] = with_capacity(n)
  loop i in 0..n {
    push(mut xs, wrapping_add(base, i))
  }
  xs
}

fn consume_and_sum(xs: take List[u64]) -> u64 {
  mut total: u64 = 0
  loop x in xs {
    total = wrapping_add(total, x)
  }
  total
}

fn lend_sum(xs: List[u64]) -> u64 {
  mut total: u64 = 0
  loop x in xs {
    total = wrapping_add(total, x)
  }
  total
}

fn main() <Console, Alloc> {
  // 1. Out of scope without moving.
  mut acc: u64 = 0
  if true {
    local = make_list(1, 5)
    acc = wrapping_add(wrapping_add(acc, at_or(local, 0)), at_or(local, 4))
  }
  print("scope {acc}")

  // 2. Reassigned mut binding.
  mut m = make_list(10, 4)
  acc = at_or(m, 0)
  m = make_list(20, 6)
  acc = wrapping_add(acc, at_or(m, 5))
  print("reassign {acc}")

  // 3. Struct, enum, and tuple dropped as a whole.
  if true {
    b = Boxed(items: make_list(100, 4), tag: 7)
    e = MaybeList.some(make_list(200, 3))
    t = (make_list(300, 2), make_list(400, 2))
    (t0, t1) = t
    acc = wrapping_add(wrapping_add(b.tag, at_or(t0, 1)), at_or(t1, 0))
    match e {
      .some(v) { acc = wrapping_add(acc, at_or(v, 2)) }
      .none {}
    }
  }
  print("aggregate {acc}")

  // 4. Passed to a take function that does not return it.
  s1 = consume_and_sum(make_list(1, 5))
  print("take {s1}")

  // 5. Pattern destructuring takes part and drops the rest.
  pair = (make_list(5, 3), make_list(50, 3))
  (kept, _) = pair
  print("tuple_pat {at_or(kept, 2)}")

  mut nested: List[List[u64]] = []
  push(mut nested, make_list(1, 3))
  push(mut nested, make_list(10, 3))
  if nested.size > 0 {
    nested[0] = make_list(100, 3)
  }
  nums = make_list(100, 2)
  picked = match nums {
    [a, _] { a }
    _ { 0 }
  }
  print("list_pat {picked}")

  // 6. loop x in take xs (normal exit and early break).
  mut sum_all: u64 = 0
  mut rows: List[List[u64]] = []
  push(mut rows, make_list(1, 3))
  push(mut rows, make_list(4, 3))
  loop row in take rows {
    sum_all = wrapping_add(sum_all, at_or(row, 0))
  }
  mut rows2: List[List[u64]] = []
  push(mut rows2, make_list(7, 3))
  push(mut rows2, make_list(8, 3))
  push(mut rows2, make_list(9, 3))
  mut first_only: u64 = 0
  loop row in take rows2 {
    first_only = at_or(row, 1)
    break
  }
  print("take_loop {sum_all} {first_only}")

  // 7. Temporaries passed to lending call, .size, and indexing.
  t1 = lend_sum(make_list(1, 4))
  t2 = make_list(1, 7).size
  t3 = at_or(make_list(30, 5), 3)
  print("temps {t1} {t2} {t3}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(
        String::from_utf8_lossy(&out),
        "scope 6\nreassign 35\naggregate 910\ntake 15\ntuple_pat 7\nlist_pat 100\ntake_loop 5 8\ntemps 10 7 33\n"
    );
}

fn freeze_copies_nothing_and_keeps_slice_str_and_subslice_alive() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (freeze, push, with_capacity)
use std.text (from_utf8)

fn slice_at(s: Slice[u64], idx: u64) -> u64 {
  if idx < s.size { s[idx] } else { 0 }
}

fn byte_at(s: Slice[Byte], idx: u64) -> Byte {
  if idx < s.size { s[idx] } else { 0 }
}

fn make_frozen_subslice() -> Slice[u64] <Alloc> {
  mut xs: List[u64] = with_capacity(8)
  loop i in 0..8 {
    push(mut xs, 100 + i)
  }
  s = freeze(take xs)
  if s.size >= 6 { s[2..6] } else { s }
}

fn make_frozen_text() -> str <Alloc> {
  mut bs: List[Byte] = with_capacity(6)
  push(mut bs, 104)
  push(mut bs, 101)
  push(mut bs, 108)
  push(mut bs, 108)
  push(mut bs, 111)
  push(mut bs, 33)
  match from_utf8(freeze(take bs)) {
    .ok(t) { t }
    .err(_) { "bad" }
  }
}

fn main() <Console, Alloc> {
  sub = make_frozen_subslice()
  txt = make_frozen_text()
  tail = if txt.bytes.size >= 5 { txt.bytes[1..5] } else { txt.bytes }
  // Exercise freeze inside a loop round and churn owned lists alongside to
  // prove poisoned/reused blocks never overwrite live frozen slices.
  mut check: u64 = 0
  loop r in 0..10 {
    mut tmp: List[u64] = with_capacity(8)
    loop j in 0..8 { push(mut tmp, r * 10 + j) }
    fs = freeze(take tmp)
    check = wrapping_add(check, slice_at(fs, 3))
  }
  print("{slice_at(sub, 0)} {slice_at(sub, 3)} {txt} {byte_at(tail, 0)} {byte_at(tail, 3)} {check}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(
        String::from_utf8_lossy(&out),
        "102 105 hello! 101 111 480\n"
    );

    // Verify zero copy on `freeze` specifically: a list built with `with_capacity`
    // and then frozen must invoke `<copy>` zero times.
    let zero_copy_src = r#"use std.list (freeze, push, with_capacity)

fn build() -> Slice[u64] <Alloc> {
  mut xs: List[u64] = with_capacity(16)
  loop i in 0..16 { push(mut xs, i) }
  freeze(take xs)
}

fn main() <Alloc> {
  s = build()
  if s.size > 0 { _ = s[0] }
}
"#;
    let program = smith::lower(zero_copy_src.as_bytes()).expect("compiles");
    let (outcome, _, copied) = scalar::run_copying(&program, usize::MAX);
    assert_eq!(outcome.status, 0);
    assert!(
        copied.is_empty(),
        "freeze copied bytes unexpectedly: {copied:?}"
    );
}

#[derive(Clone, Debug)]
enum OpKind {
    PushSmall(u64),
    Reassign(u64),
    FreezeRead(u64),
    HelperTake(u64),
    TupleDrop(u64),
    EnumDrop(u64),
}

fn gen_ops(g: &mut Gen) -> Vec<OpKind> {
    let n = 3 + g.below(6);
    (0..n)
        .map(|_| {
            let v = 1 + g.below(50) as u64;
            match g.below(6) {
                0 => OpKind::PushSmall(v),
                1 => OpKind::Reassign(v),
                2 => OpKind::FreezeRead(v),
                3 => OpKind::HelperTake(v),
                4 => OpKind::TupleDrop(v),
                _ => OpKind::EnumDrop(v),
            }
        })
        .collect()
}

fn render_generated(ops: &[OpKind]) -> (String, String) {
    let mut src = String::from(
        "use std.console (Console, print)\n\
         use std.int (wrapping_add)\n\
         use std.list (freeze, push)\n\
         use std.text (from_utf8)\n\n\
         enum Box {\n  full: List[u64]\n  empty\n}\n\n\
         fn sum_take(xs: take List[u64]) -> u64 {\n  mut s: u64 = 0\n  loop x in xs { s = wrapping_add(s, x) }\n  s\n}\n\n\
         fn make_text(n: u64) -> str <Alloc> {\n  mut bs: List[Byte] = []\n  loop i in 0..n { push(mut bs, 97) }\n  match from_utf8(freeze(take bs)) {\n    .ok(t) { t }\n    .err(_) { \"\" }\n  }\n}\n\n\
         fn main() <Console, Alloc> {\n  mut acc: u64 = 0\n  mut live: List[u64] = [1, 2, 3]\n",
    );
    let mut acc: u64 = 0;
    let mut live: Vec<u64> = vec![1, 2, 3];
    for (idx, op) in ops.iter().enumerate() {
        match *op {
            OpKind::PushSmall(v) => {
                src.push_str(&format!("  push(mut live, {v})\n"));
                live.push(v);
            }
            OpKind::Reassign(v) => {
                src.push_str(&format!("  live = [{}, {}, {}]\n", v, v + 1, v + 2));
                live = vec![v, v + 1, v + 2];
            }
            OpKind::FreezeRead(v) => {
                let len = (v % 8) + 2;
                src.push_str(&format!(
                    "  t{idx} = make_text({len})\n  acc = wrapping_add(acc, t{idx}.size)\n"
                ));
                acc += len;
            }
            OpKind::HelperTake(v) => {
                src.push_str(&format!(
                    "  acc = wrapping_add(acc, sum_take([{}, {}]))\n",
                    v,
                    v + 3
                ));
                acc += v + (v + 3);
            }
            OpKind::TupleDrop(v) => {
                src.push_str(&format!(
                    "  p{idx} = ([{}, {}], [{}, {}])\n  (k{idx}, _) = p{idx}\n  acc = wrapping_add(acc, k{idx}[1])\n",
                    v,
                    v + 1,
                    v + 2,
                    v + 3
                ));
                acc += v + 1;
            }
            OpKind::EnumDrop(v) => {
                src.push_str(&format!(
                    "  b{idx} = Box.full([{}, {}])\n  match b{idx} {{\n    .full(xs) {{ if xs.size > 0 {{ acc = wrapping_add(acc, xs[0]) }} }}\n    .empty {{}}\n  }}\n",
                    v,
                    v + 5
                ));
                acc += v;
            }
        }
    }
    let live_sum: u64 = live.iter().sum();
    src.push_str("  acc = wrapping_add(acc, sum_take(take live))\n  print(\"{acc}\")\n}\n");
    (src, format!("{}\n", acc + live_sum))
}

fn generated_programs_with_poison_on_free_print_identical_output() {
    generate::check(518, 8, gen_ops, |ops| {
        let (src, expected) = render_generated(ops);
        let out = run_poisoned(&src);
        assert_eq!(String::from_utf8_lossy(&out), expected, "for:\n{src}");
    });
}

fn bounded_program(iters: u64, elems: u64) -> String {
    format!(
        r#"use std.int (wrapping_add)
use std.list (push, with_capacity)

struct Holder {{
  data: List[u64]
}}

fn build_and_drop(n: u64) -> u64 <Alloc> {{
  mut xs: List[u64] = with_capacity(n)
  push(mut xs, n)
  if xs.size > 0 {{ xs[0] }} else {{ 0 }}
}}

fn main() <Alloc> {{
  mut total: u64 = 0
  // 1. In a loop directly.
  loop i in 0..{iters} {{
    mut xs: List[u64] = with_capacity({elems})
    push(mut xs, i)
    if xs.size > 0 {{ total = wrapping_add(total, xs[0]) }}
  }}
  // 2. In a helper function called in a loop.
  loop i in 0..{iters} {{
    total = wrapping_add(total, build_and_drop({elems}))
  }}
  // 3. Inside a replaced struct.
  mut h = Holder(data: with_capacity({elems}))
  loop i in 0..{iters} {{
    h = Holder(data: with_capacity({elems}))
    push(mut h.data, i)
    if h.data.size > 0 {{ total = wrapping_add(total, h.data[0]) }}
  }}
  _ = total
}}
"#
    )
}

fn peak_memory_is_bounded_for_small_and_large_lists_in_loop_helper_and_struct() {
    // Small lists (1 KB each, size-class freelist reuse): 2 vs 20 iterations
    // must hold the exact same peak memory.
    let small_few = smith::lower(bounded_program(2, 128).as_bytes()).expect("compiles");
    let small_many = smith::lower(bounded_program(20, 128).as_bytes()).expect("compiles");
    let (o1, peak_few) = scalar::run_peak_memory(&small_few, usize::MAX);
    let (o2, peak_many) = scalar::run_peak_memory(&small_many, usize::MAX);
    assert_eq!(o1.status, 0);
    assert_eq!(o2.status, 0);
    assert_eq!(
        peak_few, peak_many,
        "small list peak memory grew with iterations: {peak_few} vs {peak_many}"
    );

    // Oversized lists (> 2 MB each, direct Allocate + Deallocate): 2 vs 8
    // iterations must hold the exact same peak memory (at most ~2 lists during
    // struct replacement: old + new before old is freed).
    let elems = 300_000u64; // 300_000 * 8 = 2.4 MB > 2 MB max size class
    let large_few = smith::lower(bounded_program(2, elems).as_bytes()).expect("compiles");
    let large_many = smith::lower(bounded_program(8, elems).as_bytes()).expect("compiles");
    let (o3, lpeak_few) = scalar::run_peak_memory(&large_few, usize::MAX);
    let (o4, lpeak_many) = scalar::run_peak_memory(&large_many, usize::MAX);
    assert_eq!(o3.status, 0);
    assert_eq!(o4.status, 0);
    assert_eq!(
        lpeak_few, lpeak_many,
        "large list peak memory grew with iterations: {lpeak_few} vs {lpeak_many}"
    );
    let one_list = (elems as usize) * 8;
    assert!(
        lpeak_many <= 2 * one_list + 256 * 1024,
        "large list peak memory too high: {lpeak_many} for one_list={one_list}"
    );
}

fn poisoned_owned_programs_print_identical_output_on_host_target() {
    let Some(host) = Target::host() else {
        return;
    };
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (freeze, push, with_capacity)
use std.text (from_utf8)

fn main() <Console, Alloc> {
  // Small and oversized (> 2 MB) lists dropped in a loop, plus frozen slice & text.
  mut sum: u64 = 0
  loop i in 0..4 {
    mut big: List[u64] = with_capacity(300000)
    push(mut big, 1000 + i)
    if big.size > 0 { sum = wrapping_add(sum, big[0]) }
  }
  mut bs: List[Byte] = []
  push(mut bs, 111)
  push(mut bs, 107)
  word = match from_utf8(freeze(take bs)) {
    .ok(s) { s }
    .err(_) { "err" }
  }
  print("{word} {sum}")
}
"#;
    let mut program = smith::lower(source.as_bytes()).expect("compiles");
    handler::poison_freed(&mut program);
    let eval_out = scalar::run(&program);
    assert_eq!(eval_out.status, 0);
    assert_eq!(String::from_utf8_lossy(&eval_out.stdout), "ok 4006\n");

    let bytes = host.emit(&program);
    let exe = crate::scratch::path("owned-alloc-poison");
    crate::executable::write(&exe, &bytes);
    let ran = crate::clock::output_within(&mut Command::new(&exe), true).unwrap();
    assert!(
        ran.status.success(),
        "native poisoned binary failed: {:?}",
        ran.status
    );
    assert_eq!(ran.stdout, eval_out.stdout);
}

/// Fault-injection verification: injecting a premature `<pool_give>` before a
/// live list element read silently passes without poison (`42`), and fails
/// immediately under `poison_freed` (reading `0xDE` bytes: `16059534457219112670`).
fn early_free_fault_is_caught_by_poison_mode() {
    let source = r#"use std.console (Console, print)

fn main() <Console, Alloc> {
  xs: List[u64] = [42, 99]
  print("{xs[0]}")
}
"#;
    let mut program = smith::lower(source.as_bytes()).expect("compiles");
    let pool_take = program
        .functions
        .iter()
        .position(|f| f.name == "<pool_take>")
        .expect("<pool_take>");
    let pool_give = program
        .functions
        .iter()
        .position(|f| f.name == "<pool_give>")
        .expect("<pool_give>");
    let main_fn = program
        .functions
        .iter_mut()
        .find(|f| f.name.ends_with("main"))
        .expect("main");
    let mut injected = false;
    'outer: for block in &mut main_fn.blocks {
        let mut alloc: Option<(scalar::Value, scalar::Value)> = None;
        for idx in 0..block.instructions.len() {
            if let scalar::Op::Call { function, args } = &block.instructions[idx].op
                && *function == pool_take
            {
                alloc = Some((args[0], block.instructions[idx].results[0]));
            } else if let (Some((pool, ptr)), scalar::Op::Load { .. }) =
                (alloc, &block.instructions[idx].op)
            {
                block.instructions.insert(
                    idx,
                    scalar::Instruction {
                        results: Vec::new(),
                        op: scalar::Op::Call {
                            function: pool_give,
                            args: vec![pool, ptr],
                        },
                        at: scalar::Place::of("<planted_early_free>"),
                    },
                );
                injected = true;
                break 'outer;
            }
        }
    }
    assert!(injected, "failed to locate allocation + load in main");
    let plain = scalar::run(&program);
    assert_eq!(plain.status, 0);
    assert_eq!(String::from_utf8_lossy(&plain.stdout), "42\n");

    handler::poison_freed(&mut program);
    let poisoned = scalar::run(&program);
    assert_ne!(
        poisoned.stdout, plain.stdout,
        "poison mode failed to catch planted early-free fault"
    );
    assert_eq!(
        String::from_utf8_lossy(&poisoned.stdout),
        format!("{}\n", 0xDEDE_DEDE_DEDE_DEDEu64)
    );
}

/// Regression for Defect #1: `break` inside a loop and `return` inside an
/// `in_place` lambda must not drop outer deferred temporaries.
fn break_and_return_in_place_do_not_drop_outer_temporaries() {
    let source = r#"use std.console (Console, print)
use std.list (push)

fn make_list(n: 0..100) -> List[0..200] <Alloc> {
  mut xs: List[0..200] = []
  push(mut xs, n)
  push(mut xs, n + 1)
  xs
}

fn run_with(xs: List[0..200], body: fn() -> 0..100) -> 0..600 {
  a = body()
  if xs.size >= 2 {
    a + xs[0] + xs[1]
  } else {
    0
  }
}

fn main() <Console, Alloc> {
  r1 = run_with(make_list(10), {
    mut acc: 0..100 = 0
    loop i in 0..5 {
      if acc <= 90 {
        acc = acc + i
      }
      if i == 2 {
        break
      }
    }
    acc
  })
  r2 = run_with(make_list(20), {
    if true {
      return 7
    }
    99
  })
  print("{r1} {r2}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(String::from_utf8_lossy(&out), "24 48\n");
}

/// Regression for Defect #2: a consumed `match` with `Pattern::List` whose
/// inner pattern fails and falls through to `Pattern::Bind` or `_` must not
/// free the outer list buffer prematurely.
fn consumed_match_list_pattern_fallthrough_keeps_list_alive() {
    let source = r#"use std.console (Console, print)

fn make_pair(a: 0..100, b: 0..100) -> List[0..100] <Alloc> {
  [a, b]
}

fn classify(xs: take List[0..100]) -> 0..200 {
  match xs {
    [1, b] { b }
    other {
      if other.size >= 2 {
        other[0] + other[1]
      } else {
        0
      }
    }
  }
}

fn classify_wild(xs: take List[0..100]) -> 0..200 {
  match xs {
    [1, b] { b }
    _ { 7 }
  }
}

fn main() <Console, Alloc> {
  a = classify(make_pair(1, 42))
  b = classify(make_pair(9, 10))
  c = classify_wild(make_pair(1, 5))
  d = classify_wild(make_pair(2, 3))
  print("{a} {b} {c} {d}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(String::from_utf8_lossy(&out), "42 19 5 7\n");
}

/// Regression for Defect #3: binding a non-Copy element indexed from a
/// temporary container is refused at compile time, while lending or indexing
/// through to a Copy value succeeds cleanly under poison mode.
fn indexing_temporary_container_of_owned_values_is_refused_when_bound() {
    let bad = r#"fn make_rows() -> [2]List[0..100] <Alloc> {
  [[10, 20], [30, 40]]
}

fn main() <Alloc> {
  row = make_rows()[0]
  _ = row.size
}
"#;
    let err = smith::check(bad.as_bytes()).expect_err("binding temp container element must fail");
    assert!(
        err.iter().any(|e| e.message.contains("temporary container")),
        "unexpected error: {err:?}"
    );

    let ok = r#"use std.console (Console, print)

fn make_rows() -> [2]List[0..100] <Alloc> {
  [[10, 20], [30, 40]]
}

fn sum_row(r: List[0..100]) -> 0..200 {
  if r.size >= 2 {
    r[0] + r[1]
  } else {
    0
  }
}

fn main() <Console, Alloc> {
  a = sum_row(make_rows()[0])
  b = sum_row(make_rows()[1])
  print("{a} {b}")
}
"#;
    let out = run_poisoned(ok);
    assert_eq!(String::from_utf8_lossy(&out), "30 70\n");
}

/// Regression for Defect #4: `xs[i] = f(mut other)` returning an owned `List`
/// must drop the old element instead of mistaking `mut@line:col.result` for a
/// writeback.
fn list_element_assignment_from_mut_call_result_frees_old_element() {
    let source = r#"use std.console (Console, print)
use std.list (push)

fn next_row(c: mut 0..500) -> List[0..1000] <Alloc> {
  if c < 499 {
    c = c + 1
  }
  mut row: List[0..1000] = []
  loop i in 0..64 {
    push(mut row, c + i)
  }
  row
}

fn main() <Console, Alloc> {
  mut rows: List[List[0..1000]] = [[1, 2]]
  mut counter: 0..500 = 0
  loop _ in 0..80 {
    rows[0] = next_row(mut counter)
  }
  r = rows[0]
  first = if r.size >= 1 { r[0] } else { 0 }
  print("{first} {counter}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(String::from_utf8_lossy(&out), "80 80\n");
    let program = smith::lower(source.as_bytes()).expect("compiles");
    let (_, peak) = scalar::run_peak_memory(&program, usize::MAX);
    assert!(
        peak <= 128 * 1024,
        "xs[i] = f(mut c) leaked old elements: peak = {peak} bytes"
    );
}

/// Regression for Nit 1: reading a `Copy` field of a temporary struct holding
/// an owned `List` must drop the temporary struct.
fn copy_field_of_temporary_struct_frees_owned_fields() {
    let source = r#"use std.console (Console, print)
use std.list (push)

struct Boxed {
  tag: 0..500
  data: List[0..1000]
}

fn make_boxed(tag: 0..500) -> Boxed <Alloc> {
  mut xs: List[0..1000] = []
  loop i in 0..64 {
    push(mut xs, tag + i)
  }
  Boxed(tag: tag, data: xs)
}

fn main() <Console, Alloc> {
  mut total: 0..100000 = 0
  loop i in 0..80 {
    if total <= 99000 {
      total = total + make_boxed(i).tag
    }
  }
  print("{total}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(String::from_utf8_lossy(&out), "3160\n");
    let program = smith::lower(source.as_bytes()).expect("compiles");
    let (_, peak) = scalar::run_peak_memory(&program, usize::MAX);
    assert!(
        peak <= 128 * 1024,
        "make_boxed().tag leaked temporary struct: peak = {peak} bytes"
    );
}

/// Regression: reassigning an existing `mut` variable to a lent non-Copy value
/// (such as a handler operation's lent parameter) is refused at compile time.
fn reassigning_mut_to_lent_value_is_refused() {
    let bad = r#"effect Sink {
  fn put(xs: List[u64])
}

fn main() <Alloc> {
  mut saved: List[u64] = []
  Sink(
    put: fn(xs) { saved = xs },
    body: { put([1, 2, 3]) },
  )
  _ = saved.size
}
"#;
    let err = smith::check(bad.as_bytes()).expect_err("reassigning mut to lent value must fail");
    assert!(
        err.iter().any(|e| e.message.contains("lent")),
        "unexpected error: {err:?}"
    );
}

/// Regression: chained field move `x = make_outer().inner.data` from a
/// temporary struct must not free `data` when the temporary statement ends,
/// while still freeing sibling owned fields on both `Outer` and `Inner`.
fn chained_field_move_from_temporary_struct_keeps_moved_list_alive() {
    let source = r#"use std.console (Console, print)
use std.list (push)

struct Inner {
  data: List[u64]
  scratch: List[u64]
}

struct Outer {
  inner: Inner
  extra: List[u64]
}

fn make_outer(seed: 0..1000) -> Outer <Alloc> {
  mut data: List[u64] = []
  mut scratch: List[u64] = []
  mut extra: List[u64] = []
  loop i in 0..16 {
    push(mut data, seed + i)
    push(mut scratch, seed + 100 + i)
    push(mut extra, seed + 200 + i)
  }
  Outer(inner: Inner(data: data, scratch: scratch), extra: extra)
}

fn main() <Console, Alloc> {
  x = make_outer(10).inner.data
  _ = make_outer(20).inner.data
  first = if x.size >= 1 { x[0] } else { 0 }
  last = if x.size >= 16 { x[15] } else { 0 }
  print("{first} {last}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(String::from_utf8_lossy(&out), "10 25\n");
}

/// Regression: `loop v in ys` where the loop body mutates `ys` (e.g. via
/// `push(mut ys, ...)`) snapshots the original backing buffer so reallocating
/// `ys` does not cause a use-after-free, and frees the snapshot on normal exit,
/// `break`, and `return` without double-freeing nested owned elements.
fn loop_over_mutated_list_snapshots_elements_without_uaf_or_leak() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn early_return() -> u64 <Alloc> {
  mut ys: List[u64] = [10, 20, 30, 40]
  mut acc: u64 = 0
  loop v in ys {
    push(mut ys, wrapping_add(v, 100))
    acc = wrapping_add(acc, v)
    if v == 20 { return acc }
  }
  acc
}

fn main() <Console, Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  mut total: u64 = 0
  loop v in xs {
    push(mut xs, wrapping_add(v, 10))
    total = wrapping_add(total, v)
  }

  mut bs: List[u64] = [5, 6, 7, 8]
  mut bsum: u64 = 0
  loop v in bs {
    if v == 7 { break }
    push(mut bs, wrapping_add(v, 50))
    bsum = wrapping_add(bsum, v)
  }

  r = early_return()
  print("{total} {xs.size} {bsum} {bs.size} {r}")
}
"#;
    let out = run_poisoned(source);
    assert_eq!(String::from_utf8_lossy(&out), "10 8 11 6 30\n");
}

/// Regression: mutating or reassigning a `List[T]` whose elements hold owned
/// memory (`List[List[u64]]`) inside `loop v in ys` is refused at compile time
/// so old element buffers cannot be freed while the loop is reading them.
fn mutating_list_of_owned_elements_inside_loop_is_refused() {
    let cases = [
        r#"fn main() <Alloc> {
  mut ys: List[List[u64]] = [[1, 2], [3, 4]]
  loop v in ys {
    ys[0] = [9]
    _ = v.size
  }
}
"#,
        r#"fn main() <Alloc> {
  mut ys: List[List[u64]] = [[1, 2], [3, 4]]
  loop v in ys {
    ys = []
    _ = v.size
  }
}
"#,
        r#"use std.list (push)

fn main() <Alloc> {
  mut ys: List[List[u64]] = [[1, 2], [3, 4]]
  loop v in ys {
    push(mut ys, [9])
    _ = v.size
  }
}
"#,
        r#"fn bad_return() -> u64 <Alloc> {
  mut ys: List[List[u64]] = [[1, 2], [3, 4]]
  loop v in ys {
    ys = []
    if v.size > 0 { return v[0] }
    return 0
  }
  0
}

fn main() <Alloc> {
  _ = bad_return()
}
"#,
        r#"fn main() <Alloc> {
  mut ys: List[List[u64]] = [[1, 2], [3, 4]]
  mut x: u64 = 0
  loop v in ys {
    ys = []
    if v.size > 0 { x = v[0] }
    break
  }
  _ = x
}
"#,
        r#"fn main() <Alloc> {
  mut ys: List[List[u64]] = [[1, 2], [3, 4]]
  mut x: u64 = 0
  loop v in ys {
    ys[0] = [9]
    if v.size > 0 { x = v[0] }
    break
  }
  _ = x
}
"#,
    ];
    for bad in cases {
        let err = smith::check(bad.as_bytes())
            .expect_err("mutating list of owned elements inside loop must fail");
        assert!(
            err.iter().any(|e| e.message.contains("ys")),
            "unexpected error: {err:?}"
        );
    }

    let ok = r#"use std.console (Console, print)
use std.int (wrapping_add)

fn main() <Console, Alloc> {
  ys: List[List[u64]] = [[1, 2], [3, 4, 5]]
  mut nsum: u64 = 0
  loop v in ys {
    nsum = wrapping_add(nsum, v.size)
  }
  print("{nsum}")
}
"#;
    let out = run_poisoned(ok);
    assert_eq!(String::from_utf8_lossy(&out), "5\n");
}

const MULTI_BRANCH_LIST_JOIN_SOURCE: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

struct Row {
  name: str
  note: Option[str]
  tags: List[str]
  val: u64
}

struct Bundle {
  rows: List[Row]
  nums: List[u64]
  tag: u64
}

fn make_rows(base: u64, n: u64) -> List[Row] <Alloc> {
  mut xs: List[Row] = []
  loop i in 0..n {
    mut tags: List[str] = []
    push(mut tags, "t_{i}")
    push(mut xs, Row(
      name: "r_{i}",
      note: if i % 2 == 0 { .some("ok") } else { .none },
      tags: tags,
      val: wrapping_add(base, i),
    ))
  }
  xs
}

fn make_bundle(flag: bool, n: u64) -> Bundle <Alloc> {
  if flag {
    mut nums: List[u64] = []
    loop i in 0..n { push(mut nums, i) }
    Bundle(rows: make_rows(10, n), nums: nums, tag: wrapping_add(n, 100))
  } else {
    Bundle(rows: [], nums: [], tag: 0)
  }
}

fn sum_rows_with_churn(xs: List[Row]) -> u64 <Alloc> {
  c1 = make_rows(900, 2)
  c2 = make_rows(800, 4)
  _ = c1.size
  _ = c2.size
  mut total: u64 = 0
  loop r in xs {
    total = wrapping_add(total, r.val)
    total = wrapping_add(total, r.tags.size)
  }
  total
}

fn choose_bound(mode: u64, n: u64) -> List[Row] <Alloc> {
  xs: List[Row] = if mode == 1 {
    make_rows(10, n)
  } else if mode == 2 {
    mut ys: List[Row] = []
    loop i in 0..n {
      push(mut ys, Row(name: "b_{i}", note: .none, tags: ["a", "b"], val: wrapping_add(20, i)))
    }
    ys
  } else {
    []
  }
  xs
}

fn main() <Console, Alloc> {
  mut acc: u64 = 0
  // Test both odd and even list lengths (0..6) across bound and lent multi-branch joins.
  loop n in 0..6 {
    loop mode in 1..4 {
      bound = choose_bound(mode, n)
      acc = wrapping_add(acc, sum_rows_with_churn(bound))
      lent_sum = sum_rows_with_churn(if mode == 1 {
        make_rows(10, n)
      } else if mode == 2 {
        mut local: List[Row] = []
        loop i in 0..n {
          push(mut local, Row(name: "l_{i}", note: .some("x"), tags: ["k"], val: wrapping_add(30, i)))
        }
        local
      } else {
        []
      })
      acc = wrapping_add(acc, lent_sum)
    }
    b = make_bundle(n % 2 == 0, n)
    acc = wrapping_add(acc, sum_rows_with_churn(b.rows))
    acc = wrapping_add(acc, b.nums.size)
    tag_from_temp = (if n % 2 == 0 {
      make_bundle(true, n)
    } else {
      make_bundle(false, n)
    }).tag
    acc = wrapping_add(acc, tag_from_temp)
  }
  // Lending outer places across `if / else` must keep both outer lists alive.
  a = make_rows(1, 2)
  b = make_rows(5, 4)
  acc = wrapping_add(acc, sum_rows_with_churn(if true { a } else { b }))
  acc = wrapping_add(acc, sum_rows_with_churn(if false { a } else { b }))
  acc = wrapping_add(acc, wrapping_add(a.size, b.size))
  print("{acc}")
}
"#;

const LENT_COPY_STRUCT_PUSH_SOURCE: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

struct LabRow {
  id: str
  name: str
  unit: Option[str]
  note: Option[str]
  value: f64
  abnormal: bool
  seq: u64
}

fn build_labs(n: u64) -> List[LabRow] <Alloc> {
  mut xs: List[LabRow] = []
  loop i in 0..n {
    push(mut xs, LabRow(
      id: "id_{i}",
      name: if i % 2 == 0 { "z_lab_{i}" } else { "a_lab_{i}" },
      unit: .some("mg/dL"),
      note: if i % 2 == 0 { .some("ok") } else { .none },
      value: 10.0,
      abnormal: i == 0,
      seq: i,
    ))
  }
  xs
}

fn sort_labs(labs: mut List[LabRow]) {
  n = labs.size
  if n <= 1 { return }
  loop i in 1..n {
    loop k in 0..i {
      j = i - k
      if j > 0 and j < labs.size {
        if labs[j - 1].name > labs[j].name {
          tmp = labs[j - 1]
          labs[j - 1] = labs[j]
          labs[j] = tmp
        }
      }
    }
  }
}

fn filter_copy[T: Copy](xs: List[T], take_all: bool) -> List[T] <Alloc> {
  mut made: List[T] = []
  if take_all {
    loop x in xs {
      push(mut made, x)
    }
  }
  made
}

fn run_visit(n: u64, do_filter: bool) -> u64 <Alloc> {
  labs = build_labs(n)
  mut notable: List[LabRow] = []
  mut normal: List[LabRow] = []
  if do_filter {
    loop lab in labs {
      if lab.abnormal {
        push(mut notable, lab)
      } else {
        push(mut normal, lab)
      }
    }
  }
  // Allocate churn to expose any premature free of `labs` on the false branch.
  mut clobber: List[u64] = [999999999, 999999999, 999999999, 999999999, 999999999, 999999999]
  _ = clobber.size
  sort_labs(mut notable)
  sort_labs(mut normal)
  mut total: u64 = 0
  loop lab in notable {
    total = wrapping_add(total, wrapping_add(lab.name.size, lab.seq))
  }
  loop lab in normal {
    total = wrapping_add(total, wrapping_add(lab.name.size, lab.seq))
  }
  loop lab in labs {
    total = wrapping_add(total, wrapping_add(lab.name.size, lab.seq))
  }
  copied = filter_copy(labs, do_filter)
  total = wrapping_add(total, copied.size)
  total
}

fn main() <Console, Alloc> {
  mut acc: u64 = 0
  loop n in 0..6 {
    acc = wrapping_add(acc, run_visit(n, true))
    acc = wrapping_add(acc, run_visit(n, false))
  }
  print("{acc}")
}
"#;

/// Regression for `#2063` (1): multi-branch `if / else if / else` joins
/// producing `List[T]` (both odd and even lengths, bound and lent) and structs
/// with nested `List` fields must not free their result before use or leak.
fn multi_branch_if_list_join_and_nested_struct_no_uaf() {
    let out = run_poisoned(MULTI_BRANCH_LIST_JOIN_SOURCE);
    assert!(!out.is_empty());
    let program = smith::lower(MULTI_BRANCH_LIST_JOIN_SOURCE.as_bytes()).expect("compiles");
    let (_, peak) = scalar::run_peak_memory(&program, usize::MAX);
    assert!(
        peak <= 256 * 1024,
        "multi-branch list join leaked memory: peak = {peak} bytes"
    );
}

/// Regression for `#2063` (2): pushing lent `Copy` heap-owning structs from
/// `loop x in xs` into secondary `List[T]` buffers must neither mark the
/// iterated `List` as consumed (leaking it or freeing it on sibling branches)
/// nor corrupt it when sorting and reading afterwards.
fn pushing_lent_copy_structs_from_loop_into_secondary_lists_no_uaf_or_leak() {
    let out = run_poisoned(LENT_COPY_STRUCT_PUSH_SOURCE);
    assert!(!out.is_empty());
    let program = smith::lower(LENT_COPY_STRUCT_PUSH_SOURCE.as_bytes()).expect("compiles");
    let (_, peak) = scalar::run_peak_memory(&program, usize::MAX);
    assert!(
        peak <= 256 * 1024,
        "lent Copy struct push leaked iterated list: peak = {peak} bytes"
    );
}

/// Regression for `#2063`: verifies both multi-branch `if / else if / else`
/// `List[T]` joins and pushing lent `Copy` structs into secondary `List[T]`
/// buffers under poisoned host execution and AOT `--emit staticlib` execution.
fn multi_branch_list_join_and_lent_push_compiled_and_staticlib() {
    let Some(host) = Target::host() else {
        return;
    };
    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let dir = std::env::temp_dir().join(format!("smith_owned_2063_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    for (tag, source) in [
        ("list_join", MULTI_BRANCH_LIST_JOIN_SOURCE),
        ("lent_push", LENT_COPY_STRUCT_PUSH_SOURCE),
    ] {
        // 1. Poisoned evaluator vs poisoned host native executable.
        let mut program = smith::lower(source.as_bytes()).expect("compiles");
        handler::poison_freed(&mut program);
        let eval_out = scalar::run(&program);
        assert_eq!(eval_out.status, 0, "eval failed for {tag}");

        let bytes = host.emit(&program);
        let exe = crate::scratch::path(&format!("owned-2063-{tag}"));
        crate::executable::write(&exe, &bytes);
        let ran = crate::clock::output_within(&mut Command::new(&exe), true).unwrap();
        assert!(
            ran.status.success(),
            "native poisoned binary failed for {tag}: {:?}",
            ran.status
        );
        assert_eq!(
            ran.stdout, eval_out.stdout,
            "native poisoned output differed for {tag}"
        );

        // 2. AOT staticlib build & C-ABI execution.
        if !host.supports_staticlib() {
            continue;
        }
        let smith_path = dir.join(format!("{tag}.smith"));
        std::fs::write(&smith_path, source.as_bytes()).expect("write smith source");
        let archive = dir.join(format!("lib{tag}.a"));
        let built = crate::clock::output_within(
            Command::new(smith_bin)
                .arg("build")
                .arg(&smith_path)
                .arg("--emit")
                .arg("staticlib")
                .arg("--symbol-prefix")
                .arg(tag)
                .arg("-o")
                .arg(&archive),
            true,
        )
        .expect("run smith build --emit staticlib");
        assert!(
            built.status.success(),
            "staticlib build failed for {tag}: {}",
            String::from_utf8_lossy(&built.stderr)
        );

        let driver_c = dir.join(format!("{tag}_driver.c"));
        let driver_src = format!(
            r#"#include "{tag}.h"
#include <stdio.h>
static int32_t host_print(void* ctx, {tag}_instance* inst, int32_t stream, int32_t ptr, int32_t len) {{
    (void)ctx; (void)stream;
    uint8_t* mem = {tag}_memory_data(inst);
    size_t mlen = {tag}_memory_len(inst);
    if (!mem || ptr < 0 || len < 0 || (size_t)ptr + (size_t)len > mlen) return SMITH_AOT_ERR_TRAP;
    fwrite(mem + ptr, 1, (size_t)len, stdout);
    return SMITH_AOT_OK;
}}
int main(void) {{
    {tag}_hosts hosts = {{ .console_print = host_print }};
    {tag}_instance* inst = {tag}_new_with_hosts(&hosts, NULL);
    if (!inst) return 10;
    int32_t rc = {tag}_call_main(inst);
    {tag}_free(inst);
    return rc;
}}
"#
        );
        std::fs::write(&driver_c, driver_src).expect("write C driver");
        let driver_exe = dir.join(format!("{tag}_driver"));
        let cc_out = crate::clock::output_within(
            Command::new("cc")
                .arg("-O2")
                .arg(&driver_c)
                .arg(&archive)
                .arg(format!("-I{}", dir.display()))
                .arg("-lm")
                .arg("-o")
                .arg(&driver_exe),
            true,
        );
        if let Ok(cc_res) = cc_out
            && cc_res.status.success()
        {
            let aot_ran = crate::clock::output_within(&mut Command::new(&driver_exe), true)
                .expect("run staticlib driver");
            assert!(
                aot_ran.status.success(),
                "AOT staticlib trapped for {tag}: status={:?}",
                aot_ran.status
            );
            assert_eq!(
                aot_ran.stdout, eval_out.stdout,
                "AOT staticlib output differed for {tag}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression for review items on `#2063`:
/// 1. Mixed lent parameter + newly-owned arm under `Flow::Lend` frees only the
///    newly-owned arm without leaking and still enforces `Discard`.
/// 2. Mixed outer-owned-place / `mut` param + newly-owned arm under `Flow::Lend`
///    keeps the outer binding unmoved and live, including 3-branch `else if`.
/// 3. Nested 2-level field projections `(if c { make_outer() } else { ... }).inner.x`
///    and `.inner.xs.size` free the temporary `Outer` and `inner.xs` without leaking.
fn mixed_if_arms_and_nested_field_temp_match_no_uaf_or_leak() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

struct Inner {
  xs: List[u64]
  x: u64
}

struct Outer {
  inner: Inner
  extra: List[u64]
}

fn make_big(seed: u64) -> List[u64] <Alloc> {
  mut xs: List[u64] = with_capacity(128)
  push(mut xs, seed)
  push(mut xs, wrapping_add(seed, 1))
  xs
}

fn make_outer(seed: u64) -> Outer <Alloc> {
  Outer(inner: Inner(xs: make_big(seed), x: seed), extra: make_big(wrapping_add(seed, 100)))
}

fn sum_with_churn(xs: List[u64]) -> u64 <Alloc> {
  c = make_big(900)
  _ = c.size
  mut total: u64 = 0
  loop v in xs {
    total = wrapping_add(total, v)
  }
  total
}

fn mixed_lent_param(a: List[u64], cond: bool) -> u64 <Alloc> {
  (if cond { a } else { make_big(10) }).size
}

fn mixed_mut_param(b: mut List[u64], cond: bool) -> u64 <Alloc> {
  (if cond { make_big(20) } else { b }).size
}

fn main() <Console, Alloc> {
  mut acc: u64 = 0
  a: List[u64] = [1, 2, 3]
  mut b: List[u64] = [4, 5, 6, 7]
  loop i in 0..40 {
    cond = i % 2 == 0
    // 1. Mixed lent param + newly-owned arm (no leak on false, no UAF on true).
    acc = wrapping_add(acc, mixed_lent_param(a, cond))
    // 2. Mixed outer-owned place + newly-owned arm (a stays live & unmoved).
    n = (if cond { a } else { make_big(i) }).size
    acc = wrapping_add(acc, wrapping_add(a.size, n))
    // 3. Mixed mut param + newly-owned arm.
    m = mixed_mut_param(mut b, cond)
    acc = wrapping_add(acc, m)
    // 4. 3-branch mixed if / else if / else passed to lending callee, plus a
    //    non-tail `if` inside a mixed arm before a nested mixed `if / else`.
    mode = i % 3
    acc = wrapping_add(acc, sum_with_churn(if mode == 0 {
      a
    } else if mode == 1 {
      make_big(1)
    } else {
      b
    }))
    acc = wrapping_add(acc, sum_with_churn(if mode == 0 {
      a
    } else {
      seed = if cond { 10 } else { 20 }
      if mode == 1 { make_big(seed) } else { b }
    }))
    // 5. 2-level nested field projections over a temporary if/else struct.
    v = (if cond { make_outer(1) } else { make_outer(2) }).inner.x
    sz = (if cond { make_outer(3) } else { make_outer(4) }).inner.xs.size
    acc = wrapping_add(acc, wrapping_add(v, sz))
  }
  // Verify outer bindings are still intact after all mixed-arm lends.
  acc = wrapping_add(acc, a[0])
  if b.size > 0 {
    acc = wrapping_add(acc, b[0])
  }
  print("{acc}")
}
"#;
    let out = run_poisoned(source);
    assert!(!out.is_empty());
    let program = smith::lower(source.as_bytes()).expect("compiles");
    let (_, peak) = scalar::run_peak_memory(&program, usize::MAX);
    assert!(
        peak <= 256 * 1024,
        "mixed-arm if/else or nested field temp match leaked memory: peak = {peak} bytes"
    );

    // Mixed lent + newly-owned arm dropping a `without Discard` value must still be refused.
    let bad_discard = r#"struct Linear {
  xs: List[u64]
}
without Discard for Linear

fn f(a: Linear, cond: bool) -> u64 <Alloc> {
  (if cond { a } else { Linear(xs: [1, 2]) }).xs.size
}

fn main() <Alloc> {
  x = Linear(xs: [3])
  _ = f(x, true)
  ys = x.xs
  _ = ys.size
}
"#;
    let err = smith::check(bad_discard.as_bytes())
        .expect_err("dropping undiscardable value from mixed if/else arm must be refused");
    assert!(
        err.iter().any(|e| e.message.contains("Discard")),
        "unexpected error: {err:?}"
    );
}


