//! Tests for prelude `Bounded[T]`, `std.int` (`min_value`, `max_value`,
//! `checked_add`, `checked_sub`, `checked_mul`, `checked_div`), and
//! `std.float` (`is_nan`, `is_finite`, `clamp`, `fixed`).

use smith::{check, lower, scalar};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "bounded_ranges_exact_and_refuses_empty",
        bounded_ranges_exact_and_refuses_empty,
    ),
    (
        "bounded_floats_and_user_type",
        bounded_floats_and_user_type,
    ),
    (
        "std_int_min_max_explicit_and_inferred",
        std_int_min_max_explicit_and_inferred,
    ),
    (
        "std_int_checked_arithmetic_property",
        std_int_checked_arithmetic_property,
    ),
    (
        "std_float_helpers_f32_and_f64",
        std_float_helpers_f32_and_f64,
    ),
];

pub const MACHINE: &[Test] = &[(
    "bounded_int_float_native_matches_evaluator",
    bounded_int_float_native_matches_evaluator,
)];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        outcome.status,
        0,
        "status={} stdout={}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout)
    );
    String::from_utf8(outcome.stdout).expect("utf-8 stdout")
}

fn bounded_ranges_exact_and_refuses_empty() {
    // Non-empty ranges must match their exact bounds (never widening to i64/u8).
    let ranges: &[(i128, i128)] = &[
        (0, 1),
        (7, 8),
        (0, 101),
        (-5, 6),
        (1900, 2100),
        (-1000, -500),
        (-128, 128),
        (0, 256),
        (0, 65536),
        (-32768, 32768),
        (1, 18446744073709551616),
    ];
    let mut body = String::from("use std.console (Console, print)\n\nfn main() <Console, Alloc> {\n");
    let mut expected = String::new();
    for (a, b) in ranges {
        body.push_str(&format!(
            "  print(\"{{Bounded[{a}..{b}].min_value()}},{{Bounded[{a}..{b}].max_value()}}\")\n"
        ));
        expected.push_str(&format!("{a},{}\n", b - 1));
    }
    body.push_str(
        "  print(\"{Bounded[i8].min_value()},{Bounded[i8].max_value()}\")\n\
         print(\"{Bounded[u8].min_value()},{Bounded[u8].max_value()}\")\n\
         print(\"{Bounded[Int].min_value()},{Bounded[Int].max_value()}\")\n\
         print(\"{Bounded[Nat].min_value()},{Bounded[Nat].max_value()}\")\n\
         print(\"{Bounded[Pos].min_value()},{Bounded[Pos].max_value()}\")\n\
         print(\"{Bounded[i128].min_value()},{Bounded[i128].max_value()}\")\n\
         print(\"{Bounded[u128].min_value()},{Bounded[u128].max_value()}\")\n\
         }\n",
    );
    expected.push_str(&format!("{},{}\n", i8::MIN, i8::MAX));
    expected.push_str(&format!("{},{}\n", u8::MIN, u8::MAX));
    expected.push_str(&format!("{},{}\n", i64::MIN, i64::MAX));
    expected.push_str(&format!("{},{}\n", u64::MIN, u64::MAX));
    expected.push_str(&format!("1,{}\n", u64::MAX));
    expected.push_str(&format!("{},{}\n", i128::MIN, i128::MAX));
    expected.push_str(&format!("{},{}\n", u128::MIN, u128::MAX));
    assert_eq!(eval_stdout(&body), expected);

    // Empty ranges must be refused.
    for empty in ["5..5", "0..0", "-1..-1"] {
        let src = format!(
            "use std.int (min_value)\n\nfn main() -> Int {{\n  _ = min_value[{empty}]()\n  0\n}}\n"
        );
        assert!(
            check(src.as_bytes()).is_err(),
            "expected empty range {empty} to be refused for Bounded"
        );
        let direct = format!(
            "fn main() -> Int {{\n  _ = Bounded[{empty}].max_value()\n  0\n}}\n"
        );
        assert!(
            check(direct.as_bytes()).is_err(),
            "expected empty range {empty} to be refused for Bounded.max_value"
        );
    }

    // Out-of-range lower bound (-2^127 == i128::MIN) must be refused cleanly without panicking.
    let underflow_bound =
        "fn main() -> Int {\n  _ = Bounded[-170141183460469231731687303715884105728..0].min_value()\n  0\n}\n";
    assert!(
        check(underflow_bound.as_bytes()).is_err(),
        "expected i128::MIN range lower bound to be refused without panicking"
    );
}

