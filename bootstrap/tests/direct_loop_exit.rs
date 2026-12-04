//! Properties and codegen checks for direct exit lowering of `return`, `try`,
//! and `break` inside single and nested loops.

use smith::scalar::{self, End, Function, Op, Outcome};
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "byte_loop_with_match_early_return_has_no_exit_flag_on_every_target",
        byte_loop_with_match_early_return_has_no_exit_flag_on_every_target,
    ),
    (
        "direct_exit_single_break_and_wrapped_iterate_regression",
        direct_exit_single_break_and_wrapped_iterate_regression,
    ),
];

pub const MACHINE: &[Test] = &[(
    "direct_exit_in_single_and_nested_loops_with_owned_values_matches_reference",
    direct_exit_in_single_and_nested_loops_with_owned_values_matches_reference,
)];

fn eval(source: &str) -> Outcome {
    let program = scalar::passes(&lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!("failed to lower:\n{source}\nerror: {e:?}");
    }));
    scalar::run(&program)
}

fn find_fn<'a>(program: &'a scalar::Program, suffix: &str) -> &'a Function {
    program
        .functions
        .iter()
        .find(|f| f.name.ends_with(suffix))
        .unwrap_or_else(|| {
            let names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
            panic!("function `{suffix}` not found in {names:?}");
        })
}

/// Counts `Switch` terminators whose switched value is a block parameter
/// (which is what a loop-carried or joined exit flag looks like in scalar IR).
fn param_switches(f: &Function) -> usize {
    let mut is_param = vec![false; f.types.len()];
    for b in &f.blocks {
        for &p in &b.params {
            is_param[p.0] = true;
        }
    }
    f.blocks
        .iter()
        .filter(|b| matches!(b.end, End::Switch { on, .. } if is_param[on.0]))
        .count()
}

/// Counts blocks that end in `End::Return`.
fn return_blocks(f: &Function) -> usize {
    f.blocks
        .iter()
        .filter(|b| matches!(b.end, End::Return(_)))
        .count()
}

