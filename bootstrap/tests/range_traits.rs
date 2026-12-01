//! A range has every trait implemented for a range that holds it, among sizes
//! the one it is kept at, except `Wrapping`, which is exact. Overlapping range
//! implementations (other than two different named sizes) are refused at the
//! second. A bounded type parameter that meets a bound through a wider range
//! becomes that wider range.

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "the_pages_double_example_and_overlapping_impls",
        the_pages_double_example_and_overlapping_impls,
    ),
    (
        "a_range_gets_the_impl_that_holds_it_and_none_otherwise",
        a_range_gets_the_impl_that_holds_it_and_none_otherwise,
    ),
    (
        "overlapping_range_impls_are_refused_at_the_second",
        overlapping_range_impls_are_refused_at_the_second,
    ),
    (
        "wrapping_is_only_for_a_range_that_fills_a_size",
        wrapping_is_only_for_a_range_that_fills_a_size,
    ),
    (
        "a_bounded_type_parameter_becomes_the_wider_range",
        a_bounded_type_parameter_becomes_the_wider_range,
    ),
    (
        "generated_bounded_calls_widen_result_to_the_size_and_match_direct_calls",
        generated_bounded_calls_widen_result_to_the_size_and_match_direct_calls,
    ),
    (
        "trait_call_refuses_list_stride_widening",
        trait_call_refuses_list_stride_widening,
    ),
    (
        "widening_user_defined_generic_enums_preserves_signed_values_and_remaps_slots",
        widening_user_defined_generic_enums_preserves_signed_values_and_remaps_slots,
    ),
];

fn printed(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    String::from_utf8(scalar::run(&program).stdout).expect("text")
}

fn the_pages_double_example_and_overlapping_impls() {
    let works = "use std.console (console, print)\n\n\
trait Double[T] {\n  fn double(x: T) -> Nat\n}\n\n\
impl Double[Byte] {\n  fn double(x: Byte) -> Nat { x * 2 }\n}\n\n\
fn twice(x: 0..10) -> Nat { double(x) }\n\n\
fn main() <console, alloc> {\n  print(\"{twice(3)}\")\n}\n";
    assert_eq!(printed(works), "6\n");

    let inside = "use std.console (console, print)\n\n\
trait Double[T] {\n  fn double(x: T) -> Nat\n}\n\n\
impl Double[Byte] {\n  fn double(x: Byte) -> Nat { x * 2 }\n}\n\n\
impl Double[0..100] {\n  fn double(x: 0..100) -> Nat { x + x }\n}\n\n\
fn main() <console, alloc> {\n  x: 0..10 = 3\n  print(\"{double(x)}\")\n}\n";
    let errors = check(inside.as_bytes()).expect_err("inside range impl refused");
    assert!(
        errors.iter().any(|e| {
            e.message.contains("`Double`")
                && e.message.contains("`Byte`")
                && e.message.contains("`0..100`")
                && e.message.contains("is inside")
        }),
        "{errors:?}"
    );

    let overlaps = "use std.console (console, print)\n\n\
trait Double[T] {\n  fn double(x: T) -> Nat\n}\n\n\
impl Double[0..100] {\n  fn double(x: 0..100) -> Nat { x + x }\n}\n\n\
impl Double[-50..50] {\n  fn double(x: -50..50) -> Nat { 0 }\n}\n\n\
fn main() <console, alloc> {\n  x: 0..10 = 3\n  print(\"{double(x)}\")\n}\n";
    let errors = check(overlaps.as_bytes()).expect_err("overlapping range impl refused");
    assert!(
        errors.iter().any(|e| {
            e.message.contains("`Double`")
                && e.message.contains("`0..100`")
                && e.message.contains("`-50..50`")
                && e.message.contains("overlaps")
        }),
        "{errors:?}"
    );
}