fn bounded_floats_and_user_type() {
    let source = r#"use std.console (Console, print)
use std.float (is_finite)
use std.int (max_value, min_value)

struct Score {
  pub value: Int
}

impl Bounded[Score] {
  fn min_value() -> Score { Score(value: 0) }
  fn max_value() -> Score { Score(value: 100) }
}

fn main() <Console, Alloc> {
  f32_min = Bounded[f32].min_value()
  f32_max = Bounded[f32].max_value()
  f64_min = Bounded[f64].min_value()
  f64_max = Bounded[f64].max_value()
  print("f32:{is_finite(f32_min)},{is_finite(f32_max)},{f32_min == -3.4028235e38},{f32_max == 3.4028235e38}")
  print("f64:{is_finite(f64_min)},{is_finite(f64_max)},{f64_min == -1.7976931348623157e308},{f64_max == 1.7976931348623157e308}")

  s_lo = min_value[Score]()
  s_hi: Score = max_value()
  print("score:{s_lo.value},{s_hi.value}")
}
"#;
    let out = eval_stdout(source);
    assert_eq!(
        out,
        "f32:true,true,true,true\nf64:true,true,true,true\nscore:0,100\n"
    );
}

fn std_int_min_max_explicit_and_inferred() {
    let source = r#"use std.console (Console, print)
use std.int (max_value, min_value)

fn top_byte() -> Byte {
  max_value()
}

fn bump(x: Int) -> Int {
  if x < max_value() { x + 1 } else { x }
}

fn main() <Console, Alloc> {
  a = min_value[Int]()
  b = max_value[Int]()
  c = min_value[0..101]()
  d = max_value[0..101]()
  e = min_value[-5..6]()
  f = max_value[-5..6]()
  x: Byte = max_value()
  y: i8 = min_value()
  n: Int = 42
  cmp1 = n < max_value()
  cmp2 = min_value() < n
  cmp3 = max_value() > n
  cmp4 = b == max_value()
  print("{a},{b},{c},{d},{e},{f}")
  print("{x},{y},{top_byte()},{bump(41)},{bump(b)}")
  print("{cmp1},{cmp2},{cmp3},{cmp4}")
}
"#;
    let out = eval_stdout(source);
    let expected = format!(
        "{},{},0,100,-5,5\n255,-128,255,42,{}\ntrue,true,true,true\n",
        i64::MIN,
        i64::MAX,
        i64::MAX
    );
    assert_eq!(out, expected);
}

fn std_int_checked_arithmetic_property() {
    let edges: &[i64] = &[
        i64::MIN,
        i64::MIN + 1,
        -1_000_000_000_000,
        -2,
        -1,
        0,
        1,
        2,
        1_000_000_000_000,
        i64::MAX - 1,
        i64::MAX,
    ];
    let list_items: Vec<String> = edges.iter().map(i64::to_string).collect();
    let source = format!(
        "use std.console (Console, print)\n\
         use std.int (checked_add, checked_div, checked_mul, checked_sub)\n\n\
         fn show(v: Option[Int]) -> str <Alloc> {{\n\
           match v {{\n\
             .some(x) {{ \"{{x}}\" }}\n\
             .none {{ \"none\" }}\n\
           }}\n\
         }}\n\n\
         fn main() <Console, Alloc> {{\n\
           edges: List[Int] = [{}]\n\
           loop a in edges {{\n\
             loop b in edges {{\n\
               print(\"{{show(checked_add(a, b))}},{{show(checked_sub(a, b))}},{{show(checked_mul(a, b))}},{{show(checked_div(a, b))}}\")\n\
             }}\n\
           }}\n\
           u1: Byte = 250\n\
           u2: Byte = 10\n\
           u0: Byte = 0\n\
           print(\"{{checked_add(u1, u2)}},{{checked_sub(u2, u1)}},{{checked_mul(u1, u2)}},{{checked_div(u1, u0)}},{{checked_div(u1, u2)}}\")\n\
         }}\n",
        list_items.join(", ")
    );
    let mut expected = String::new();
    let fmt_opt = |o: Option<i64>| match o {
        Some(v) => v.to_string(),
        None => "none".to_string(),
    };
    for &a in edges {
        for &b in edges {
            expected.push_str(&format!(
                "{},{},{},{}\n",
                fmt_opt(a.checked_add(b)),
                fmt_opt(a.checked_sub(b)),
                fmt_opt(a.checked_mul(b)),
                fmt_opt(a.checked_div(b)),
            ));
        }
    }
    expected.push_str(".none,.none,.none,.none,.some(25)\n");
    assert_eq!(eval_stdout(&source), expected);
}

