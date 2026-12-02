//! `Int`, `Nat`, `Byte`, and the sized integer types (`u8`..`u128`, `i8`..`i128`)
//! are in the prelude with no import. `Int` is `i64`, `Nat` is `u64`, and `Byte`
//! is `u8`, so a value of one is a value of the other.

use smith::compile;
use smith::target::Target;

use crate::Test;
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "all_sized_integers_work_with_no_use_in_signatures_bindings_structs_enums_and_generics",
        all_sized_integers_work_with_no_use_in_signatures_bindings_structs_enums_and_generics,
    ),
    (
        "sized_integers_compile_to_the_same_bytes_as_their_ranges",
        sized_integers_compile_to_the_same_bytes_as_their_ranges,
    ),
    (
        "a_value_of_int_is_a_value_of_i64_and_a_value_of_byte_is_a_value_of_u8",
        a_value_of_int_is_a_value_of_i64_and_a_value_of_byte_is_a_value_of_u8,
    ),
    (
        "an_error_names_a_type_as_the_file_wrote_it",
        an_error_names_a_type_as_the_file_wrote_it,
    ),
    (
        "sized_integers_are_in_the_prelude_and_not_imported_from_std_bits",
        sized_integers_are_in_the_prelude_and_not_imported_from_std_bits,
    ),
];

fn builds(source: &str) -> Result<Vec<u8>, String> {
    compile(source.as_bytes(), Target::host().unwrap_or_else(any)).map_err(|e| format!("{e:?}"))
}

fn errors(source: &str) -> String {
    match smith::check(source.as_bytes()) {
        Ok(e) | Err(e) => e.iter().map(|e| format!("{e:?}")).collect::<Vec<_>>().join("\n"),
    }
}