/// Generates three disjoint non-empty ranges and a fourth value range that is
/// either inside one of them or outside them all, and checks direct calls,
/// bounded generic calls, and `Box`, `Option`, tuple, and `List`.
fn a_range_gets_the_impl_that_holds_it_and_none_otherwise() {
    generate::check(
        8501,
        12,
        |g: &mut Gen| {
            // Three non-overlapping ranges inside 0..256 so all fit in 8-bit unsigned
            // (so `List[T]` keeps the same element size), plus a wider 16-bit range.
            let a0 = g.below(30) as i64;
            let a1 = a0 + 10 + g.below(20) as i64;
            let b0 = a1 + 5 + g.below(20) as i64;
            let b1 = b0 + 10 + g.below(20) as i64;
            let c0 = 300 + g.below(50) as i64;
            let c1 = c0 + 50 + g.below(50) as i64;
            let which = g.below(4);
            let (v0, v1) = match which {
                0 => {
                    let lo = a0 + g.below(((a1 - a0) / 2).max(1) as usize) as i64;
                    let hi = lo + 1 + g.below((a1 - lo) as usize) as i64;
                    (lo, hi)
                }
                1 => {
                    let lo = b0 + g.below(((b1 - b0) / 2).max(1) as usize) as i64;
                    let hi = lo + 1 + g.below((b1 - lo) as usize) as i64;
                    (lo, hi)
                }
                2 => {
                    let lo = c0 + g.below(((c1 - c0) / 2).max(1) as usize) as i64;
                    let hi = lo + 1 + g.below((c1 - lo) as usize) as i64;
                    (lo, hi)
                }
                // Straddles the gap between range 0 and range 1, so none holds it.
                _ => (a1 - 1, b0 + 2),
            };
            ((a0, a1), (b0, b1), (c0, c1), (v0, v1), which)
        },
        |&(r0, r1, r2, (v0, v1), which)| {
            let impls = format!(
                "use std.console (console, print)\n\n\
trait Tag[T] {{\n  fn tag(x: T) -> str\n}}\n\n\
struct Box[T] {{\n  item: T\n}}\n\n\
impl Tag[{}..{}] {{\n  fn tag(x: {}..{}) -> str {{ \"r0\" }}\n}}\n\n\
impl Tag[{}..{}] {{\n  fn tag(x: {}..{}) -> str {{ \"r1\" }}\n}}\n\n\
impl Tag[{}..{}] {{\n  fn tag(x: {}..{}) -> str {{ \"r2\" }}\n}}\n\n\
impl[T] Tag[Box[T]]\n  requires Tag[T]\n{{\n  fn tag(x: Box[T]) -> str {{ tag(x.item) }}\n}}\n\n\
fn ask[T: Tag](x: T) -> str {{ tag(x) }}\n\
fn ask_opt[T: Tag](o: Option[T]) -> str {{\n  match o {{\n    .some(x) {{ tag(x) }}\n    .none {{ \"none\" }}\n  }}\n}}\n\
fn ask_pair[T: Tag](p: (T, T)) -> str {{\n  match p {{\n    (a, _) {{ tag(a) }}\n  }}\n}}\n\
fn ask_list[T: Tag](xs: List[T]) -> str\n  requires xs.size > 0\n{{ tag(xs[0]) }}\n\n",
                r0.0, r0.1, r0.0, r0.1, r1.0, r1.1, r1.0, r1.1, r2.0, r2.1, r2.0, r2.1,
            );
            let val = v0;
            let ty = format!("{v0}..{v1}");
            if which < 3 {
                let want = format!("r{which}");
                let source = format!(
                    "{impls}fn main() <console, alloc> {{\n  \
                     x: {ty} = {val}\n  \
                     b: Box[{ty}] = Box(item: x)\n  \
                     o: Option[{ty}] = Option.some(x)\n  \
                     p: ({ty}, {ty}) = (x, x)\n  \
                     xs: List[{ty}] = [x]\n  \
                     print(tag(x))\n  \
                     print(ask(x))\n  \
                     print(tag(b))\n  \
                     print(ask_opt(o))\n  \
                     print(ask_pair(p))\n  \
                     print(ask_list(xs))\n\
                     }}\n"
                );
                let expected = format!("{want}\n{want}\n{want}\n{want}\n{want}\n{want}\n");
                assert_eq!(printed(&source), expected, "for\n{source}");
            } else {
                for call in [
                    format!("x: {ty} = {val}\n  print(tag(x))"),
                    format!("x: {ty} = {val}\n  print(ask(x))"),
                    format!("x: {ty} = {val}\n  b: Box[{ty}] = Box(item: x)\n  print(tag(b))"),
                    format!(
                        "x: {ty} = {val}\n  o: Option[{ty}] = Option.some(x)\n  print(ask_opt(o))"
                    ),
                    format!("x: {ty} = {val}\n  p: ({ty}, {ty}) = (x, x)\n  print(ask_pair(p))"),
                    format!("x: {ty} = {val}\n  xs: List[{ty}] = [x]\n  print(ask_list(xs))"),
                ] {
                    let source = format!("{impls}fn main() <console, alloc> {{\n  {call}\n}}\n");
                    let errors = check(source.as_bytes()).expect_err("no impl holds range");
                    assert!(
                        errors.iter().any(|e| e.message.contains("`Tag`")),
                        "{errors:?} for\n{source}"
                    );
                }
            }
        },
    );
}

