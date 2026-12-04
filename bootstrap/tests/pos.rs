//! `Pos`, the built-in 64-bit positive whole number type (`1..18446744073709551616`):
//! available without import, known by `arith` to be at least 1, implicitly widened
//! from any positive subrange, and implicitly widened to `Nat` / `u64`.

use smith::{check, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "pos_accepts_positive_values_and_refuses_zero_or_out_of_range",
        pos_accepts_positive_values_and_refuses_zero_or_out_of_range,
    ),
    (
        "arith_knows_pos_is_at_least_one_for_loops_and_division",
        arith_knows_pos_is_at_least_one_for_loops_and_division,
    ),
    (
        "ranges_above_zero_widen_implicitly_to_pos_and_pos_widens_to_nat",
        ranges_above_zero_widen_implicitly_to_pos_and_pos_widens_to_nat,
    ),
    (
        "pos_works_in_structs_tuples_lists_options_generics_and_traits",
        pos_works_in_structs_tuples_lists_options_generics_and_traits,
    ),
];

fn stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).unwrap()
}

fn compiles(source: &str) -> bool {
    check(source.as_bytes()).is_ok()
}

/// A value of `Pos`, the least (`1`) and greatest (`u64::MAX`) as often as another.
fn positive(g: &mut Gen) -> u64 {
    match g.below(4) {
        0 => 1,
        1 => u64::MAX,
        2 => 1 + g.below(100) as u64,
        _ => ((g.below(1 << 30) as u64) << g.below(34)).max(1),
    }
}

/// `fn step(k: Pos) -> u64 { k }` compiles without import, accepts `step(1)` and
/// any expression proven `>= 1`, and refuses `step(0)` with a range proof error.
fn pos_accepts_positive_values_and_refuses_zero_or_out_of_range() {
    generate::check(4630, 16, positive, |n| {
        let source = with_header(format!(
            "fn step(k: Pos) -> u64 {{ k }}\n\nfn main() <Console, Alloc> {{\n  a: Pos = {n}\n  print(\"{{a}} {{step({n})}}\")\n}}\n"
        ));
        assert_eq!(stdout(&source), format!("{n} {n}\n"), "for\n{source}");
    });

    // Expressions proven `>= 1` (via `if`, `requires`, and `+ 1`) are accepted.
    let proven = with_header(
        "\
fn step(k: Pos) -> u64 { k }

fn guarded(x: Nat) -> u64 {
  if x > 0 { step(x) } else { 0 }
}

fn with_req(x: Nat) -> u64
  requires x >= 1
{
  step(x)
}

fn plus_one(x: 0..100) -> u64 {
  step(x + 1)
}

fn main() <Console, Alloc> {
  print(\"{step(1)} {guarded(0)} {guarded(5)} {with_req(9)} {plus_one(0)}\")
}
"
        .to_string(),
    );
    assert_eq!(stdout(&proven), "1 0 5 9 1\n", "for\n{proven}");

    // `step(0)` is refused with a range proof error mentioning `Pos`.
    let zero_call = "fn step(k: Pos) -> u64 { k }\n\nfn main() {\n  _ = step(0)\n}\n";
    let errors = check(zero_call.as_bytes()).expect_err("step(0) must be refused");
    assert!(
        errors.iter().any(|e| e.message.contains("Pos")),
        "expected error mentioning `Pos`, got: {errors:?}"
    );

    // Out-of-range literals and unproven `Nat` are refused.
    for (written, fits) in [
        ("1", true),
        ("18446744073709551615", true),
        ("0", false),
        ("-1", false),
        ("18446744073709551616", false),
    ] {
        let source = with_header(format!(
            "fn main() <Console, Alloc> {{\n  a: Pos = {written}\n  print(\"{{a}}\")\n}}\n"
        ));
        assert_eq!(compiles(&source), fits, "for\n{source}");
    }

    let unproven = "fn step(k: Pos) -> u64 { k }\n\nfn bad(n: Nat) -> u64 { step(n) }\n";
    assert!(!compiles(unproven), "unproven Nat -> Pos must be refused");
}

/// Inside a function taking `k: Pos`, `arith` knows `k >= 1` without a separate
/// `requires k > 0`, so `loop decreases n - i` with `i = i + k` and division by `k`
/// prove cleanly.
fn arith_knows_pos_is_at_least_one_for_loops_and_division() {
    generate::check(
        4631,
        16,
        |g: &mut Gen| (g.below(200) as u64, 1 + g.below(25) as u64),
        |(n, k)| {
            let source = with_header(format!(
                "\
fn count_steps(n: 0..1000, k: Pos) -> Nat {{
  mut i: Nat = 0
  mut steps: Nat = 0
  loop decreases n - i {{
    if i >= n {{ break }}
    if i + k <= n {{
      i = i + k
    }} else {{
      i = n
    }}
    if steps < 1000 {{
      steps = steps + 1
    }}
  }}
  steps
}}

fn div_rem(n: Nat, k: Pos) -> (Nat, Nat) {{
  (n / k, n % k)
}}

fn main() <Console, Alloc> {{
  (q, r) = div_rem({n}, {k})
  print(\"{{count_steps({n}, {k})}} {{q}} {{r}}\")
}}
"
            ));
            let expected_steps = n.div_ceil(*k);
            let expected_q = n / k;
            let expected_r = n % k;
            assert_eq!(
                stdout(&source),
                format!("{expected_steps} {expected_q} {expected_r}\n"),
                "for\n{source}"
            );
        },
    );
}

