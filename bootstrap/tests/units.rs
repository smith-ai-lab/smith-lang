//! User-extensible compile-time units of measure, numeric literal suffixes,
//! dimensional algebra, exact scaled conversions, and zero-cost erasure.

use smith::scalar;
use smith::{check, lower, lower_project};

use crate::Test;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "base_and_derived_units_with_dimensional_algebra",
        base_and_derived_units_with_dimensional_algebra,
    ),
    (
        "numeric_literal_suffixes_preserve_hex_binary_exponents_and_ranges",
        numeric_literal_suffixes_preserve_hex_binary_exponents_and_ranges,
    ),
    (
        "units_compose_with_ranges_arrays_lists_structs_and_compound_assign",
        units_compose_with_ranges_arrays_lists_structs_and_compound_assign,
    ),
    (
        "return_types_with_units_and_effects_are_unambiguous",
        return_types_with_units_and_effects_are_unambiguous,
    ),
    (
        "exported_and_imported_units_across_user_modules",
        exported_and_imported_units_across_user_modules,
    ),
    (
        "scaled_units_exact_integer_and_float_conversions",
        scaled_units_exact_integer_and_float_conversions,
    ),
    (
        "dimensional_mismatches_and_narrowing_conversions_are_refused",
        dimensional_mismatches_and_narrowing_conversions_are_refused,
    ),
    (
        "units_erase_to_identical_scalar_ir_as_bare_numbers",
        units_erase_to_identical_scalar_ir_as_bare_numbers,
    ),
    (
        "private_unit_is_refused_when_imported_from_another_module",
        private_unit_is_refused_when_imported_from_another_module,
    ),
    (
        "unit_keyword_remains_contextual_for_variables_params_and_fields",
        unit_keyword_remains_contextual_for_variables_params_and_fields,
    ),
    (
        "hash_is_refused_on_float_units_and_allowed_on_int_units",
        hash_is_refused_on_float_units_and_allowed_on_int_units,
    ),
    (
        "wide_integer_scaled_unit_conversion_and_dimensionless_int_suffix",
        wide_integer_scaled_unit_conversion_and_dimensionless_int_suffix,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "unit_typed_programs_execute_identically_on_every_runnable_target",
        unit_typed_programs_execute_identically_on_every_runnable_target,
    ),
];

fn printed(source: &str) -> Vec<String> {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} in:\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "non-zero exit for:\n{source}");
    String::from_utf8(out.stdout)
        .expect("utf8")
        .lines()
        .map(str::to_string)
        .collect()
}

