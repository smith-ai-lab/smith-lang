//! Seeded property-based testing (`Gen`, `forall`, `forall_check`, and
//! automatic choice-tape shrinking) in `std.test`.

use smith::{lower, scalar};

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "property_generators_and_combinators_pass_over_all_primitives",
        property_generators_and_combinators_pass_over_all_primitives,
    ),
    (
        "property_deterministic_replay_by_seed",
        property_deterministic_replay_by_seed,
    ),
    (
        "property_shrinks_ints_nats_and_options_to_minimal_counterexamples",
        property_shrinks_ints_nats_and_options_to_minimal_counterexamples,
    ),
    (
        "property_shrinks_strings_and_lists_to_minimal_counterexamples",
        property_shrinks_strings_and_lists_to_minimal_counterexamples,
    ),
    (
        "property_shrinks_through_map_flat_map_and_filter_preserving_invariants",
        property_shrinks_through_map_flat_map_and_filter_preserving_invariants,
    ),
    (
        "property_impossible_filter_and_empty_generators_fail_cleanly",
        property_impossible_filter_and_empty_generators_fail_cleanly,
    ),
    (
        "property_forall_check_with_expect",
        property_forall_check_with_expect,
    ),
];

pub const MACHINE: &[Test] = &[(
    "smith_test_runs_forall_and_forall_check_with_shrunk_counterexamples",
    smith_test_runs_forall_and_forall_check_with_shrunk_counterexamples,
)];

fn run_smith(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(
        out.status,
        0,
        "program exited with {}:\nstdout:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn property_generators_and_combinators_pass_over_all_primitives() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_mul)
use std.list (contains)
use std.test (
  Failed,
  ascii_text,
  bool_gen,
  constant,
  expect_ok,
  filter,
  flat_map,
  forall,
  forall_check,
  int_range,
  list_of,
  map,
  nat_range,
  one_of,
  option_of,
  text_gen,
)

fn is_ok(r: Result[(), Failed]) -> bool {
  match r {
    .ok(_) { true }
    .err(_) { false }
  }
}

fn main() <Console, Alloc> {
  // int_range
  r_int = forall(int_range(-50, 50), trials: 40, seed: 11) { n ->
    n >= -50 and n <= 50
  }
  print("int:{is_ok(r_int)}")

  // nat_range
  r_nat = forall(nat_range(5, 25), trials: 40, seed: 12) { n ->
    n >= 5 and n <= 25
  }
  print("nat:{is_ok(r_nat)}")

  // bool_gen
  r_bool = forall(bool_gen(), trials: 20, seed: 13) { b ->
    b == true or b == false
  }
  print("bool:{is_ok(r_bool)}")

  // ascii_text
  r_ascii = forall(ascii_text(12), trials: 30, seed: 14) { s ->
    s.size <= 12
  }
  print("ascii:{is_ok(r_ascii)}")

  // text_gen (UTF-8)
  r_text = forall(text_gen(10), trials: 30, seed: 15) { s ->
    s.size <= 40
  }
  print("text:{is_ok(r_text)}")

  // list_of
  r_list = forall(list_of(int_range(0, 10), 8), trials: 30, seed: 16) { xs ->
    mut ok = xs.size <= 8
    loop i in 0..xs.size {
      if xs[i] < 0 or xs[i] > 10 { ok = false }
    }
    ok
  }
  print("list:{is_ok(r_list)}")

  // option_of
  r_opt = forall(option_of(nat_range(1, 5)), trials: 30, seed: 17) { opt ->
    match opt {
      .none { true }
      .some(v) { v >= 1 and v <= 5 }
    }
  }
  print("opt:{is_ok(r_opt)}")

  // one_of
  choices: List[Int] = [10, 20, 30]
  r_one = forall(one_of(take choices), trials: 30, seed: 18) { v ->
    v == 10 or v == 20 or v == 30
  }
  print("one_of:{is_ok(r_one)}")

  // constant
  c_val: Int = 42
  r_const = forall(constant(c_val), trials: 10, seed: 19) { v -> v == 42 }
  print("const:{is_ok(r_const)}")

  // map
  r_map = forall(map(int_range(0, 20), { n: Int -> wrapping_mul(n, 2) }), trials: 30, seed: 20) { v ->
    v >= 0 and v <= 40 and v % 2 == 0
  }
  print("map:{is_ok(r_map)}")

  // flat_map: generate lo in 0..=10, then hi in lo..=20
  r_fmap = forall(
    flat_map(int_range(0, 10), { lo: Int -> int_range(lo, 20) }),
    trials: 30,
    seed: 21,
  ) { hi ->
    hi >= 0 and hi <= 20
  }
  print("flat_map:{is_ok(r_fmap)}")

  // filter
  r_filt = forall(filter(int_range(0, 50), { n: Int -> n % 2 == 0 }), trials: 30, seed: 22) { n ->
    n % 2 == 0
  }
  print("filter:{is_ok(r_filt)}")

  // forall_check with expect_ok
  r_chk = forall_check(int_range(0, 30), trials: 25, seed: 23) { n ->
    res: Result[Int, str] = if n >= 0 and n <= 30 { .ok(n) } else { .err("out of range") }
    _ = try expect_ok(res)
    .ok(())
  }
  print("check:{is_ok(r_chk)}")
}
"#;
    let out = run_smith(source);
    for expected in [
        "int:true",
        "nat:true",
        "bool:true",
        "ascii:true",
        "text:true",
        "list:true",
        "opt:true",
        "one_of:true",
        "const:true",
        "map:true",
        "flat_map:true",
        "filter:true",
        "check:true",
    ] {
        assert!(
            out.lines().any(|l| l == expected),
            "missing `{expected}` in:\n{out}"
        );
    }
}

fn property_deterministic_replay_by_seed() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, forall, int_range)