fn overlapping_range_impls_are_refused_at_the_second() {
    generate::check(
        8502,
        12,
        |g: &mut Gen| {
            let a0 = g.below(100) as i64 - 50;
            let a1 = a0 + 10 + g.below(50) as i64;
            let inside = g.one_in(2);
            let (b0, b1) = if inside {
                let lo = a0 + g.below(((a1 - a0) / 2).max(1) as usize) as i64;
                let hi = (lo + 1 + g.below((a1 - lo) as usize) as i64).min(a1);
                // Avoid exact equality so we test containment rather than duplicate.
                if lo == a0 && hi == a1 {
                    (a0 + 1, a1)
                } else {
                    (lo, hi)
                }
            } else {
                let lo = a0 + 1 + g.below((a1 - a0 - 1).max(1) as usize) as i64;
                let hi = a1 + 1 + g.below(30) as i64;
                (lo, hi)
            };
            (a0, a1, b0, b1, inside)
        },
        |&(a0, a1, b0, b1, inside)| {
            let source = format!(
                "use std.console (console, print)\n\n\
                 trait Mark[T] {{\n  fn mark(x: T) -> Nat\n}}\n\n\
                 impl Mark[{a0}..{a1}] {{\n  fn mark(x: {a0}..{a1}) -> Nat {{ 1 }}\n}}\n\n\
                 impl Mark[{b0}..{b1}] {{\n  fn mark(x: {b0}..{b1}) -> Nat {{ 2 }}\n}}\n\n\
                 fn main() <console, alloc> {{\n  x: {a0}..{a1} = {a0}\n  print(\"{{mark(x)}}\")\n}}\n"
            );
            let errors = check(source.as_bytes()).expect_err("overlapping range impls refused");
            let relation = if inside { "is inside" } else { "overlaps" };
            assert!(
                errors.iter().any(|e| {
                    e.message.contains("`Mark`") && e.message.contains(relation)
                }),
                "expected `{relation}` in {errors:?} for\n{source}"
            );
        },
    );
}