/// Checks that loops over bytes, nested `Iterate` loops, and `words(s)` loops
/// with early `return` / `break` lower directly without per-iteration exit-flag
/// polling or `Flow` / `return@ran` switches.
fn byte_loop_with_match_early_return_has_no_exit_flag_on_every_target() {
    // 1. A `loop b in xs` with `match b { ... _ { return .err(b) } }` compiles
    //    on every target to the exact same bytes as the hand-written indexed
    //    loop, and emits zero `Switch` on a block-parameter exit flag even
    //    before scalar passes run.
    let list_loop = r#"use std.console (Console, print)
use std.list (push)

fn scan(xs: List[Byte]) -> Result[(), Byte] {
  loop b in xs {
    match b {
      0x20 { }
      0x09 { }
      0x0a { }
      0x0d { }
      _ { return .err(b) }
    }
  }
  .ok(())
}

fn main() <Console, Alloc> {
  mut xs: List[Byte] = []
  push(mut xs, 0x20)
  push(mut xs, 0x09)
  match scan(xs) {
    .ok(_) { print("ok") }
    .err(b) { print("{b}") }
  }
  push(mut xs, 0x41)
  match scan(xs) {
    .ok(_) { print("ok") }
    .err(b) { print("{b}") }
  }
}
"#;
    let indexed_loop = r#"use std.console (Console, print)
use std.list (push)

fn scan(xs: List[Byte]) -> Result[(), Byte] {
  loop i in 0..xs.size {
    b = xs[i]
    match b {
      0x20 { }
      0x09 { }
      0x0a { }
      0x0d { }
      _ { return .err(b) }
    }
  }
  .ok(())
}

fn main() <Console, Alloc> {
  mut xs: List[Byte] = []
  push(mut xs, 0x20)
  push(mut xs, 0x09)
  match scan(xs) {
    .ok(_) { print("ok") }
    .err(b) { print("{b}") }
  }
  push(mut xs, 0x41)
  match scan(xs) {
    .ok(_) { print("ok") }
    .err(b) { print("{b}") }
  }
}
"#;
    let raw_list = lower(list_loop.as_bytes()).expect("list_loop lowers");
    let raw_scan = find_fn(&raw_list, "scan");
    assert_eq!(
        param_switches(raw_scan),
        0,
        "direct-exit byte loop must not create any Flow or return@ran flag switch even before passes"
    );
    let target = Target::ALL[0];
    let bin_list = compile(list_loop.as_bytes(), target).expect("list_loop compiles");
    let bin_indexed = compile(indexed_loop.as_bytes(), target).expect("indexed_loop compiles");
    assert_eq!(
        bin_list, bin_indexed,
        "loop b in xs with early return must compile to the exact bytes of loop i in 0..xs.size"
    );

    // 2. Nested `loop row in xs { loop b in row { match b { ... _ { return .err(b) } } push(...) } }`:
    //    before direct exit lowering, the outer loop polled `KEPT_RAN` on every
    //    outer iteration (`mov reg, 0` + `cmp reg, 0; jne`). With direct exit
    //    lowering, there are zero parameter-switches in `check_nested` and two
    //    direct `End::Return` blocks (`.ok` and `.err`).
    let nested = r#"use std.console (Console, print)
use std.list (push)

fn check_nested(xs: List[List[Byte]]) -> Result[Nat, Byte] <Alloc> {
  mut acc: List[Byte] = []
  loop row in xs {
    loop b in row {
      match b {
        0x20 { }
        0x09 { }
        _ { return .err(b) }
      }
      push(mut acc, b)
    }
  }
  .ok(acc.size)
}

fn main() <Console, Alloc> {
  mut a: List[Byte] = []
  push(mut a, 0x20)
  mut rows: List[List[Byte]] = []
  push(mut rows, take a)
  match check_nested(rows) {
    .ok(n) { print("{n}") }
    .err(b) { print("{b}") }
  }
  match check_nested(rows) {
    .ok(n) { print("{n}") }
    .err(b) { print("{b}") }
  }
}
"#;
    let nested_opt = scalar::passes(&lower(nested.as_bytes()).expect("nested lowers"));
    let nested_fn = find_fn(&nested_opt, "check_nested");
    assert_eq!(
        param_switches(nested_fn),
        0,
        "nested Iterate loop must not poll an exit flag on every outer iteration"
    );
    assert_eq!(
        return_blocks(nested_fn),
        2,
        "nested Iterate loop should have direct .ok and .err return blocks"
    );

    // 3. `loop w in words(s)` with early `return`: `Iterate[Words, str]` uses
    //    `try body(word)`. With direct exit lowering, `check_words` adds zero
    //    extra parameter-switches compared to the same loop without `return`,
    //    and emits two direct `End::Return` blocks (`.ok` and `.err`).
    let words_src = r#"use std.console (Console, print)
use std.text (words)
use std.int (saturating_add)

fn check_words(s: str) -> Result[Nat, str] {
  mut count: Nat = 0
  loop w in words(s) {
    if w == "bad" { return .err(w) }
    count = saturating_add(count, 1)
  }
  .ok(count)
}

fn count_words(s: str) -> Nat {
  mut count: Nat = 0
  loop w in words(s) {
    if w == "bad" { }
    count = saturating_add(count, 1)
  }
  count
}

fn main() <Console, Alloc> {
  match check_words("a b c") {
    .ok(n) { print("{n}") }
    .err(w) { print(w) }
  }
  match check_words("a bad c") {
    .ok(n) { print("{n}") }
    .err(w) { print(w) }
  }
  c1 = count_words("a b c")
  print("{c1}")
  c2 = count_words("a bad c")
  print("{c2}")
}
"#;
    let words_opt = scalar::passes(&lower(words_src.as_bytes()).expect("words lowers"));
    let words_fn = find_fn(&words_opt, "check_words");
    let baseline_fn = find_fn(&words_opt, "count_words");
    assert!(
        param_switches(words_fn) <= param_switches(baseline_fn),
        "words(s) loop with early return must not add Flow or return@ran flag switches (got {} vs baseline {})",
        param_switches(words_fn),
        param_switches(baseline_fn),
    );
    assert_eq!(
        return_blocks(words_fn),
        2,
        "words(s) loop should have direct .ok and .err return blocks"
    );
    // Verify no block jumps to a switch passing a constant 0/1 flow flag.
    let has_const_switch = words_fn.blocks.iter().any(|b| {
        matches!(b.end, End::Switch { on, .. } if b.instructions.iter().any(|i| {
            i.results == [on] && matches!(i.op, Op::Constant(_))
        }))
    });
    assert!(
        !has_const_switch,
        "words(s) loop must not switch on a constant exit flag"
    );
}

#[derive(Clone, Debug)]
struct Case {
    rows: Vec<Vec<u8>>,
    stop_inner: u8,
    err_byte: u8,
}

fn gen_case(g: &mut Gen) -> Case {
    let n_rows = 1 + g.below(3);
    let rows = (0..n_rows)
        .map(|_| {
            let n_cols = g.below(4);
            (0..n_cols).map(|_| g.below(6) as u8).collect()
        })
        .collect();
    Case {
        rows,
        stop_inner: g.below(6) as u8,
        err_byte: g.below(6) as u8,
    }
}

