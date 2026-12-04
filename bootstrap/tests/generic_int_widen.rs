//! A narrower integer range widens cleanly to a bound generic integer parameter
//! in non-`mut` value positions (in either argument order), while incompatible
//! ranges and `mut`/compound generic parameters remain refused.

use smith::{check, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "saturating_and_wrapping_add_widen_narrow_range_in_both_orders",
        saturating_and_wrapping_add_widen_narrow_range_in_both_orders,
    ),
    (
        "user_generic_and_trait_methods_widen_signed_and_unsigned_ranges",
        user_generic_and_trait_methods_widen_signed_and_unsigned_ranges,
    ),
    (
        "incompatible_ranges_are_refused_for_generic_and_saturating_calls",
        incompatible_ranges_are_refused_for_generic_and_saturating_calls,
    ),
    (
        "mut_and_compound_generic_parameters_never_widen_their_range",
        mut_and_compound_generic_parameters_never_widen_their_range,
    ),
    (
        "generated_narrow_and_wide_ranges_widen_cleanly_in_both_orders",
        generated_narrow_and_wide_ranges_widen_cleanly_in_both_orders,
    ),
    (
        "generated_incompatible_and_mut_generic_ranges_are_refused",
        generated_incompatible_and_mut_generic_ranges_are_refused,
    ),
];

fn printed(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    String::from_utf8(scalar::run(&program).stdout).expect("utf-8 output")
}

fn assert_type_mismatch(source: &str) {
    let errors = check(source.as_bytes()).expect_err(&format!("expected compile error for\n{source}"));
    assert!(
        errors.iter().any(|e| e.message.contains("where")),
        "expected type mismatch error for\n{source}\ngot {errors:?}"
    );
}