fn check_msg(r: Result[(), Failed]) -> str {
  match r {
    .ok(_) { "OK" }
    .err(f) { f.check }
  }
}

fn main() <Console, Alloc> {
  // Same seed must produce identical failure output (trial, shrinks, counterexample).
  a = check_msg(forall(int_range(0, 1000), trials: 50, seed: 777) { n -> n < 17 })
  b = check_msg(forall(int_range(0, 1000), trials: 50, seed: 777) { n -> n < 17 })
  print("same:{a == b}")
  print("a:{a}")
}
"#;
    let out = run_smith(source);
    assert!(out.contains("same:true\n"), "{out}");
    assert!(out.contains("seed: 777"), "{out}");
    assert!(out.contains("counterexample: 17"), "{out}");
}

fn property_shrinks_ints_nats_and_options_to_minimal_counterexamples() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, forall, int_range, nat_range, option_of)

fn check_msg(r: Result[(), Failed]) -> str {
  match r {
    .ok(_) { "OK" }
    .err(f) { f.check }
  }
}

fn main() <Console, Alloc> {
  // Positive threshold shrinks to 10.
  m1 = check_msg(forall(int_range(0, 500), trials: 60, seed: 5) { n -> n < 10 })
  print("pos:{m1}")

  // Negative threshold shrinks to -10.
  m2 = check_msg(forall(int_range(-500, 500), trials: 60, seed: 9) { n -> n > -10 })
  print("neg:{m2}")

  // Zero failure shrinks to 0.
  m3 = check_msg(forall(int_range(-100, 100), trials: 60, seed: 3) { n -> n > 50 })
  print("zero:{m3}")

  // Nat threshold shrinks to 7.
  m4 = check_msg(forall(nat_range(0, 200), trials: 60, seed: 11) { n -> n < 7 })
  print("nat:{m4}")

  // Option shrinks `.some(x)` -> `.none` when `.none` fails, or `.some(10)` when `.none` passes.
  m5 = check_msg(forall(option_of(int_range(0, 100)), trials: 60, seed: 13) { opt ->
    match opt {
      .none { true }
      .some(v) { v < 10 }
    }
  })
  print("opt_some:{m5}")
}
"#;
    let out = run_smith(source);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines.iter().any(|l| l.starts_with("pos:") && l.contains("counterexample: 10")),
        "{out}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("neg:") && l.contains("counterexample: -10")),
        "{out}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("zero:") && l.contains("counterexample: 0")),
        "{out}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("nat:") && l.contains("counterexample: 7")),
        "{out}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("opt_some:") && l.contains("counterexample: .some(10)")),
        "{out}"
    );
}