/// Every range `a..b` with `a >= 1` and `b <= 18446744073709551616` widens implicitly
/// to `Pos`, and `Pos` widens implicitly to `Nat` and `u64`. Ranges that include 0,
/// negative numbers, or values above `u64::MAX` do not widen implicitly to `Pos`.
fn ranges_above_zero_widen_implicitly_to_pos_and_pos_widens_to_nat() {
    generate::check(
        4632,
        16,
        |g: &mut Gen| {
            let lo = 1 + g.below(500) as u128;
            let span = 1 + g.below(500) as u128;
            let hi = lo + span;
            let val = lo + (g.below(span as usize) as u128);
            (lo, hi, val)
        },
        |(lo, hi, val)| {
            let source = with_header(format!(
                "\
fn to_pos(x: {lo}..{hi}) -> Pos {{ x }}
fn to_nat(x: Pos) -> Nat {{ x }}
fn to_u64(x: Pos) -> u64 {{ x }}
fn same_range(x: 1..18446744073709551616) -> Pos {{ x }}
fn back_range(x: Pos) -> 1..18446744073709551616 {{ x }}

fn main() <Console, Alloc> {{
  x: {lo}..{hi} = {val}
  p: Pos = x
  n: Nat = p
  print(\"{{to_nat(to_pos(x))}} {{to_u64(same_range(back_range(p)))}} {{n}}\")
}}
"
            ));
            assert_eq!(stdout(&source), format!("{val} {val} {val}\n"), "for\n{source}");
        },
    );

    // Subrange up to the exact upper bound of `Pos` widens to `Pos`.
    let upper = with_header(
        "\
fn hi(x: 100..18446744073709551616) -> Pos { x }

fn main() <Console, Alloc> {
  x: 100..18446744073709551616 = 18446744073709551615
  print(\"{hi(x)}\")
}
"
        .to_string(),
    );
    assert_eq!(stdout(&upper), "18446744073709551615\n", "for\n{upper}");

    // Ranges that include 0, negative numbers, or values above `u64::MAX` are refused.
    for range in ["0..10", "-5..10", "1..18446744073709551617"] {
        let source = format!("fn bad(x: {range}) -> Pos {{ x }}\n");
        assert!(!compiles(&source), "range {range} must not widen to Pos");
    }
}

/// `Pos` works in structs, tuples, lists, `Option`, generics, and traits (`Fmt`,
/// `Repr`, `Eq`, `Ord`, `Hash`), and does not implement `Wrapping` since it does
/// not fill a machine size.
fn pos_works_in_structs_tuples_lists_options_generics_and_traits() {
    generate::check(
        4633,
        12,
        |g: &mut Gen| (positive(g), positive(g)),
        |(a, b)| {
            let source = with_header(format!(
                "\
struct Stride {{
  step: Pos
}}

fn id[T: Copy](x: T) -> T {{ x }}

fn unwrap_or_one(o: Option[Pos]) -> Pos {{
  match o {{
    .some(p) {{ p }}
    .none {{ 1 }}
  }}
}}

fn main() <Console, Alloc> {{
  s = Stride(step: {a})
  t: (Pos, Pos) = ({a}, {b})
  (x, y) = t
  xs: List[Pos] = [{a}, {b}]
  o: Option[Pos] = .some({a})
  print(\"{{s.step}} {{id(x)}} {{xs[1]}} {{unwrap_or_one(o)}} {{Repr.repr(y)}} {{x == y}} {{x < y}}\")
}}
"
            ));
            let eq = a == b;
            let lt = a < b;
            assert_eq!(
                stdout(&source),
                format!("{a} {a} {b} {a} {b} {eq} {lt}\n"),
                "for\n{source}"
            );
        },
    );

    // `Pos` works as a `Map` key (`Eq` + `Hash`), and key `0` is still refused.
    let map_source = "\
use std.console (Console, print)
use std.map (Map, insert)

fn main() <Console, Alloc> {
  mut m: Map[Pos, Nat] = []
  insert(mut m, 7, 42)
  match m[7] {
    .some(v) { print(\"{v}\") }
    .none { print(\"none\") }
  }
}
";
    assert_eq!(stdout(map_source), "42\n", "for\n{map_source}");

    let map_zero = "\
use std.map (Map, insert)

fn main() <Alloc> {
  mut m: Map[Pos, Nat] = []
  insert(mut m, 0, 42)
}
";
    assert!(!compiles(map_zero), "Map[Pos, Nat] must refuse key 0");

    // `Wrapping` stays only for a range that fills a machine size, not `Pos`.
    let wrapping = "\
use std.int (wrapping_add)

fn bad(x: Pos) -> Pos { wrapping_add(x, 1) }
";
    assert!(!compiles(wrapping), "Pos must not have Wrapping");
}