fn wrapping_is_only_for_a_range_that_fills_a_size() {
    const SIZES: [(&str, &str, &str); 8] = [
        ("i8", "-128..128", "-127..128"),
        ("i16", "-32768..32768", "-32767..32768"),
        ("i32", "-2147483648..2147483648", "-2147483647..2147483648"),
        (
            "i64",
            "-9223372036854775808..9223372036854775808",
            "-9223372036854775807..9223372036854775808",
        ),
        ("u8", "0..256", "0..255"),
        ("u16", "0..65536", "0..65535"),
        ("u32", "0..4294967296", "0..4294967295"),
        ("u64", "0..18446744073709551616", "0..18446744073709551615"),
    ];
    for (_, full, narrow) in SIZES {
        let ok = format!(
            "use std.console (console, print)\n\
             use std.int (saturating_add, wrapping_add)\n\n\
             fn main() <console, alloc> {{\n  \
             x: {full} = 1\n  \
             print(\"{{wrapping_add(x, 1)}} {{saturating_add(x, 1)}}\")\n\
             }}\n"
        );
        assert_eq!(printed(&ok), "2 2\n", "for {full}");

        for op in ["wrapping_add", "saturating_add"] {
            let bad = format!(
                "use std.console (console, print)\n\
                 use std.int ({op})\n\n\
                 fn f(x: {narrow}) -> {narrow} {{ {op}(x, 1) }}\n\n\
                 fn main() <console, alloc> {{\n  x: {narrow} = 1\n  print(\"{{f(x)}}\")\n}}\n"
            );
            let errors = check(bad.as_bytes()).expect_err("narrow range has no Wrapping");
            assert!(
                errors.iter().any(|e| e.message.contains("`Wrapping`")),
                "{errors:?} for\n{bad}"
            );
        }
    }

    for (sig, call) in [
        ("fn next(i: 0..101) -> 0..101 { wrapping_add(i, 1) }", "next(1)"),
        ("fn f(i: 0..101) -> Byte { wrapping_add(i, 1) }", "f(1)"),
    ] {
        let bad = format!(
            "use std.console (console, print)\n\
             use std.int (wrapping_add)\n\n{sig}\n\n\
             fn main() <console, alloc> {{\n  print(\"{{{call}}}\")\n}}\n"
        );
        let errors = check(bad.as_bytes()).expect_err("0..101 has no Wrapping");
        assert!(
            errors.iter().any(|e| e.message.contains("`Wrapping`")),
            "{errors:?} for\n{bad}"
        );
    }
}

fn a_bounded_type_parameter_becomes_the_wider_range() {
    // Prelude `Bits`: `flip(x)` prints 252 and is typed `u8`.
    let flip_ok = "use std.bits (Bits, bit_not)\n\
use std.console (console, print)\n\n\
fn flip[T: Bits](a: T) -> T { bit_not(a) }\n\n\
fn main() <console, alloc> {\n  \
x: 0..10 = 3\n  \
print(\"{flip(x)}\")\n\
}\n";
    assert_eq!(printed(flip_ok), "252\n");

    let flip_narrow = "use std.bits (Bits, bit_not)\n\n\
fn flip[T: Bits](a: T) -> T { bit_not(a) }\n\n\
fn main() {\n  \
x: 0..10 = 3\n  \
y: 0..10 = flip(x)\n\
}\n";
    assert!(
        check(flip_narrow.as_bytes()).is_err(),
        "binding flip(x) to 0..10 must be refused"
    );

    // Program's own trait `Step[T] { fn step(x: T) -> T }`, through a generic
    // function, an `impl`, `Option`, a struct, a tuple, and a `List`.
    let header = "use std.console (console, print)\n\
use std.int (wrapping_add)\n\n\
trait Step[T] {\n  fn step(x: T) -> T\n}\n\n\
impl Step[Byte] {\n  fn step(x: Byte) -> Byte { wrapping_add(x, 1) }\n}\n\n\
struct Box[T] {\n  item: T\n}\n\n\
impl[T] Step[Box[T]]\n  requires Step[T]\n{\n  fn step(x: Box[T]) -> Box[T] { Box(item: step(x.item)) }\n}\n\n\
fn go[T: Step](x: T) -> T { step(x) }\n\
fn go_opt[T: Step](o: Option[T]) -> Option[T] {\n  match o {\n    .some(x) { .some(step(x)) }\n    .none { .none }\n  }\n}\n\
fn go_box[T: Step](b: Box[T]) -> Box[T] { Box(item: step(b.item)) }\n\
fn go_pair[T: Step](p: (T, T)) -> (T, T) {\n  match p {\n    (a, b) { (step(a), step(b)) }\n  }\n}\n\
fn go_list[T: Step](xs: List[T]) -> List[T] <alloc>\n  requires xs.size > 0\n{ [step(xs[0])] }\n\n";

    let ok = format!(
        "{header}fn main() <console, alloc> {{\n  \
         x: 0..10 = 9\n  \
         b: Box[0..10] = Box(item: x)\n  \
         o: Option[0..10] = Option.some(x)\n  \
         p: (0..10, 0..10) = (x, x)\n  \
         xs: List[0..10] = [x]\n  \
         r1: Byte = go(x)\n  \
         r2: Box[Byte] = step(b)\n  \
         r3: Option[Byte] = go_opt(o)\n  \
         r4: Box[Byte] = go_box(b)\n  \
         r5: (Byte, Byte) = go_pair(p)\n  \
         r6: List[Byte] = go_list(xs)\n  \
         print(\"{{r1}} {{r2.item}} {{r3}} {{r4.item}} {{r5}} {{r6}}\")\n\
         }}\n"
    );
    assert_eq!(printed(&ok), "10 10 .some(10) 10 (10, 10) [10]\n");

    for bad_line in [
        "r: 0..10 = go(x)",
        "r: Box[0..10] = step(b)",
        "r: Option[0..10] = go_opt(o)",
        "r: Box[0..10] = go_box(b)",
        "r: (0..10, 0..10) = go_pair(p)",
        "r: List[0..10] = go_list(xs)",
    ] {
        let bad = format!(
            "{header}fn main() <alloc> {{\n  \
             x: 0..10 = 9\n  \
             b: Box[0..10] = Box(item: x)\n  \
             o: Option[0..10] = Option.some(x)\n  \
             p: (0..10, 0..10) = (x, x)\n  \
             xs: List[0..10] = [x]\n  \
             {bad_line}\n\
             }}\n"
        );
        assert!(
            check(bad.as_bytes()).is_err(),
            "narrowing result must be refused for `{bad_line}`"
        );
    }
}