fn property_shrinks_strings_and_lists_to_minimal_counterexamples() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (contains)
use std.test (Failed, ascii_text, forall, int_range, list_of)

fn check_msg(r: Result[(), Failed]) -> str {
  match r {
    .ok(_) { "OK" }
    .err(f) { f.check }
  }
}

fn list_sum(xs: List[Int]) -> Int {
  mut total: Int = 0
  loop i in 0..xs.size {
    total = wrapping_add(total, xs[i])
  }
  total
}

fn main() <Console, Alloc> {
  // String length predicate shrinks to length 3 with minimal ASCII char (' ').
  ms = check_msg(forall(ascii_text(16), trials: 50, seed: 4) { s -> s.size < 3 })
  print("str_len:{ms}")

  // List length predicate shrinks to [0, 0].
  ml1 = check_msg(forall(list_of(int_range(0, 50), 10), trials: 50, seed: 6) { xs -> xs.size < 2 })
  print("list_len:{ml1}")

  // List element predicate shrinks to [5].
  ml2 = check_msg(forall(list_of(int_range(0, 12), 10), trials: 100, seed: 8) { xs ->
    not contains(xs, 5)
  })
  print("list_elem:{ml2}")

  // List sum predicate shrinks to [20].
  ml3 = check_msg(forall(list_of(int_range(0, 40), 8), trials: 80, seed: 10) { xs ->
    list_sum(xs) < 20
  })
  print("list_sum:{ml3}")
}
"#;
    let out = run_smith(source);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("str_len:") && l.contains("counterexample: \"   \"")),
        "{out}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("list_len:") && l.contains("counterexample: [0, 0]")),
        "{out}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("list_elem:") && l.contains("counterexample: [5]")),
        "{out}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("list_sum:") && l.contains("counterexample: [20]")),
        "{out}"
    );
}

fn property_shrinks_through_map_flat_map_and_filter_preserving_invariants() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_mul)
use std.test (Failed, filter, flat_map, forall, int_range, map)

fn check_msg(r: Result[(), Failed]) -> str {
  match r {
    .ok(_) { "OK" }
    .err(f) { f.check }
  }
}

fn main() <Console, Alloc> {
  // filter(even) with predicate `n < 15` must shrink to 16 (smallest even >= 15), NOT 15!
  mf = check_msg(
    forall(filter(int_range(0, 100), { n: Int -> n % 2 == 0 }), trials: 60, seed: 21) { n -> n < 15 },
  )
  print("filter:{mf}")

  // map(n -> n * 3) with predicate `v < 10` must shrink to 12 (3 * 4).
  mm = check_msg(
    forall(map(int_range(0, 50), { n: Int -> wrapping_mul(n, 3) }), trials: 60, seed: 22) { v -> v < 10 },
  )
  print("map:{mm}")

  // flat_map: generate lo in 0..=20, then value in lo..=40; failing when v >= 15 shrinks to 15.
  mfm = check_msg(
    forall(
      flat_map(int_range(0, 20), { lo: Int -> int_range(lo, 40) }),
      trials: 80,
      seed: 23,
    ) { v ->
      v < 15
    },
  )
  print("flat_map:{mfm}")
}
"#;
    let out = run_smith(source);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("filter:") && l.contains("counterexample: 16")),
        "{out}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("map:") && l.contains("counterexample: 12")),
        "{out}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("flat_map:") && l.contains("counterexample: 15")),
        "{out}"
    );
}

fn property_impossible_filter_and_empty_generators_fail_cleanly() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, filter, forall, int_range, one_of)

