//! `std.list.with_capacity` returns an empty list with pre-allocated storage
//! for at least `cap` elements: `cap == 0` allocates nothing, the first `cap`
//! pushes do not reallocate, pushing past `cap` grows normally, non-`Copy`
//! elements work, `cap * elem_size` overflow fails cleanly, and executables
//! match the evaluator.

use smith::lower;
use smith::scalar;

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "with_capacity_zero_allocates_nothing_and_grows_on_push",
        with_capacity_zero_allocates_nothing_and_grows_on_push,
    ),
    (
        "with_capacity_preallocates_without_reallocating_for_first_cap_pushes",
        with_capacity_preallocates_without_reallocating_for_first_cap_pushes,
    ),
    (
        "with_capacity_grows_normally_when_pushed_past_cap",
        with_capacity_grows_normally_when_pushed_past_cap,
    ),
    (
        "with_capacity_works_with_non_copy_elements",
        with_capacity_works_with_non_copy_elements,
    ),
    (
        "with_capacity_overflow_fails_safely",
        with_capacity_overflow_fails_safely,
    ),
    (
        "with_capacity_works_with_qualified_and_explicit_type_calls",
        with_capacity_works_with_qualified_and_explicit_type_calls,
    ),
    (
        "with_capacity_in_arena_does_not_leak_across_rounds",
        with_capacity_in_arena_does_not_leak_across_rounds,
    ),
    (
        "with_capacity_without_type_is_refused_cleanly",
        with_capacity_without_type_is_refused_cleanly,
    ),
    (
        "with_capacity_proves_empty_size_for_unqualified_and_qualified_calls",
        with_capacity_proves_empty_size_for_unqualified_and_qualified_calls,
    ),
];

pub const MACHINE: &[Test] = &[(
    "with_capacity_executable_matches_evaluator",
    with_capacity_executable_matches_evaluator,
)];

fn run_eval(source: &str) -> (scalar::Outcome, Vec<usize>) {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for:\n{source}"));
    scalar::run_counting(&program, usize::MAX)
}