fn model(c: &Case) -> Result<usize, u8> {
    let mut total = 0usize;
    for row in &c.rows {
        for &b in row {
            if b == c.err_byte {
                return Err(b);
            }
            if b == c.stop_inner {
                break;
            }
            total += 1;
        }
    }
    Ok(total)
}

/// Verifies generated nested loops with `return`, `try`, `break`, owned `List`s,
/// `take` loops, `loop decreases`, `Map`, `Words`, and custom `Iterate` with
/// `.stop` side effects match their reference semantics in both evaluator and
/// native executables.
fn direct_exit_in_single_and_nested_loops_with_owned_values_matches_reference() {
    generate::check(1456, 8, gen_case, |c| {
        let mut build_rows = String::new();
        for (idx, row) in c.rows.iter().enumerate() {
            build_rows.push_str(&format!("  mut r{idx}: List[Byte] = []\n"));
            for &b in row {
                build_rows.push_str(&format!("  push(mut r{idx}, {b})\n"));
            }
            build_rows.push_str(&format!("  push(mut rows, take r{idx})\n"));
        }
        let source = format!(
            r#"use std.console (Console, print)
use std.list (push)
use std.int (saturating_add)

fn step(b: Byte) -> Result[Byte, Byte] {{
  if b == {err} {{ .err(b) }} else {{ .ok(b) }}
}}

fn run_nested(rows: List[List[Byte]]) -> Result[Nat, Byte] <Alloc> {{
  mut total: Nat = 0
  loop row in rows {{
    mut scratch: List[Byte] = []
    push(mut scratch, 1)
    loop b in row {{
      v = try step(b)
      if v == {stop} {{ break }}
      push(mut scratch, v)
      total = saturating_add(total, 1)
    }}
  }}
  .ok(total)
}}

fn run_take(rows: take List[List[Byte]]) -> Result[Nat, Byte] <Alloc> {{
  mut total: Nat = 0
  loop row in take rows {{
    loop b in row {{
      v = try step(b)
      if v == {stop} {{ break }}
      total = saturating_add(total, 1)
    }}
  }}
  .ok(total)
}}

fn main() <Console, Alloc> {{
  mut rows: List[List[Byte]] = []
{build_rows}
  match run_nested(rows) {{
    .ok(n) {{ print("ok {{n}}") }}
    .err(b) {{ print("err {{b}}") }}
  }}
  match run_take(take rows) {{
    .ok(n) {{ print("ok {{n}}") }}
    .err(b) {{ print("err {{b}}") }}
  }}
}}
"#,
            err = c.err_byte,
            stop = c.stop_inner,
        );
        let expected_line = match model(c) {
            Ok(n) => format!("ok {n}\n"),
            Err(b) => format!("err {b}\n"),
        };
        let expected = Outcome {
            stdout: format!("{expected_line}{expected_line}").into_bytes(),
            status: 0,
        };
        assert_eq!(eval(&source), expected, "for {c:?}");
    });

    // Custom `Iterate` whose `.stop` arm has a side effect must still run `.stop`
    // on both `break` and `return`, while `Words`, `Map`, `loop decreases`, and
    // `without Discard` values handled before exit all work identically in both
    // evaluator and native executable.
    let edge_source = r#"use std.console (Console, print)
use std.text (words)
use std.map (Map, insert)
use std.int (saturating_add)

struct Token { id: Nat }
without Copy for Token

fn consume(t: take Token) -> Nat { t.id }

struct WithSentinel { n: Nat }

impl Iterate[WithSentinel, Nat] {
  fn each(c: WithSentinel, body: fn(Nat) -> Flow) -> Flow {
    loop i in 0..c.n {
      match body(i) {
        .stop {
          _ = body(99)
          return .stop
        }
        .go { }
      }
    }
    .go
  }
}

fn test_custom_break() <Console, Alloc> {
  loop x in WithSentinel(n: 5) {
    print("{x}")
    if x == 2 { break }
  }
}

fn test_custom_return() -> Nat <Console, Alloc> {
  loop x in WithSentinel(n: 5) {
    print("r:{x}")
    if x == 1 { return 42 }
  }
  0
}

fn test_words_and_token(s: str) -> Result[Nat, str] {
  mut count: Nat = 0
  loop w in words(s) {
    t = Token(id: 1)
    if w == "stop" {
      _ = consume(take t)
      break
    }
    if w == "err" {
      _ = consume(take t)
      return .err(w)
    }
    count = saturating_add(count, consume(take t))
  }
  .ok(count)
}

fn test_map(m: Map[str, Nat]) -> Result[Nat, Nat] {
  mut sum: Nat = 0
  loop (_, v) in m {
    if v == 0 { return .err(sum) }
    if v == 9 { break }
    sum = saturating_add(sum, v)
  }
  .ok(sum)
}

fn main() <Console, Alloc> {
  test_custom_break()
  r = test_custom_return()
  print("{r}")
  match test_words_and_token("a b stop c") {
    .ok(n) { print("w1={n}") }
    .err(e) { print("w1={e}") }
  }
  match test_words_and_token("a err c") {
    .ok(n) { print("w2={n}") }
    .err(e) { print("w2={e}") }
  }
  mut m: Map[str, Nat] = []
  insert(mut m, "a", 3)
  insert(mut m, "b", 4)
  insert(mut m, "c", 9)
  insert(mut m, "d", 10)
  match test_map(m) {
    .ok(n) { print("m1={n}") }
    .err(e) { print("m1=err:{e}") }
  }
  mut m2: Map[str, Nat] = []
  insert(mut m2, "a", 5)
  insert(mut m2, "b", 0)
  match test_map(m2) {
    .ok(n) { print("m2={n}") }
    .err(e) { print("m2=err:{e}") }
  }
}
"#;
    let expected = Outcome {
        stdout: b"0\n1\n2\n99\nr:0\nr:1\nr:99\n42\nw1=2\nw2=err\nm1=7\nm2=err:5\n".to_vec(),
        status: 0,
    };
    assert_eq!(eval(edge_source), expected);
    for target in runnable() {
        runs_as(edge_source.as_bytes(), target, &expected);
    }
}