fn generated_bounded_calls_widen_result_to_the_size_and_match_direct_calls() {
    generate::check(
        8503,
        12,
        |g: &mut Gen| {
            // Pick a size (unsigned or signed, 8/16/32 bits) and a strictly
            // narrower subrange whose holder is that size.
            let kind = g.below(6);
            let (size_ty, lo, hi) = match kind {
                0 => ("u8", 0i64, 1 + g.below(250) as i64),
                1 => ("u16", 256i64, 300 + g.below(1000) as i64),
                2 => ("u32", 70000i64, 70100 + g.below(1000) as i64),
                3 => ("i8", -100i64 + g.below(50) as i64, 1 + g.below(50) as i64),
                4 => (
                    "i16",
                    -500i64 - g.below(500) as i64,
                    1 + g.below(500) as i64,
                ),
                _ => (
                    "i32",
                    -50000i64 - g.below(500) as i64,
                    1 + g.below(500) as i64,
                ),
            };
            let val = lo + g.below((hi - lo) as usize) as i64;
            (size_ty, lo, hi, val)
        },
        |&(size_ty, lo, hi, val)| {
            let range_ty = format!("{lo}..{hi}");
            let ok = format!(
                "use std.bits (Bits, bit_not, {size_ty})\n\
                 use std.console (console, print)\n\
                 use std.int (wrapping_add)\n\n\
                 trait Bump[T] {{\n  fn bump(x: T) -> T\n}}\n\n\
                 impl Bump[{size_ty}] {{\n  fn bump(x: {size_ty}) -> {size_ty} {{ wrapping_add(x, 1) }}\n}}\n\n\
                 fn flip[T: Bits](a: T) -> T {{ bit_not(a) }}\n\
                 fn go[T: Bump](a: T) -> T {{ bump(a) }}\n\n\
                 fn main() <console, alloc> {{\n  \
                 x: {range_ty} = {val}\n  \
                 a: {size_ty} = flip(x)\n  \
                 b: {size_ty} = bit_not(x)\n  \
                 c: {size_ty} = go(x)\n  \
                 d: {size_ty} = bump(x)\n  \
                 print(\"{{a}} {{b}} {{c}} {{d}}\")\n\
                 }}\n"
            );
            let out = printed(&ok);
            let parts: Vec<&str> = out.trim().split(' ').collect();
            assert_eq!(parts.len(), 4, "for\n{ok}");
            assert_eq!(parts[0], parts[1], "flip vs bit_not for\n{ok}");
            assert_eq!(parts[2], parts[3], "go vs bump for\n{ok}");

            // Binding the result back to the narrower range is refused.
            let bad = format!(
                "use std.bits (Bits, bit_not)\n\n\
                 fn flip[T: Bits](a: T) -> T {{ bit_not(a) }}\n\n\
                 fn main() {{\n  \
                 x: {range_ty} = {val}\n  \
                 y: {range_ty} = flip(x)\n\
                 }}\n"
            );
            assert!(
                check(bad.as_bytes()).is_err(),
                "flip result must not fit {range_ty} without proof"
            );
        },
    );
}