fn with_capacity_zero_allocates_nothing_and_grows_on_push() {
    let empty_only = "\
use std.console (Console, print)
use std.list (with_capacity)

fn main() <Console, Alloc> {
  xs: List[u64] = with_capacity(0)
  print(\"{xs.size}\")
}
";
    let (out, asked) = run_eval(empty_only);
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"0\n");
    let literal_empty = "\
use std.console (Console, print)

fn main() <Console, Alloc> {
  xs: List[u64] = []
  print(\"{xs.size}\")
}
";
    let (lit_out, lit_asked) = run_eval(literal_empty);
    assert_eq!(lit_out.stdout, b"0\n");
    assert_eq!(asked, lit_asked, "with_capacity(0) should allocate nothing");

    let push_after_zero = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

fn main() <Console, Alloc> {
  mut xs: List[u64] = with_capacity(0)
  loop i in 0..10 {
    push(mut xs, i)
  }
  mut sum: u64 = 0
  loop x in xs {
    sum = wrapping_add(sum, x)
  }
  print(\"{xs.size} {sum}\")
}
";
    let (out, _) = run_eval(push_after_zero);
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"10 45\n");
}

fn with_capacity_preallocates_without_reallocating_for_first_cap_pushes() {
    let make_src = |init: &str| {
        format!(
            "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

fn build() -> List[u64] <Alloc> {{
  mut xs: List[u64] = {init}
  mut keep: List[u64] = []
  loop i in 0..100 {{
    push(mut xs, i)
    push(mut keep, i)
  }}
  xs
}}

fn main() <Console, Alloc> {{
  xs = build()
  mut sum: u64 = 0
  loop i in 0..xs.size {{
    sum = wrapping_add(sum, xs[i])
  }}
  print(\"{{xs.size}} {{sum}}\")
}}
"
        )
    };
    let pre = make_src("with_capacity(100)");
    let (out, _) = run_eval(&pre);
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"100 4950\n");

    // Verify that `with_capacity(n)` followed by `n` pushes allocates only one
    // backing buffer (no reallocations).
    let single_buf = "\
use std.console (Console, print)
use std.list (push, with_capacity)

fn build(n: Nat) -> List[u64] <Alloc> {
  mut xs: List[u64] = with_capacity(n)
  loop i in 0..n {
    push(mut xs, i)
  }
  xs
}

fn main() <Console, Alloc> {
  xs = build(10000)
  if xs.size == 10000 {
    print(\"{xs.size} {xs[0]} {xs[9999]}\")
  }
}
";
    let (out, asked) = run_eval(single_buf);
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"10000 0 9999\n");
    let total_bytes: usize = asked.iter().sum();
    // 10,000 * 8 = 80,000 bytes; without reallocation, one piece (<= 256 KB) suffices.
    assert!(
        total_bytes <= 256 * 1024,
        "expected no reallocation for 10,000 u64s, asked {asked:?} ({total_bytes} bytes)"
    );
}

fn with_capacity_grows_normally_when_pushed_past_cap() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

fn main() <Console, Alloc> {
  mut xs: List[u64] = with_capacity(4)
  loop i in 0..30 {
    push(mut xs, i * 3)
  }
  mut sum: u64 = 0
  loop i in 0..xs.size {
    sum = wrapping_add(sum, xs[i])
  }
  if xs.size == 30 {
    print(\"{xs.size} {xs[0]} {xs[29]} {sum}\")
  }
}
";
    let (out, _) = run_eval(source);
    assert_eq!(out.status, 0);
    // sum(3 * i for i in 0..30) = 3 * 435 = 1305
    assert_eq!(out.stdout, b"30 0 87 1305\n");
}

fn with_capacity_works_with_non_copy_elements() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

fn main() <Console, Alloc> {
  mut rows: List[List[u64]] = with_capacity(5)
  loop r in 0..8 {
    mut row: List[u64] = with_capacity(3)
    loop c in 0..3 {
      push(mut row, r * 10 + c)
    }
    push(mut rows, take row)
  }
  mut total: u64 = 0
  loop row in rows {
    loop x in row {
      total = wrapping_add(total, x)
    }
  }
  print(\"{rows.size} {total}\")
}
";
    let (out, _) = run_eval(source);
    assert_eq!(out.status, 0);
    // 8 rows * (3 * 10 * r + 0+1+2): sum(r=0..8) = 28 -> 30*28 + 8*3 = 840 + 24 = 864
    assert_eq!(out.stdout, b"8 864\n");
}

fn with_capacity_overflow_fails_safely() {
    // 2^61 * 8 would wrap to 0 in 64-bit arithmetic if unchecked; u64::MAX has
    // the top bit set (TRY flag). Both must fail cleanly without corrupting memory.
    for cap in ["2305843009213693952", "18446744073709551615"] {
        let source = format!(
            "\
use std.list (with_capacity)

fn main() <Alloc> {{
  xs: List[u64] = with_capacity({cap})
  _ = xs.size
}}
"
        );
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        let (outcome, _) = scalar::run_counting(&program, 1 << 20);
        assert_ne!(
            outcome.status, 0,
            "overflowing with_capacity({cap}) must fail cleanly"
        );
    }
}

fn with_capacity_works_with_qualified_and_explicit_type_calls() {
    let source = "\
use std.console (Console, print)
use std.list
use std.list (push, with_capacity)

fn main() <Console, Alloc> {
  mut a: List[u64] = list.with_capacity(4)
  push(mut a, 10)
  push(mut a, 20)
  mut b = with_capacity[u64](4)
  push(mut b, 30)
  if a.size == 2 and b.size == 1 {
    print(\"{a.size} {a[0]} {a[1]} {b.size} {b[0]}\")
  }
}
";
    let (out, _) = run_eval(source);
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"2 10 20 1 30\n");
}

fn with_capacity_in_arena_does_not_leak_across_rounds() {
    let make = |rounds: u64| {
        format!(
            "\
use std.alloc (arena)
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

fn round(n: Nat) -> u64 {{
  with arena()
  mut xs: List[u64] = with_capacity(n)
  loop i in 0..n {{
    push(mut xs, i)
  }}
  mut sum: u64 = 0
  loop x in xs {{
    sum = wrapping_add(sum, x)
  }}
  sum
}}

fn main() <Console, Alloc> {{
  mut total: u64 = 0
  loop _ in 0..{rounds} {{
    total = wrapping_add(total, round(64))
  }}
  print(\"{{total}}\")
}}
"
        )
    };
    let (out_few, asked_few) = run_eval(&make(5));
    let (out_many, asked_many) = run_eval(&make(50));
    assert_eq!(out_few.status, 0);
    assert_eq!(out_many.status, 0);
    // sum(0..64) = 2016
    assert_eq!(out_few.stdout, b"10080\n");
    assert_eq!(out_many.stdout, b"100800\n");
    assert_eq!(
        asked_few.len(),
        asked_many.len(),
        "arena rounds should not leak: few={asked_few:?}, many={asked_many:?}"
    );
}

fn with_capacity_executable_matches_evaluator() {
    let source = "\
use std.alloc (arena)
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push, with_capacity)

fn sum_in_arena(cap: Nat, count: Nat) -> u64 {
  with arena()
  mut xs: List[u64] = with_capacity(cap)
  loop i in 0..count {
    push(mut xs, i)
  }
  mut s: u64 = 0
  loop x in xs {
    s = wrapping_add(s, x)
  }
  s
}

fn main() <Console, Alloc> {
  a = sum_in_arena(0, 10)
  b = sum_in_arena(32, 32)
  c = sum_in_arena(8, 25)
  mut nested: List[List[u64]] = with_capacity(4)
  loop i in 0..6 {
    mut inner: List[u64] = with_capacity(2)
    push(mut inner, i)
    push(mut inner, i * 2)
    push(mut nested, take inner)
  }
  mut ns: u64 = 0
  loop row in nested {
    loop x in row {
      ns = wrapping_add(ns, x)
    }
  }
  print(\"{a} {b} {c} {ns}\")
}
";
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let eval = scalar::run(&program);
    assert_eq!(eval.status, 0);
    assert_eq!(eval.stdout, b"45 496 300 45\n");
    for target in runnable() {
        runs_as(source.as_bytes(), target, &eval);
    }
}

fn with_capacity_without_type_is_refused_cleanly() {
    let unqualified = "\
use std.list (with_capacity)

fn main() <Alloc> {
  xs = with_capacity(10)
  _ = xs.size
}
";
    let qualified = "\
use std.list

fn main() <Alloc> {
  xs = list.with_capacity(10)
  _ = xs.size
}
";
    for (label, source) in [("unqualified", unqualified), ("qualified", qualified)] {
        let Err(errors) = lower(source.as_bytes()) else {
            panic!("{label} with_capacity(10) without type annotation must be refused");
        };
        assert!(
            errors.iter().any(|e| e.message.contains("with_capacity")),
            "expected error naming `with_capacity` for {label}, got: {errors:?}"
        );
    }
}

fn with_capacity_proves_empty_size_for_unqualified_and_qualified_calls() {
    let source = "\
use std.console (Console, print)
use std.list
use std.list (with_capacity)

fn require_empty(xs: List[u64]) -> Nat
  requires xs.size == 0
{
  xs.size
}

fn main() <Console, Alloc> {
  a: List[u64] = with_capacity(4)
  b: List[u64] = list.with_capacity(8)
  x = require_empty(a)
  y = require_empty(b)
  print(\"{x} {y}\")
}
";
    let (out, _) = run_eval(source);
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"0 0\n");
}