fn saturating_and_wrapping_add_widen_narrow_range_in_both_orders() {
    let source = "\
use std.console (Console, print)
use std.int (saturating_add, wrapping_add)

fn main() <Console, Alloc> {
  total: u64 = 100
  near_max: u64 = 18446744073709551614
  step: 1..7 = 5
  a = saturating_add(total, step)
  b = saturating_add(step, total)
  c = saturating_add(near_max, step)
  d = wrapping_add(total, step)
  e = wrapping_add(step, near_max)
  print(\"{a} {b} {c} {d} {e}\")
}
";
    assert_eq!(printed(source), "105 105 18446744073709551615 105 3\n");
}

fn user_generic_and_trait_methods_widen_signed_and_unsigned_ranges() {
    let source = "\
use std.console (Console, print)

fn first[T: Copy](a: T, b: T) -> T { a }
fn second[T: Copy](a: T, b: T) -> T { b }

fn smaller[T: Copy](a: T, b: T) -> T
  requires Ord[T]
{
  if a < b { a } else { b }
}

fn larger[T: Copy](a: T, b: T) -> T
  requires Ord[T]
{
  if a > b { a } else { b }
}

fn main() <Console, Alloc> {
  wide_u: u64 = 1000
  wide_i: i64 = -50
  high_byte: 0..200 = 199
  neg_small: -5..5 = -3
  print(\"{first(wide_u, high_byte)} {second(wide_u, high_byte)}\")
  print(\"{first(high_byte, wide_u)} {second(high_byte, wide_u)}\")
  print(\"{second(wide_i, high_byte)} {first(high_byte, wide_i)}\")
  print(\"{second(wide_i, neg_small)} {first(neg_small, wide_i)}\")
  print(\"{smaller(wide_u, high_byte)} {larger(high_byte, wide_u)}\")
  print(\"{smaller(wide_i, neg_small)} {larger(neg_small, wide_i)}\")
}
";
    assert_eq!(
        printed(source),
        "1000 199\n199 1000\n199 199\n-3 -3\n199 1000\n-50 -3\n"
    );
}

fn incompatible_ranges_are_refused_for_generic_and_saturating_calls() {
    let cases = [
        "\
use std.int (saturating_add)
fn main() {
  total: u64 = 10
  bad: -1..5 = -1
  _ = saturating_add(total, bad)
}
",
        "\
use std.int (saturating_add)
fn main() {
  total: u64 = 10
  bad: -1..5 = -1
  _ = saturating_add(bad, total)
}
",
        "\
use std.int (wrapping_add)
fn main() {
  total: u64 = 10
  bad: -1..5 = -1
  _ = wrapping_add(total, bad)
}
",
        "\
fn pick[T: Copy](a: T, b: T) -> T { a }
fn main() {
  total: u64 = 10
  bad: -1..5 = -1
  _ = pick(total, bad)
}
",
        "\
fn pick[T: Copy](a: T, b: T) -> T { a }
fn main() {
  total: u64 = 10
  bad: -1..5 = -1
  _ = pick(bad, total)
}
",
    ];
    for source in cases {
        assert_type_mismatch(source);
    }
}

fn mut_and_compound_generic_parameters_never_widen_their_range() {
    // Widening a `mut` generic parameter would allow storing an out-of-range
    // value back into the caller's narrow `mut` variable.
    let refused = [
        "\
fn store[T: Copy](x: mut T, v: T) {
  x = v
}
fn main() {
  mut small: 1..7 = 2
  big: u64 = 999
  store(mut small, big)
}
",
        "\
fn store_rev[T: Copy](v: T, x: mut T) {
  x = v
}
fn main() {
  mut small: 1..7 = 2
  big: u64 = 999
  store_rev(big, mut small)
}
",
        "\
fn swap[T: Copy](a: mut T, b: mut T) {
  tmp = a
  a = b
  b = tmp
}
fn main() {
  mut small: 1..7 = 2
  mut big: u64 = 999
  swap(mut big, mut small)
}
",
        "\
fn swap[T: Copy](a: mut T, b: mut T) {
  tmp = a
  a = b
  b = tmp
}
fn main() {
  mut small: 1..7 = 2
  mut big: u64 = 999
  swap(mut small, mut big)
}
",
        // Compound parameter `List[T]` cannot widen its element stride.
        "\
fn head_or[T: Copy](xs: List[T], fallback: T) -> T {
  if xs.size > 0 { xs[0] } else { fallback }
}
fn main() <Alloc> {
  xs: List[1..7] = [2]
  big: u64 = 999
  _ = head_or(xs, big)
}
",
    ];
    for source in refused {
        assert_type_mismatch(source);
    }

    // Passing a narrow non-`mut` value into a `mut` parameter whose range is
    // already wider is sound: `mut total: u64` is not widened.
    let sound = "\
use std.console (Console, print)

fn replace[T: Copy](x: mut T, v: T) -> T {
  old = x
  x = v
  old
}

fn main() <Console, Alloc> {
  mut total: u64 = 100
  step: 1..7 = 5
  prev = replace(mut total, step)
  print(\"{prev} {total}\")
}
";
    assert_eq!(printed(sound), "100 5\n");
}

fn generated_narrow_and_wide_ranges_widen_cleanly_in_both_orders() {
    let wides: &[(&str, i128, i128, bool)] = &[
        ("u16", 0, 65535, false),
        ("u32", 0, 4_294_967_295, false),
        ("u64", 0, 18_446_744_073_709_551_615, false),
        ("i16", -32768, 32767, true),
        ("i32", -2_147_483_648, 2_147_483_647, true),
        ("i64", i64::MIN as i128, i64::MAX as i128, true),
    ];
    generate::check(
        14310,
        14,
        |g: &mut Gen| {
            let (wide_name, wmin, wmax, signed) = *g.pick(wides);
            let (lo, hi) = if signed && g.one_in(2) {
                let lo = -50 + g.below(40) as i128;
                (lo, lo + 2 + g.below(80) as i128)
            } else {
                let lo = g.below(50) as i128;
                (lo, lo + 2 + g.below(180) as i128)
            };
            let narrow_val = lo + g.below((hi - lo) as usize) as i128;
            let wide_val = if signed && g.one_in(2) {
                -(g.below(1000) as i128)
            } else {
                g.below(1000) as i128
            };
            let narrow_first = g.one_in(2);
            (
                wide_name,
                wmin,
                wmax,
                lo,
                hi,
                wide_val,
                narrow_val,
                narrow_first,
            )
        },
        |&(wide_name, wmin, wmax, lo, hi, wide_val, narrow_val, narrow_first)| {
            let (a, b) = if narrow_first {
                ("narrow", "wide")
            } else {
                ("wide", "narrow")
            };
            let source = format!(
                "use std.console (Console, print)\n\
                 use std.int (saturating_add, wrapping_add)\n\n\
                 fn pick_second[T: Copy](x: T, y: T) -> T {{ y }}\n\n\
                 fn main() <Console, Alloc> {{\n  \
                   wide: {wide_name} = {wide_val}\n  \
                   narrow: {lo}..{hi} = {narrow_val}\n  \
                   s = saturating_add({a}, {b})\n  \
                   w = wrapping_add({a}, {b})\n  \
                   p = pick_second({a}, {b})\n  \
                   print(\"{{s}} {{w}} {{p}}\")\n\
                 }}\n"
            );
            let sum = (wide_val + narrow_val).clamp(wmin, wmax);
            let second = if narrow_first { wide_val } else { narrow_val };
            assert_eq!(
                printed(&source),
                format!("{sum} {sum} {second}\n"),
                "for\n{source}"
            );
        },
    );
}

fn generated_incompatible_and_mut_generic_ranges_are_refused() {
    generate::check(
        14311,
        12,
        |g: &mut Gen| {
            let neg_lo = -1 - g.below(50) as i128;
            let hi = 1 + g.below(50) as i128;
            let narrow_first = g.one_in(2);
            let small_lo = g.below(10) as i128;
            let small_hi = small_lo + 2 + g.below(20) as i128;
            (neg_lo, hi, narrow_first, small_lo, small_hi)
        },
        |&(neg_lo, hi, narrow_first, small_lo, small_hi)| {
            let (a, b) = if narrow_first {
                ("bad", "wide")
            } else {
                ("wide", "bad")
            };
            let incompat = format!(
                "fn f[T: Copy](x: T, y: T) -> T {{ x }}\n\
                 fn main() {{\n  \
                   wide: u64 = 10\n  \
                   bad: {neg_lo}..{hi} = {neg_lo}\n  \
                   _ = f({a}, {b})\n\
                 }}\n"
            );
            assert_type_mismatch(&incompat);

            let mut_src = if narrow_first {
                format!(
                    "fn store[T: Copy](x: mut T, v: T) {{ x = v }}\n\
                     fn main() {{\n  \
                       mut small: {small_lo}..{small_hi} = {small_lo}\n  \
                       wide: u64 = 500\n  \
                       store(mut small, wide)\n\
                     }}\n"
                )
            } else {
                format!(
                    "fn store[T: Copy](v: T, x: mut T) {{ x = v }}\n\
                     fn main() {{\n  \
                       mut small: {small_lo}..{small_hi} = {small_lo}\n  \
                       wide: u64 = 500\n  \
                       store(wide, mut small)\n\
                     }}\n"
                )
            };
            assert_type_mismatch(&mut_src);
        },
    );
}