fn check_msg(r: Result[(), Failed]) -> str {
  match r {
    .ok(_) { "OK" }
    .err(f) { f.check }
  }
}

fn main() <Console, Alloc> {
  // Impossible filter terminates via bounded max_tries and returns .err.
  m1 = check_msg(
    forall(filter(int_range(0, 10), { _ -> false }, max_tries: 8), trials: 5, seed: 1) { _ -> true },
  )
  print("impossible:{m1}")

  // Empty range returns .err cleanly.
  m2 = check_msg(forall(int_range(10, 5), trials: 5, seed: 2) { _ -> true })
  print("empty_range:{m2}")

  // Empty one_of returns .err cleanly.
  empty: List[Int] = []
  m3 = check_msg(forall(one_of(take empty), trials: 5, seed: 3) { _ -> true })
  print("empty_one_of:{m3}")
}
"#;
    let out = run_smith(source);
    for prefix in ["impossible:", "empty_range:", "empty_one_of:"] {
        assert!(
            out.lines()
                .any(|l| l.starts_with(prefix) && l.contains("generator produced no value")),
            "missing `{prefix}` failure in:\n{out}"
        );
    }
}

fn property_forall_check_with_expect() {
    let source = r#"use std.console (Console, print)
use std.test (Failed, expect, forall_check, int_range)

fn main() <Console, Alloc> {
  r_pass = forall_check(int_range(0, 30), trials: 25, seed: 23) { n ->
    try expect { n >= 0 }
    expect { n <= 30 }
  }
  match r_pass {
    .ok(_) { print("pass:ok") }
    .err(f) { print("pass:err:{f.check}") }
  }

  r_fail = forall_check(int_range(0, 100), trials: 50, seed: 31) { n ->
    expect { n < 10 }
  }
  match r_fail {
    .ok(_) { print("fail:unexpected") }
    .err(f) {
      print("fail:{f.check}")
      match f.sides {
        .some(s) { print("sides:{s.left}|{s.right}") }
        .none { print("sides:none") }
      }
    }
  }
}
"#;
    let out = run_smith(source);
    assert!(out.contains("pass:ok\n"), "{out}");
    assert!(
        out.lines().any(|l| l.starts_with("fail:")
            && l.contains("n < 10")
            && l.contains("seed: 31")
            && l.contains("counterexample: 10")),
        "{out}"
    );
    assert!(out.contains("sides:10|10\n"), "{out}");
}

fn smith_test_runs_forall_and_forall_check_with_shrunk_counterexamples() {
    let dir = folder("std_test_property_runner");
    std::fs::write(
        dir.join("prop_test.smith"),
        r#"use std.test (Failed, expect, forall, forall_check, int_range, list_of)

fn test_pass_property() -> Result[(), Failed] {
  forall(int_range(-20, 20), trials: 30, seed: 42) { n ->
    n + 0 == n
  }
}

fn test_fail_forall_shrinks() -> Result[(), Failed] {
  forall(int_range(0, 200), trials: 50, seed: 99) { n ->
    n < 12
  }
}

fn test_fail_forall_check_with_expect() -> Result[(), Failed] {
  forall_check(list_of(int_range(0, 30), 8), trials: 50, seed: 7) { xs ->
    expect { xs.size < 2 }
  }
}
"#,
    )
    .unwrap();

    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(1), "{}", stderr(&ran));
    let out = String::from_utf8_lossy(&ran.stdout);
    let err = stderr(&ran);
    assert!(
        out.contains("passed prop_test.smith test_pass_property"),
        "{out}"
    );
    assert!(
        out.contains("failed prop_test.smith test_fail_forall_shrinks"),
        "{out}"
    );
    assert!(
        out.contains("failed prop_test.smith test_fail_forall_check_with_expect"),
        "{out}"
    );
    assert!(
        err.contains("seed: 99") && err.contains("counterexample: 12"),
        "{err}"
    );
    assert!(
        err.contains("seed: 7")
            && err.contains("counterexample: [0, 0]")
            && err.contains("xs.size < 2"),
        "{err}"
    );
}