fn all_sized_integers_work_with_no_use_in_signatures_bindings_structs_enums_and_generics() {
    let all = [
        "u8", "u16", "u32", "u64", "u128", "i8", "i16", "i32", "i64", "i128",
    ];
    let fields: String = all.iter().map(|n| format!("  f_{n}: {n}\n")).collect();
    let cases: String = all.iter().map(|n| format!("  c_{n}: {n}\n")).collect();
    let params: String = all
        .iter()
        .map(|n| format!("p_{n}: {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let inits: String = all
        .iter()
        .map(|n| format!("f_{n}: id(p_{n})"))
        .collect::<Vec<_>>()
        .join(", ");
    let bindings: String = all.iter().map(|n| format!("  v_{n}: {n} = 1\n")).collect();
    let args: String = all
        .iter()
        .map(|n| format!("v_{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!(
        "struct All {{\n{fields}}}\n\n\
         enum One {{\n{cases}}}\n\n\
         fn id[T](x: take T) -> T {{ x }}\n\n\
         fn pack({params}) -> All {{\n  All({inits})\n}}\n\n\
         fn main() {{\n{bindings}  a = pack({args})\n  o: One = .c_u128(a.f_u128)\n  p: One = .c_i128(a.f_i128)\n}}\n"
    );
    assert!(builds(&source).is_ok(), "{}", errors(&source));
    let source = "use std.bits (bit_and)\n\nfn f(x: u32) -> u32 { bit_and(x, 255) }\nfn main() { f(300) }\n";
    assert!(builds(source).is_ok(), "{}", errors(source));
}

fn sized_integers_compile_to_the_same_bytes_as_their_ranges() {
    let pairs = [
        ("u8", "0..256", "255", "256"),
        ("u16", "0..65536", "65535", "65536"),
        ("u32", "0..4294967296", "4294967295", "4294967296"),
        (
            "u64",
            "0..18446744073709551616",
            "18446744073709551615",
            "18446744073709551616",
        ),
        ("i8", "-128..128", "-128", "128"),
        ("i16", "-32768..32768", "-32768", "32768"),
        ("i32", "-2147483648..2147483648", "-2147483648", "2147483648"),
        (
            "i64",
            "-9223372036854775808..9223372036854775808",
            "-9223372036854775808",
            "9223372036854775808",
        ),
    ];
    for (name, range, valid, overflow) in pairs {
        let by_name = format!("fn f(x: {name}) -> {name} {{ x }}\nfn main() {{ v: {name} = {valid}\n  f(v)\n}}\n");
        let by_range = format!("fn f(x: {range}) -> {range} {{ x }}\nfn main() {{ v: {range} = {valid}\n  f(v)\n}}\n");
        assert_eq!(
            builds(&by_name).unwrap_or_else(|e| panic!("{name}: {e}")),
            builds(&by_range).unwrap_or_else(|e| panic!("{range}: {e}")),
            "{name} should compile to the same bytes as {range}"
        );
        let bad = format!("fn main() {{ v: {name} = {overflow} }}\n");
        assert!(smith::check(bad.as_bytes()).is_err(), "{name} should refuse {overflow}");
    }
    // 128-bit sized types accept their full 128-bit range and refuse out-of-range values.
    let u128_ok = "fn f(x: u128) -> u128 { x }\nfn main() {\n  a: u128 = 0\n  b: u128 = 340282366920938463463374607431768211455\n  c = f(a)\n  d = f(b)\n}\n";
    assert!(builds(u128_ok).is_ok(), "{}", errors(u128_ok));
    assert!(smith::check(b"fn main() { v: u128 = -1 }\n").is_err());
    let i128_ok = "fn f(x: i128) -> i128 { x }\nfn main() {\n  a: i128 = -170141183460469231731687303715884105728\n  b: i128 = 170141183460469231731687303715884105727\n  c = f(a)\n  d = f(b)\n}\n";
    assert!(builds(i128_ok).is_ok(), "{}", errors(i128_ok));
    assert!(
        smith::check(b"fn main() { v: i128 = 170141183460469231731687303715884105728 }\n").is_err()
    );
}

fn a_value_of_int_is_a_value_of_i64_and_a_value_of_byte_is_a_value_of_u8() {
    let source = "fn id(a: i64, b: u8, c: u64) -> (Int, Byte, Nat) { (a, b, c) }
fn back(a: Int, b: Byte, c: Nat) -> (i64, u8, u64) { id(a, b, c) }
fn main() {
  x: Int = 5
  y: i64 = x
  z: Byte = 7
  w: u8 = z
  n: Nat = 9
  m: u64 = n
  r: (i64, u8, u64) = back(y, w, m)
}
";
    assert!(builds(source).is_ok(), "{}", errors(source));
}

fn an_error_names_a_type_as_the_file_wrote_it() {
    let said = |source: &str| errors(source);
    let int = said("fn f(a: Int) -> Int { a }\nfn main() { f(\"x\") }\n");
    assert!(int.contains("`Int`") && !int.contains("`i64`"), "{int}");
    let old = said("fn f(a: i64) -> i64 { a }\nfn main() { f(\"x\") }\n");
    assert!(old.contains("`i64`") && !old.contains("`Int`"), "{old}");
    let byte = said("fn main() { b: Byte = 300 }\n");
    assert!(byte.contains("`Byte`") && !byte.contains("`u8`"), "{byte}");
    let old = said("fn main() { b: u8 = 300 }\n");
    assert!(old.contains("`u8`") && !old.contains("`Byte`"), "{old}");
    let other = said("fn main() { b: i32 = 3000000000 }\n");
    assert!(other.contains("`i32`"), "{other}");
}

fn sized_integers_are_in_the_prelude_and_not_imported_from_std_bits() {
    for name in [
        "Int", "Byte", "Nat", "u8", "u16", "u32", "u64", "u128", "i8", "i16", "i32", "i64", "i128",
    ] {
        let said = errors(&format!("use std.bits ({name})\nfn main() {{ }}\n"));
        assert!(said.contains("is in the prelude"), "{name}: {said}");
    }
    let said = errors("use std.list (u16)\nfn main() { }\n");
    assert!(said.contains("is in the prelude"), "{said}");
}