fn refused_messages(source: &str) -> Vec<String> {
    match check(source.as_bytes()) {
        Ok(_) => panic!("expected compile error for:\n{source}"),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

fn base_and_derived_units_with_dimensional_algebra() {
    let source = "use std.console (Console, print)

unit m
unit s
unit kg
unit Hz = 1 / s
unit N = kg * m / s^2

fn speed(d: f64<m>, t: f64<s>) -> f64<m / s> { d / t }

fn distance(v: f64<m / s>, t: f64<s>) -> f64<m> { v * t }

fn freq(t: f64<s>) -> f64<Hz> { 1.0 / t }

fn force(mass: f64<kg>, acc: f64<m / s^2>) -> f64<N> { mass * acc }

fn ratio(a: f64<m>, b: f64<m>) -> f64 { a / b }

fn main() <Console, Alloc> {
  v = speed(100.0m, 4.0s)
  d = distance(v, 4.0s)
  f = freq(0.5s)
  cycles = f * 2.0s
  a: f64<m / s^2> = v / 5.0s
  n = force(2.0kg, a)
  r = ratio(6.0m, 2.0m)
  scaled = 2.0 * 3.0m
  neg = -1.5m
  sq = (3.0m)^2
  print(\"{v} {d} {f} {cycles} {n} {r} {scaled} {neg} {sq}\")
}
";
    assert_eq!(
        printed(source),
        ["25.0 100.0 2.0 4.0 10.0 3.0 6.0 -1.5 9.0"]
    );
}

fn numeric_literal_suffixes_preserve_hex_binary_exponents_and_ranges() {
    let source = "use std.console (Console, print)

unit ms
unit s
unit m
unit deg
unit Hz = 1 / s
unit em

fn main() <Console, Alloc> {
  h = 0x10f
  b = 0b1010
  sci = 1e5
  neg_sci = 1.5e-3
  a: 0..10 = 7
  wait: Int<ms> = 250ms
  dur: Int<s> = 5s
  len: f64<m> = 1.5e-3m
  angle: f32<deg> = 90.0deg
  rate: f64<Hz> = 60.0Hz
  big_rate: f64<Hz> = 1e5Hz
  size: Int<em> = 12em
  unit_var = 42
  print(\"{h} {b} {sci} {neg_sci} {a} {wait} {dur} {len} {angle} {rate} {big_rate} {size} {unit_var}\")
}
";
    assert_eq!(
        printed(source),
        ["271 10 100000.0 0.0015 7 250 5 0.0015 90.0 60.0 100000.0 12 42"]
    );
}

fn units_compose_with_ranges_arrays_lists_structs_and_compound_assign() {
    let source = "use std.console (Console, print)

unit m
unit s

struct Motion {
  pos: f32<m>
  vel: f32<m / s>
}

fn widen_seconds(t: 0..60<s>) -> 0..3600<s> { t }

fn total_seconds(t: 0..60<s>) -> Int<s> { t }

fn main() <Console, Alloc> {
  t: 0..60<s> = 30s
  w = widen_seconds(t)
  i = total_seconds(t)
  pts: [3]f32<m> = [1.0m, 2.0m, 3.0m]
  xs: List[f32<m>] = [4.0m, 5.0m]
  mut acc: f32<m> = 0.0m
  acc += pts[0]
  acc += pts[2]
  acc -= 1.0m
  acc *= 2.0
  acc /= 3.0
  m0 = Motion(pos: xs[0], vel: 2.0m / 1.0s)
  next_pos = m0.pos + m0.vel * 3.0s
  same = 5.0m == 5.0m
  less = 2.0m < 5.0m
  print(\"{w} {i} {acc} {next_pos} {same} {less}\")
}
";
    assert_eq!(printed(source), ["30 30 2.0 10.0 true true"]);
}

fn return_types_with_units_and_effects_are_unambiguous() {
    let source = "use std.console (Console, print)

unit m
unit s

fn with_unit() -> f64<m> <Console> {
  print(\"u\")
  1.5m
}

fn bare_float() -> f64 <Console> {
  print(\"b\")
  2.5
}

fn range_with_unit() -> 0..60<s> <Console> {
  print(\"r\")
  15s
}

fn range_bare() -> 0..60 <Console> {
  print(\"rb\")
  10
}

fn spaceless_str_effect() -> str< Console > {
  print(\"ss\")
  \"ok\"
}

fn tight_str_effect() -> str<Console> {
  print(\"ts\")
  \"ok\"
}

fn spaceless_int_effect() -> Int< Console > {
  print(\"si\")
  7
}

fn main() <Console, Alloc> {
  u = with_unit()
  b = bare_float()
  r = range_with_unit()
  rb = range_bare()
  s1 = spaceless_str_effect()
  s2 = tight_str_effect()
  si = spaceless_int_effect()
  print(\"{u} {b} {r} {rb} {s1} {s2} {si}\")
}
";
    assert_eq!(
        printed(source),
        [
            "u",
            "b",
            "r",
            "rb",
            "ss",
            "ts",
            "si",
            "1.5 2.5 15 10 ok ok 7"
        ]
    );
}

fn exported_and_imported_units_across_user_modules() {
    let physics = "pub unit m
pub unit s
pub unit Hz = 1 / s

pub fn speed(d: f64<m>, t: f64<s>) -> f64<m / s> { d / t }
";
    let main = "use physics (Hz, m, s, speed)
use std.console (Console, print)

fn period(f: f64<Hz>) -> f64<s> { 1.0 / f }

fn main() <Console, Alloc> {
  v = speed(20.0m, 4.0s)
  t = period(2.0Hz)
  d = v * t
  print(\"{v} {t} {d}\")
}
";
    let program = lower_project(main.as_bytes(), &[("physics", physics)])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "5.0 0.5 2.5\n");
}

fn scaled_units_exact_integer_and_float_conversions() {
    let source = "use std.console (Console, print)

unit ms
unit s = 1000 ms
unit microusd
unit cent = 10_000 microusd
unit usd = 100 cent
unit m
unit km = 1000 m

fn secs_to_ms(t: 0..60<s>) -> 0..60_000<ms> {
  Convert.convert(t)
}

fn usd_to_micro(amount: 0..1000<usd>) -> 0..1_000_000_000<microusd> {
  Convert.convert(amount)
}

fn km_to_m(d: f64<km>) -> f64<m> {
  Convert.convert(d)
}

fn m_to_km(d: f64<m>) -> f64<km> {
  Convert.convert(d)
}

fn main() <Console, Alloc> {
  t: 0..60_000<ms> = secs_to_ms(5s)
  fee: 0..1_000_000_000<microusd> = usd_to_micro(3usd)
  dist_m = km_to_m(2.5km)
  dist_km = m_to_km(500.0m)
  print(\"{t} {fee} {dist_m} {dist_km}\")
}
";
    assert_eq!(printed(source), ["5000 3000000 2500.0 0.5"]);
}

fn dimensional_mismatches_and_narrowing_conversions_are_refused() {
    // 1. Adding incompatible dimensions names both dimensions.
    let errs = refused_messages(
        "unit m
unit s

fn main() {
  _ = 1.0m + 2.0s
}
",
    );
    assert!(
        errs.iter().any(|m| m.contains("`m`") && m.contains("`s`")),
        "expected error naming both `m` and `s`, got: {errs:?}"
    );

    // 2. Comparing incompatible dimensions names both dimensions.
    let errs = refused_messages(
        "unit m
unit s

fn main() {
  _ = 1.0m == 1.0s
}
",
    );
    assert!(
        errs.iter()
            .any(|m| m.contains("f64<m>") && m.contains("f64<s>")),
        "expected error naming both `f64<m>` and `f64<s>`, got: {errs:?}"
    );

    // 3. Passing `deg` where `rad` is expected names both dimensions.
    let errs = refused_messages(
        "unit deg
unit rad

fn turn(a: f64<rad>) -> f64<rad> { a }

fn main() {
  _ = turn(90.0deg)
}
",
    );
    assert!(
        errs.iter().any(|m| m.contains("deg") && m.contains("rad")),
        "expected error naming both `deg` and `rad`, got: {errs:?}"
    );

    // 4. Returning `m` where `s` is expected names both dimensions.
    let errs = refused_messages(
        "unit m
unit s

fn wrong(d: f64<m>) -> f64<s> { d }

fn main() {
  _ = wrong(1.0m)
}
",
    );
    assert!(
        errs.iter()
            .any(|m| m.contains("f64<m>") && m.contains("f64<s>")),
        "expected error naming both `f64<m>` and `f64<s>`, got: {errs:?}"
    );

    // 5. Bare float does not silently satisfy a unit-typed binding.
    let errs = refused_messages(
        "unit m

fn main() {
  x: f64<m> = 1.0
  _ = x
}
",
    );
    assert!(
        errs.iter().any(|m| m.contains("f64<m>")),
        "expected error naming `f64<m>`, got: {errs:?}"
    );

    // 6. Narrowing integer unit conversion (`ms` -> `s`) is refused so `500ms`
    //    never silently truncates to `0s`.
    let errs = refused_messages(
        "unit ms
unit s = 1000 ms

fn truncate_bad(t: Int<ms>) -> Int<s> {
  Convert.convert(t)
}

fn main() {
  _ = truncate_bad(500ms)
}
",
    );
    assert!(
        errs.iter().any(|m| m.contains("truncate")),
        "expected truncation refusal, got: {errs:?}"
    );

    // 7. Converting between incompatible base dimensions is refused.
    let errs = refused_messages(
        "unit m
unit s

fn bad_conv(x: f64<m>) -> f64<s> {
  Convert.convert(x)
}

fn main() {
  _ = bad_conv(1.0m)
}
",
    );
    assert!(
        errs.iter().any(|m| m.contains("`m`") && m.contains("`s`")),
        "expected incompatible dimension error, got: {errs:?}"
    );

    // 8. Cyclic unit definition is refused.
    let errs = refused_messages(
        "unit a = b
unit b = a

fn main() {}
",
    );
    assert!(
        errs.iter().any(|m| m.contains("defined in terms of itself")),
        "expected cycle error, got: {errs:?}"
    );

    // 9. Non-numeric type with unit annotation is refused.
    let errs = refused_messages(
        "unit m

fn main() {
  s: str<m> = \"hi\"
  _ = s
}
",
    );
    assert!(
        errs.iter().any(|m| m.contains("numeric")),
        "expected numeric-only error, got: {errs:?}"
    );
}

fn units_erase_to_identical_scalar_ir_as_bare_numbers() {
    let with_units = "use std.console (Console, print)

unit m
unit s

fn kinematics(x0: f64<m>, v: f64<m / s>, t: f64<s>) -> f64<m> {
  x0 + v * t
}

fn main() <Console, Alloc> {
  d = kinematics(10.0m, 3.5m / 1.0s, 4.0s)
  print(\"{d}\")
}
";
    let bare = "use std.console (Console, print)

fn kinematics(x0: f64, v: f64, t: f64) -> f64 {
  x0 + v * t
}

fn main() <Console, Alloc> {
  d = kinematics(10.0, 3.5 / 1.0, 4.0)
  print(\"{d}\")
}
";
    let unit_prog = lower(with_units.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let bare_prog = lower(bare.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        unit_prog, bare_prog,
        "unit-typed program must lower to identical scalar IR as bare numeric program"
    );
}

fn private_unit_is_refused_when_imported_from_another_module() {
    let secret = "unit secret_m
pub unit pub_m
";
    let main = "use secret (secret_m)

fn main() {
  x: f64<secret_m> = 1.0secret_m
  _ = x
}
";
    let err = lower_project(main.as_bytes(), &[("secret", secret)])
        .expect_err("importing a private unit must fail");
    assert!(
        err.iter().any(|e| e.message.contains("secret_m")),
        "expected error mentioning `secret_m`, got: {err:?}"
    );
}

fn unit_keyword_remains_contextual_for_variables_params_and_fields() {
    let source = "use std.console (Console, print)

unit m

struct Boxed {
  unit: 0..100
}

fn double_unit(unit: 0..100) -> Int {
  unit * 2
}

fn main() <Console, Alloc> {
  unit = 21
  b = Boxed(unit: unit)
  r = double_unit(b.unit)
  d: f64<m> = 3.0m
  print(\"{r} {d}\")
}
";
    assert_eq!(printed(source), ["42 3.0"]);
}

fn hash_is_refused_on_float_units_and_allowed_on_int_units() {
    let ok = "use std.console (Console, print)

unit ms

fn main() <Console, Alloc> {
  a: Int<ms> = 42ms
  h = Hash.hash(a)
  print(\"{h == Hash.hash(42ms)}\")
}
";
    assert_eq!(printed(ok), ["true"]);

    let bad = "unit m

fn main() {
  x: f64<m> = 1.0m
  _ = Hash.hash(x)
}
";
    let errs = refused_messages(bad);
    assert!(
        errs.iter().any(|m| m.contains("Hash")),
        "expected Hash error for float unit, got: {errs:?}"
    );
}

fn wide_integer_scaled_unit_conversion_and_dimensionless_int_suffix() {
    let source = "use std.console (Console, print)

unit ms
unit s = 1000 ms
unit one = 1

fn to_wide_ms(t: i64<s>) -> i128<ms> {
  Convert.convert(t)
}

fn to_wide_from_wide(t: -10_000_000_000_000_000_000_000..10_000_000_000_000_000_000_000<s>) -> i128<ms> {
  Convert.convert(t)
}

fn zero_to_wide(t: 0..1<s>) -> i128<ms> {
  Convert.convert(t)
}

fn main() <Console, Alloc> {
  a: i64<s> = 5_000_000_000_000_000s
  w1 = to_wide_ms(a)
  b: -10_000_000_000_000_000_000_000..10_000_000_000_000_000_000_000<s> = -2_000_000_000_000_000_000_000s
  w2 = to_wide_from_wide(b)
  z = zero_to_wide(0s)
  plain: Int = 5one
  print(\"{w1} {w2} {z} {plain}\")
}
";
    assert_eq!(
        printed(source),
        ["5000000000000000000 -2000000000000000000000000 0 5"]
    );
}

fn unit_typed_programs_execute_identically_on_every_runnable_target() {
    let source = "use std.console (Console, print)

unit m
unit s
unit ms = 1 / 1000 s

fn main() <Console, Alloc> {
  d = 150.0m
  t = 3.0s
  v = d / t
  back = v * t
  ms_val: f64<ms> = Convert.convert(t)
  print(\"{v} {back} {ms_val}\")
}
";
    let expected = b"50.0 150.0 3000.0\n";
    let eval = scalar::run(&lower(source.as_bytes()).unwrap());
    assert_eq!(eval.stdout, expected);
    for target in targets::runnable() {
        let bytes = targets::build(source.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes, expected]);
        if targets::fingerprinting() {
            continue;
        }
        let ran = targets::run(&bytes);
        assert_eq!(ran.status, 0, "{}", target.name());
        assert_eq!(ran.stdout, expected, "{}", target.name());
    }
}