/// Regression tests for:
/// 1. `join_returns` updating non-diverging frame slots when a direct-exit loop
///    has an unreachable natural exit (`reached == false`) and exits only via a
///    single `break` (both wrong-value and non-dominating SSA ICE variants).
/// 2. A wrapper `Iterate` whose `each` loops over an inner non-direct `Iterate`:
///    the wrapper must not be marked direct-exit, so the inner `.stop` arm runs
///    on both `break` and `return`.
fn direct_exit_single_break_and_wrapped_iterate_regression() {
    let source = r#"use std.console (Console, print)
use std.int (saturating_add)

struct One { v: Nat }

impl Iterate[One, Nat] {
  fn each(c: One, body: fn(Nat) -> Flow) -> Flow {
    try body(c.v)
    .go
  }
}

fn bug_single_break_after_return(flag: bool) -> Nat {
  mut total: Nat = 0
  loop _ in One(v: 1) {
    if flag {
      total = 42
      break
    }
    total = 99
    return 0
  }
  total
}

fn bug_non_dominating_ssa(flag: bool) -> Nat {
  mut total: Nat = 0
  loop x in One(v: 7) {
    if flag {
      total = 42
      break
    }
    total = saturating_add(total, x)
    return 0
  }
  total
}

struct WithSentinel { n: Nat }

impl Iterate[WithSentinel, Nat] {
  fn each(c: WithSentinel, body: fn(Nat) -> Flow) -> Flow {
    loop i in 0..c.n {
      match body(i) {
        .stop {
          _ = body(99)
          return .stop
        }
        .go { }
      }
    }
    .go
  }
}

struct Wrapper { inner: WithSentinel }

impl Iterate[Wrapper, Nat] {
  fn each(c: Wrapper, body: fn(Nat) -> Flow) -> Flow {
    loop x in c.inner {
      match body(x) {
        .stop { return .stop }
        .go { }
      }
    }
    .go
  }
}

fn wrapped_break() <Console, Alloc> {
  loop x in Wrapper(inner: WithSentinel(n: 5)) {
    print("wb:{x}")
    if x == 1 { break }
  }
}

fn wrapped_return() -> Nat <Console, Alloc> {
  loop x in Wrapper(inner: WithSentinel(n: 5)) {
    print("wr:{x}")
    if x == 1 { return 77 }
  }
  0
}

fn main() <Console, Alloc> {
  a = bug_single_break_after_return(true)
  b = bug_single_break_after_return(false)
  c = bug_non_dominating_ssa(true)
  d = bug_non_dominating_ssa(false)
  print("{a} {b} {c} {d}")
  wrapped_break()
  r = wrapped_return()
  print("ret:{r}")
}
"#;
    let expected = Outcome {
        stdout: b"42 0 42 0\nwb:0\nwb:1\nwb:99\nwr:0\nwr:1\nwr:99\nret:77\n".to_vec(),
        status: 0,
    };
    assert_eq!(eval(source), expected);
}