fn trait_call_refuses_list_stride_widening() {
    // 1. Generic `impl` widening `List[0..10]` (8-bit) to `List[0..500]` (16-bit).
    let generic_impl = "use std.console (console, print)\n\n\
trait Tag[T] {\n  fn tag(x: T) -> str\n}\n\n\
impl Tag[0..500] {\n  fn tag(x: 0..500) -> str { \"wide\" }\n}\n\n\
impl[T] Tag[List[T]]\n  requires Tag[T]\n{\n  fn tag(x: List[T]) -> str {\n    if x.size > 0 { tag(x[0]) } else { \"empty\" }\n  }\n}\n\n\
fn main() <console, alloc> {\n  xs: List[0..10] = [3]\n  print(tag(xs))\n}\n";
    assert!(
        check(generic_impl.as_bytes()).is_err(),
        "generic impl widening List element stride must be refused"
    );

    // 2. Trait function with its own bounded type parameter widening `List[0..10]` to `List[0..500]`.
    let own_bound = "use std.console (console, print)\n\n\
trait Tag[T] {\n  fn tag(x: T) -> str\n}\n\n\
impl Tag[0..500] {\n  fn tag(x: 0..500) -> str { \"wide\" }\n}\n\n\
trait Emit[A] {\n  fn emit[W: Tag](a: A, xs: List[W]) -> str\n}\n\n\
impl Emit[bool] {\n  fn emit[W: Tag](a: bool, xs: List[W]) -> str {\n    if xs.size > 0 { tag(xs[0]) } else { \"empty\" }\n  }\n}\n\n\
fn main() <console, alloc> {\n  xs: List[0..10] = [3]\n  print(emit(true, xs))\n}\n";
    assert!(
        check(own_bound.as_bytes()).is_err(),
        "trait function own bound widening List element stride must be refused"
    );

    // 3. Regular generic function widening `List[0..10]` to `List[0..500]`.
    let generic_fn = "use std.console (console, print)\n\n\
trait Tag[T] {\n  fn tag(x: T) -> str\n}\n\n\
impl Tag[0..500] {\n  fn tag(x: 0..500) -> str { \"wide\" }\n}\n\n\
fn first_tag[T: Tag](xs: List[T]) -> str {\n  if xs.size > 0 { tag(xs[0]) } else { \"empty\" }\n}\n\n\
fn main() <console, alloc> {\n  xs: List[0..10] = [3]\n  print(first_tag(xs))\n}\n";
    assert!(
        check(generic_fn.as_bytes()).is_err(),
        "generic function widening List element stride must be refused"
    );

    // 4. Boxed recursive generic enum widening `Chain[-5..5]` (8-bit) to `Chain[Int]` (64-bit).
    let boxed_enum_fn = "use std.console (console, print)\n\
use std.int (wrapping_add)\n\n\
trait Bump[T] {\n  fn bump(x: T) -> T\n}\n\n\
impl Bump[Int] {\n  fn bump(x: Int) -> Int { wrapping_add(x, 1) }\n}\n\n\
enum Chain[T] {\n  cons: (T, Chain[T])\n  nil\n}\n\n\
fn head_bump[T: Bump](c: Chain[T]) -> Option[T] {\n  match c {\n    .cons((v, _)) { .some(bump(v)) }\n    .nil { .none }\n  }\n}\n\n\
fn main() <console, alloc> {\n  x: -5..5 = -3\n  c: Chain[-5..5] = Chain.cons((x, Chain.nil))\n  print(\"{head_bump(c)}\")\n}\n";
    assert!(
        check(boxed_enum_fn.as_bytes()).is_err(),
        "generic function widening boxed recursive enum payload layout must be refused"
    );

    let boxed_enum_impl = "use std.console (console, print)\n\
use std.int (wrapping_add)\n\n\
trait Bump[T] {\n  fn bump(x: T) -> T\n}\n\n\
impl Bump[Int] {\n  fn bump(x: Int) -> Int { wrapping_add(x, 1) }\n}\n\n\
enum Chain[T] {\n  cons: (T, Chain[T])\n  nil\n}\n\n\
impl[T] Bump[Chain[T]]\n  requires Bump[T]\n{\n  fn bump(x: Chain[T]) -> Chain[T] {\n    match x {\n      .cons((v, rest)) { .cons((bump(v), rest)) }\n      .nil { .nil }\n    }\n  }\n}\n\n\
fn main() <console, alloc> {\n  x: -5..5 = -3\n  c: Chain[-5..5] = Chain.cons((x, Chain.nil))\n  print(\"{bump(c)}\")\n}\n";
    assert!(
        check(boxed_enum_impl.as_bytes()).is_err(),
        "generic impl widening boxed recursive enum payload layout must be refused"
    );
}