fn std_float_helpers_f32_and_f64() {
    let source = r#"use std.console (Console, print)
use std.float (clamp, fixed, is_finite, is_nan)

fn main() <Console, Alloc> {
  // f64
  nan64: f64 = 0.0 / 0.0
  inf64: f64 = 1.0 / 0.0
  ninf64: f64 = -1.0 / 0.0
  neg0: f64 = -0.0
  print("f64_nan:{is_nan(nan64)},{is_nan(0.0)},{is_nan(neg0)},{is_nan(inf64)},{is_nan(ninf64)}")
  print("f64_fin:{is_finite(0.0)},{is_finite(neg0)},{is_finite(-1.5)},{is_finite(nan64)},{is_finite(inf64)},{is_finite(ninf64)}")
  print("f64_clamp:{clamp(-2.5, -1.0, 1.0)},{clamp(0.25, -1.0, 1.0)},{clamp(3.0, -1.0, 1.0)},{clamp(ninf64, -1.0, 1.0)},{clamp(inf64, -1.0, 1.0)},{is_nan(clamp(nan64, -1.0, 1.0))}")
  print("f64_fixed:{fixed(3.14159, 2)}|{fixed(3.14159, 0)}|{fixed(3.1, 4)}|{fixed(1.999, 2)}|{fixed(-0.004, 2)}|{fixed(-0.006, 2)}|{fixed(neg0, 2)}|{fixed(nan64, 2)}|{fixed(inf64, 2)}|{fixed(ninf64, 2)}")

  // f32
  z32: f32 = 0.0
  o32: f32 = 1.0
  nan32: f32 = z32 / z32
  inf32: f32 = o32 / z32
  ninf32: f32 = -o32 / z32
  v32: f32 = 3.14159
  lo32: f32 = -1.0
  hi32: f32 = 1.0
  x32: f32 = -2.5
  print("f32_nan:{is_nan(nan32)},{is_nan(z32)},{is_nan(inf32)}")
  print("f32_fin:{is_finite(v32)},{is_finite(nan32)},{is_finite(inf32)},{is_finite(ninf32)}")
  print("f32_clamp:{clamp(x32, lo32, hi32)},{clamp(z32, lo32, hi32)},{clamp(v32, lo32, hi32)},{is_nan(clamp(nan32, lo32, hi32))}")
  print("f32_fixed:{fixed(v32, 2)}|{fixed(z32, 2)}|{fixed(nan32, 2)}|{fixed(inf32, 2)}|{fixed(ninf32, 2)}")
}
"#;
    let out = eval_stdout(source);
    let expected = "\
f64_nan:true,false,false,false,false
f64_fin:true,true,true,false,false,false
f64_clamp:-1.0,0.25,1.0,-1.0,1.0,true
f64_fixed:3.14|3|3.1000|2.00|0.00|-0.01|0.00|nan|inf|-inf
f32_nan:true,false,false
f32_fin:true,false,false,false
f32_clamp:-1.0,0.0,1.0,true
f32_fixed:3.14|0.00|nan|inf|-inf
";
    assert_eq!(out, expected);
}

fn bounded_int_float_native_matches_evaluator() {
    let source = r#"use std.console (Console, print)
use std.float (clamp, fixed, is_finite, is_nan)
use std.int (checked_add, checked_div, max_value, min_value)

fn main() <Console, Alloc> {
  lo = min_value[Int]()
  hi = max_value[Int]()
  r = max_value[0..101]()
  print("{lo},{hi},{r}")
  print("{checked_add(hi, 1)},{checked_div(lo, -1)}")
  nan64: f64 = 0.0 / 0.0
  print("{is_nan(nan64)},{is_finite(1.5)},{clamp(5.0, 0.0, 2.0)},{fixed(3.14159, 2)}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}