fn widening_user_defined_generic_enums_preserves_signed_values_and_remaps_slots() {
    let source = "use std.console (console, print)\n\
use std.int (wrapping_add)\n\n\
trait Bump[T] {\n  fn bump(x: T) -> T\n}\n\n\
impl Bump[Int] {\n  fn bump(x: Int) -> Int { wrapping_add(x, 1) }\n}\n\n\
enum Wrap[T] {\n  val: T\n  empty\n}\n\n\
enum Either[T] {\n  left: T\n  right: Int\n}\n\n\
impl[T] Bump[Wrap[T]]\n  requires Bump[T]\n{\n  fn bump(x: Wrap[T]) -> Wrap[T] {\n    match x {\n      .val(v) { .val(bump(v)) }\n      .empty { .empty }\n    }\n  }\n}\n\n\
fn bump_wrap[T: Bump](w: Wrap[T]) -> Wrap[T] {\n  match w {\n    .val(v) { .val(bump(v)) }\n    .empty { .empty }\n  }\n}\n\n\
fn bump_either[T: Bump](e: Either[T]) -> Either[T] {\n  match e {\n    .left(v) { .left(bump(v)) }\n    .right(n) { .right(n) }\n  }\n}\n\n\
fn main() <console, alloc> {\n  \
x: -10..10 = -3\n  \
w1: Wrap[-10..10] = Wrap.val(x)\n  \
w2: Wrap[-10..10] = Wrap.empty\n  \
e1: Either[-10..10] = Either.left(x)\n  \
e2: Either[-10..10] = Either.right(1000)\n  \
a: Wrap[Int] = bump_wrap(w1)\n  \
b: Wrap[Int] = bump(w1)\n  \
c: Wrap[Int] = bump_wrap(w2)\n  \
d: Either[Int] = bump_either(e1)\n  \
f: Either[Int] = bump_either(e2)\n  \
print(\"{a} {b} {c} {d} {f}\")\n\
}\n";
    assert_eq!(
        printed(source),
        ".val(-2) .val(-2) .empty .left(-2) .right(1000)\n"
    );
}
