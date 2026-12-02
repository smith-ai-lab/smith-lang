//! Generators and properties of `loop`: over a range of whole numbers, and
//! open-ended until a `break`.
//!
//! Every generator works out the answer with the arithmetic of Rust on 128
//! bits, or by counting, so it shares nothing with the compiler.

use smith::scalar::{self, Op, Outcome, System};
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::{INTS, Int, value, with_header};
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "a_loop_over_a_range_sums_and_an_open_ended_loop_counts_until_it_breaks",
        a_loop_over_a_range_sums_and_an_open_ended_loop_counts_until_it_breaks,
    ),
    (
        "a_loop_over_a_range_runs_once_for_each_number_from_a_up_to_b_in_order",
        a_loop_over_a_range_runs_once_for_each_number_from_a_up_to_b_in_order,
    ),
    (
        "a_loop_over_a_range_compiles_exactly_when_arith_proves_that_it_is_ordered",
        a_loop_over_a_range_compiles_exactly_when_arith_proves_that_it_is_ordered,
    ),
    (
        "a_loop_over_a_range_from_zero_or_over_two_numbers_written_out_needs_nothing_written",
        a_loop_over_a_range_from_zero_or_over_two_numbers_written_out_needs_nothing_written,
    ),
    (
        "a_loop_over_the_numbers_of_a_type_that_has_eight_bits_runs_each_once_and_ends",
        a_loop_over_the_numbers_of_a_type_that_has_eight_bits_runs_each_once_and_ends,
    ),
    (
        "inside_a_loop_over_a_range_arith_knows_the_counter_is_inside_the_range",
        inside_a_loop_over_a_range_arith_knows_the_counter_is_inside_the_range,
    ),
    (
        "two_literal_ends_of_a_range_take_the_type_the_counter_is_used_as",
        two_literal_ends_of_a_range_take_the_type_the_counter_is_used_as,
    ),
    (
        "a_break_ends_the_nearest_loop_around_it_and_no_other",
        a_break_ends_the_nearest_loop_around_it_and_no_other,
    ),
    (
        "a_break_with_no_loop_to_end_is_an_error",
        a_break_with_no_loop_to_end_is_an_error,
    ),
    (
        "an_open_ended_loop_makes_its_function_and_every_caller_carry_diverge",
        an_open_ended_loop_makes_its_function_and_every_caller_carry_diverge,
    ),
    (
        "a_var_assigned_in_a_loop_is_known_to_arith_in_the_round_that_gave_it_and_only_there",
        a_var_assigned_in_a_loop_is_known_to_arith_in_the_round_that_gave_it_and_only_there,
    ),
    (
        "the_ends_of_a_range_are_values_from_when_the_loop_starts_and_nothing_ties_them_to_an_assigned_var",
        the_ends_of_a_range_are_values_from_when_the_loop_starts_and_nothing_ties_them_to_an_assigned_var,
    ),
    (
        "a_break_in_an_if_gives_arith_the_condition_that_is_false_in_the_rest_of_the_round",
        a_break_in_an_if_gives_arith_the_condition_that_is_false_in_the_rest_of_the_round,
    ),
    (
        "a_loop_that_decreases_a_measure_ends_without_diverge",
        a_loop_that_decreases_a_measure_ends_without_diverge,
    ),
    (
        "a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above_part_1_of_4",
        || a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above(0),
    ),
    (
        "a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above_part_2_of_4",
        || a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above(1),
    ),
    (
        "a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above_part_3_of_4",
        || a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above(2),
    ),
    (
        "a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above_part_4_of_4",
        || a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above(3),
    ),
    (
        "a_distance_to_an_end_is_proven_where_the_loop_goes_round_again_and_nowhere_before",
        a_distance_to_an_end_is_proven_where_the_loop_goes_round_again_and_nowhere_before,
    ),
    (
        "a_round_that_always_ends_in_break_has_no_place_to_go_round_again",
        a_round_that_always_ends_in_break_has_no_place_to_go_round_again,
    ),
    (
        "every_loop_with_decreases_that_compiles_ends",
        every_loop_with_decreases_that_compiles_ends,
    ),
    (
        "a_measure_is_never_computed_when_the_program_runs",
        a_measure_is_never_computed_when_the_program_runs,
    ),
    (
        "a_loop_over_a_range_is_one_counter_and_one_comparison_each_time_round",
        a_loop_over_a_range_is_one_counter_and_one_comparison_each_time_round,
    ),
    (
        "a_loop_over_0_to_256_binding_a_byte_prints_0_to_255_once_and_stops",
        a_loop_over_0_to_256_binding_a_byte_prints_0_to_255_once_and_stops,
    ),
    (
        "a_loop_whose_end_sits_at_the_edge_of_a_whole_number_type_runs_as_many_times_as_its_values",
        a_loop_whose_end_sits_at_the_edge_of_a_whole_number_type_runs_as_many_times_as_its_values,
    ),
    (
        "a_discarded_loop_binder_works_in_nested_and_sequential_loops",
        a_discarded_loop_binder_works_in_nested_and_sequential_loops,
    ),
    (
        "a_discarded_loop_binder_works_over_values_take_lists_invariants_and_outer_discards",
        a_discarded_loop_binder_works_over_values_take_lists_invariants_and_outer_discards,
    ),
    (
        "nested_discarded_take_loops_drop_each_element_without_leaking_memory",
        nested_discarded_take_loops_drop_each_element_without_leaking_memory,
    ),
    (
        "a_discarded_range_loop_does_not_attach_range_bounds_to_an_outer_binding",
        a_discarded_range_loop_does_not_attach_range_bounds_to_an_outer_binding,
    ),
];

pub const MACHINE: &[Test] = &[(
    "a_loop_whose_end_sits_at_the_edge_of_each_whole_number_type_counts_right_on_every_target",
    a_loop_whose_end_sits_at_the_edge_of_each_whole_number_type_counts_right_on_every_target,
)];

fn run(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    scalar::run(&program)
}

fn prints(source: &str, lines: Vec<String>) {
    let stdout: String = lines.iter().map(|l| format!("{l}\n")).collect();
    assert_eq!(
        run(source),
        Outcome {
            stdout: stdout.into_bytes(),
            status: 0
        },
        "for {source}"
    );
}

/// The messages of the errors a program is refused with, or none if it
/// compiles.
fn refused(source: &str) -> Vec<String> {
    match check(source.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

fn a_loop_over_a_range_sums_and_an_open_ended_loop_counts_until_it_breaks() {
    let sum = "use std.bits (u64)\nuse std.console (console, print)\nuse std.int (wrapping_add)\n\nfn sum_below(n: u64) -> u64 {\n  mut total: u64 = 0\n  loop i in 0..n { total = wrapping_add(total, i) }\n  total\n}\n\nfn main() <console, alloc> {\n  print(\"{sum_below(10)}\")\n}\n";
    prints(sum, vec!["45".into()]);
    let count = "use std.bits (u64)\nuse std.console (console, print)\nuse std.int (wrapping_add, wrapping_sub)\n\nfn takes(from: u64, step: u64) -> u64 <diverge> {\n  mut left: u64 = from\n  mut times: u64 = 0\n  loop {\n    if left < step { break }\n    left = wrapping_sub(left, step)\n    times = wrapping_add(times, 1)\n  }\n  times\n}\n\nfn main() <console, alloc, diverge> {\n  print(\"{takes(10, 3)}\")\n}\n";
    prints(count, vec!["3".into()]);
}

#[derive(Debug)]
struct Span {
    ty: Int,
    a: i128,
    b: i128,
}

/// A pair of numbers of one type, the first not above the second, a few
/// apart, away from the limits of the type or at them, or any two, when they
/// are not far apart.
fn span(g: &mut Gen) -> Span {
    let ty = *g.pick(INTS);
    let length = g.below(10) as i128;
    let (a, b) = match g.below(5) {
        0 => {
            let a = value(g, ty);
            (a, (a + length).min(ty.max()))
        }
        1 => {
            let a = value(g, ty);
            (a, a)
        }
        2 => (ty.max() - length, ty.max()),
        3 => (ty.min(), ty.min() + length),
        _ => {
            let (a, b) = (value(g, ty), value(g, ty));
            (a.min(b), a.max(b))
        }
    };
    // A range of more numbers than a test can run is cut short.
    let b = if b - a > 20 {
        (a + length).min(ty.max())
    } else {
        b
    };
    Span { ty, a, b }
}

fn show(ty: Int, a: i128, b: i128) -> String {
    with_header(format!(
        "fn show(a: {t}, b: {t}) <console, alloc>\n  requires a <= b\n{{\n  loop i in a..b {{ print(\"{{i}}\") }}\n}}\n\nfn main() <console, alloc> {{\n  show({a}, {b})\n}}\n",
        t = ty.name
    ))
}

/// For every pair of whole numbers of one type, the loop runs for each
/// number from `a` up to but not including `b`, in order, and not at all
/// when `a == b`.
fn a_loop_over_a_range_runs_once_for_each_number_from_a_up_to_b_in_order() {
    generate::check(41, 120, span, |s| {
        let lines = (s.a..s.b).map(|n| n.to_string()).collect();
        prints(&show(s.ty, s.a, s.b), lines);
    });
}

/// How a program says that `a <= b` before `loop i in a..b`.
#[derive(Clone, Copy, Debug)]
enum Said {
    Nothing,
    Requires,
    If,
    /// The other way round, which proves nothing of `a <= b`.
    Backward,
}

/// For every type of whole number, and whatever is written to prove
/// `a <= b`, `loop i in a..b` compiles exactly when `a <= b` is proven where
/// it is written, and where it is refused the error names `a <= b`.
fn a_loop_over_a_range_compiles_exactly_when_arith_proves_that_it_is_ordered() {
    generate::check(
        43,
        40,
        |g| {
            let ty = *g.pick(INTS);
            let said = *g.pick(&[Said::Nothing, Said::Requires, Said::If, Said::Backward]);
            (ty, said)
        },
        |(ty, said)| {
            let (requires, open, close) = match said {
                Said::Nothing => ("", "", ""),
                Said::Requires => ("\n  requires a <= b", "", ""),
                Said::If => ("", "  if a <= b {\n", "  }\n"),
                Said::Backward => ("\n  requires b <= a", "", ""),
            };
            let source = with_header(format!(
                "fn show(a: {t}, b: {t}) <console, alloc>{requires}\n{{\n{open}  loop i in a..b {{ print(\"{{i}}\") }}\n{close}}}\n\nfn main() <console, alloc> {{\n  show(1, 2)\n}}\n",
                t = ty.name
            ));
            let errors = refused(&source);
            match said {
                Said::Requires | Said::If => {
                    assert_eq!(errors, Vec::<String>::new(), "for {source}")
                }
                Said::Nothing | Said::Backward => {
                    assert!(
                        errors.iter().any(|e| e.contains("a <= b")),
                        "{errors:?} does not name `a <= b` for {source}"
                    );
                }
            }
        },
    );
}

/// `0..n` and `0..xs.size` are ordered with nothing written, and two numbers
/// written out are ordered exactly when the first is not above the second.
fn a_loop_over_a_range_from_zero_or_over_two_numbers_written_out_needs_nothing_written() {
    let from_zero = with_header(
        "fn each(n: Nat, xs: List[Byte]) <console, alloc> {\n  loop i in 0..n { print(\"{i}\") }\n  loop j in 0..xs.size { print(\"{j}\") }\n}\n\nfn main() <console, alloc> {\n  each(2, [1, 2])\n}\n"
            .to_string(),
    );
    assert_eq!(refused(&from_zero), Vec::<String>::new());
    generate::check(
        44,
        40,
        |g| (g.below(12), g.below(12)),
        |(a, b)| {
            let source = with_header(format!(
                "fn main() <console, alloc> {{\n  loop i in {a}..{b} {{ print(\"{{i}}\") }}\n}}\n"
            ));
            let errors = refused(&source);
            if a <= b {
                assert_eq!(errors, Vec::<String>::new(), "for {source}");
            } else {
                assert!(
                    errors.iter().any(|e| e.contains(&format!("{a} <= {b}"))),
                    "{errors:?} does not name `{a} <= {b}` for {source}"
                );
            }
        },
    );
}

fn a_loop_over_the_numbers_of_a_type_that_has_eight_bits_runs_each_once_and_ends() {
    for ty in INTS.iter().filter(|t| t.bits == 8) {
        let (a, b) = (ty.min(), ty.max());
        let lines: Vec<String> = (a..b).map(|n| n.to_string()).collect();
        assert_eq!(lines.len(), 255);
        prints(&show(*ty, a, b), lines);
    }
}

#[derive(Debug)]
struct Reach {
    ty: Int,
    lo: i128,
    hi: i128,
    by: i128,
    up: bool,
}

/// A range of a few numbers of a type, at its limits or between, and a small
/// number to add to the counter, or to take from it.
fn reach(g: &mut Gen) -> Reach {
    let ty = *g.pick(INTS);
    let mut lo = value(g, ty).min(ty.max() - 1);
    if g.one_in(2) {
        lo = ty.max() - g.below(4) as i128 - 1;
    }
    let hi = (lo + 1 + g.below(4) as i128).min(ty.max());
    Reach {
        ty,
        lo,
        hi,
        by: g.below(4) as i128,
        up: g.one_in(2),
    }
}

/// Inside `loop i in lo..hi`, `i + c` given to a binding of the type compiles
/// exactly when `hi - 1 + c` is a number of the type, and `i - c` exactly when
/// `lo - c` is, with no `if`.
fn inside_a_loop_over_a_range_arith_knows_the_counter_is_inside_the_range() {
    generate::check(43, 70, reach, |r| {
        let operation = if r.up {
            format!("i + {}", r.by)
        } else {
            format!("i - {}", r.by)
        };
        let source = with_header(format!(
            "fn main() <console, alloc> {{\n  lo: {t} = {lo}\n  hi: {t} = {hi}\n  loop i in lo..hi {{\n    x: {t} = {operation}\n    print(\"{{x}}\")\n  }}\n}}\n",
            t = r.ty.name,
            lo = r.lo,
            hi = r.hi,
        ));
        let fits = if r.up {
            r.hi - 1 + r.by <= r.ty.max()
        } else {
            r.lo - r.by >= r.ty.min()
        };
        let errors = refused(&source);
        assert_eq!(errors.is_empty(), fits, "{errors:?} for {source}");
        if fits {
            let counted = (r.lo..r.hi).map(|i| if r.up { i + r.by } else { i - r.by });
            prints(&source, counted.map(|n| n.to_string()).collect());
        } else {
            assert!(
                errors.iter().any(|e| e.contains(&operation)),
                "{errors:?} does not state the goal about `{operation}`"
            );
        }
    });
}

/// Rounds of an outer loop over a range, and rounds of an inner open-ended
/// loop that breaks after a number of its own.
fn a_break_ends_the_nearest_loop_around_it_and_no_other() {
    generate::check(
        47,
        40,
        |g| (g.below(6) as u32, g.below(6) as u32),
        |&(n, m)| {
            let source = with_header(format!(
                "fn rounds(n: u32, m: u32) -> u32 <diverge> {{\n  mut total: u32 = 0\n  loop i in 0..n {{\n    mut done: u32 = 0\n    loop {{\n      if done >= m {{ break }}\n      done = wrapping_add(done, 1)\n      total = wrapping_add(total, 1)\n    }}\n  }}\n  total\n}}\n\nfn main() <console, alloc, diverge> {{\n  print(\"{{rounds({n}, {m})}}\")\n}}\n"
            ));
            prints(&source, vec![(n * m).to_string()]);
        },
    );
    // A `break` inside a loop over a range ends it early, whatever else the
    // round has done.
    for stop in 0..5 {
        let source = with_header(format!(
            "fn until(stop: Int) -> Int {{\n  mut seen: Int = 0\n  loop i in 0..10 {{\n    if i == stop {{ break }}\n    seen = wrapping_add(seen, 1)\n  }}\n  seen\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{until({stop})}}\")\n}}\n"
        ));
        prints(&source, vec![stop.to_string()]);
    }
}

fn a_break_with_no_loop_to_end_is_an_error() {
    let outside = "use std.console (console)\n\nfn stop() {\n  break\n}\n\nfn main() <console, alloc> {\n  stop()\n}\n";
    let in_lambda = "use std.console (console)\n\nfn twice(body: fn()) {\n  body()\n  body()\n}\n\nfn main() <console, alloc> {\n  loop i in 0..3 {\n    twice({ break })\n  }\n}\n";
    for source in [outside, in_lambda] {
        let errors = refused(source);
        assert!(
            errors.iter().any(|e| e.contains("`break`")),
            "{errors:?} does not name `break` for {source}"
        );
    }
    let fine = "use std.console (console, print)\n\nfn main() <console, alloc> {\n  loop i in 0..3 {\n    if i == 1 { break }\n    print(\"{i}\")\n  }\n}\n";
    assert_eq!(refused(fine), Vec::<String>::new());
}

fn an_open_ended_loop_makes_its_function_and_every_caller_carry_diverge() {
    let program = |first: &str, second: &str, main: &str| {
        with_header(format!(
            "fn once() -> Byte{first} {{\n  loop {{ break }}\n  1\n}}\n\nfn twice() -> Byte{second} {{\n  once()\n}}\n\nfn main() <console, alloc{main}> {{\n  print(\"{{twice()}}\")\n}}\n"
        ))
    };
    let all = " <diverge>";
    let names = |source: &str| refused(source).iter().any(|e| e.contains("`diverge`"));
    assert!(!names(&program(all, all, ", diverge")));
    assert!(names(&program("", all, ", diverge")));
    assert!(names(&program(all, "", ", diverge")));
    assert!(names(&program(all, all, "")));
    // A loop over a range adds no effect, and stays pure.
    let pure = "use std.console (console, print)\nuse std.int (wrapping_add)\n\nfn total(n: Byte) -> Byte {\n  mut sum: Byte = 0\n  loop i in 0..n { sum = wrapping_add(sum, i) }\n  sum\n}\n\nfn main() <console, alloc> {\n  print(\"{total(4)}\")\n}\n";
    prints(pure, vec!["6".into()]);
}

/// Inside one round of a loop, a `mut` the loop assigns has what that round
/// last gave it, and nothing is known of what it held in an earlier round or
/// after the loop.
fn a_var_assigned_in_a_loop_is_known_to_arith_in_the_round_that_gave_it_and_only_there() {
    for ty in INTS {
        let t = ty.name;
        let goal = format!("x + 1 <= {}", ty.max());
        let inside = with_header(format!(
            "fn main() <console, alloc> {{\n  mut x: {t} = 1\n  loop i in 0..2 {{\n    x = 1\n    y: {t} = x + 1\n    print(\"{{y}}\")\n  }}\n}}\n"
        ));
        assert_eq!(refused(&inside), Vec::<String>::new(), "for {inside}");
        let after = with_header(format!(
            "fn main() <console, alloc> {{\n  mut x: {t} = 1\n  loop i in 0..2 {{ x = 1 }}\n  y: {t} = x + 1\n  print(\"{{y}}\")\n}}\n"
        ));
        let earlier = with_header(format!(
            "fn main() <console, alloc> {{\n  mut x: {t} = 1\n  loop i in 0..2 {{\n    y: {t} = x + 1\n    print(\"{{y}}\")\n    x = 1\n  }}\n}}\n"
        ));
        for source in [after, earlier] {
            let errors = refused(&source);
            assert!(
                errors.iter().any(|e| e.contains(&goal)),
                "{errors:?} does not state `{goal}` for {source}"
            );
        }
    }
}

/// The ends of a range are values the loop holds from when it starts. Where
/// an end reads a `mut` that the loop assigns, in its block, a lambda, a
/// nested loop, or one arm of an `if`, before the use or after it, no fact
/// about the end is used of the `mut` in the block, and the goal that fails is
/// the one about the end.
fn the_ends_of_a_range_are_values_from_when_the_loop_starts_and_nothing_ties_them_to_an_assigned_var()
 {
    let wrap = |assign: &str| {
        [
            ("direct", assign.to_string()),
            ("lambda", format!("run({{ {assign} }})")),
            ("nested", format!("loop j in 0..2 {{ {assign} }}")),
            ("arm", format!("if i == 7 {{ {assign} }}")),
        ]
    };
    let list = |before: &str, after: &str| {
        with_header(format!(
            "fn run(f: fn()) {{ f() }}\n\nfn main() <console, alloc> {{\n  mut xs: List[Byte] = [1, 2, 3]\n  loop i in 0..xs.size {{\n    {before}\n    print(\"{{xs[i]}}\")\n    {after}\n  }}\n}}\n"
        ))
    };
    let number = |before: &str, after: &str| {
        with_header(format!(
            "fn run(f: fn()) {{ f() }}\n\nfn f(n: Byte) -> Byte {{\n  mut m: Byte = n\n  mut s: Byte = 0\n  loop i in 0..m {{\n    {before}\n    s = m - i - 1\n    {after}\n  }}\n  s\n}}\n\nfn main() <console, alloc> {{ print(\"{{f(3)}}\") }}\n"
        ))
    };
    for ((name, list_assign), (_, number_assign)) in wrap("xs = []").into_iter().zip(wrap("m = 0"))
    {
        for (source, goal) in [
            (list("", &list_assign), "i < xs.size"),
            (list(&list_assign, ""), "i < xs.size"),
            (number("", &number_assign), "m - i"),
            (number(&number_assign, ""), "m - i"),
        ] {
            let errors = refused(&source);
            assert!(
                errors.iter().any(|e| e.contains(goal)),
                "{name}: {errors:?} does not state `{goal}` for {source}"
            );
        }
    }
    // Where the loop assigns neither, the end holds.
    assert_eq!(refused(&list("", "")), Vec::<String>::new());
}

/// After `if left < 3 { break }`, `left - 3` compiles, in an open-ended loop
/// with or without `decreases` and in a loop over a range, for every type.
fn a_break_in_an_if_gives_arith_the_condition_that_is_false_in_the_rest_of_the_round() {
    for ty in INTS {
        let t = ty.name;
        let round = "    if left < 3 { break }\n    left = left - 3\n";
        let plain = with_header(format!(
            "fn f(n: {t}) -> {t} <diverge> {{\n  mut left: {t} = n\n  loop {{\n{round}  }}\n  left\n}}\n\nfn main() <console, alloc, diverge> {{\n  print(\"{{f(7)}}\")\n}}\n"
        ));
        let ranged = with_header(format!(
            "fn f(n: {t}) -> {t} {{\n  mut left: {t} = n\n  loop i in 0..5 {{\n{round}  }}\n  left\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{f(7)}}\")\n}}\n"
        ));
        let mut sources = vec![plain, ranged];
        if !ty.signed {
            sources.push(with_header(format!(
                "fn f(n: {t}) -> {t} {{\n  mut left: {t} = n\n  loop decreases left {{\n{round}  }}\n  left\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{f(7)}}\")\n}}\n"
            )));
        }
        for source in sources {
            assert_eq!(refused(&source), Vec::<String>::new(), "for {source}");
        }
    }
    // Without the `if`, nothing says `left` is at least 3.
    let bare = "use std.console (console, print)\n\nfn f(n: Byte) -> Byte <diverge> {\n  mut left: Byte = n\n  loop {\n    left = left - 3\n  }\n  left\n}\n\nfn main() <console, alloc, diverge> {\n  print(\"{f(7)}\")\n}\n";
    assert!(refused(bare).iter().any(|e| e.contains("left - 3")));
}

fn count_program(with: &str) -> String {
    with_header(format!(
        "fn count() -> u64{effects} {{\n  mut left: u64 = 10\n  mut times: u64 = 0\n  loop{with} {{\n    if left < 3 {{ break }}\n    left = left - 3\n    times = wrapping_add(times, 1)\n  }}\n  times\n}}\n\nfn main() <console, alloc{more}> {{\n  print(\"{{count()}}\")\n}}\n",
        effects = if with.is_empty() { " <diverge>" } else { "" },
        more = if with.is_empty() { ", diverge" } else { "" },
    ))
}

/// The loop that counts how many threes fit in ten.
fn a_loop_that_decreases_a_measure_ends_without_diverge() {
    prints(&count_program(" decreases left"), vec!["3".into()]);
    // Without `decreases`, the function needs `diverge`.
    let without = count_program("")
        .replace(" <diverge>", "")
        .replace(", diverge", "");
    assert!(
        refused(&without).iter().any(|e| e.contains("`diverge`")),
        "for {without}"
    );
    prints(&count_program(""), vec!["3".into()]);
    // A round that takes nothing off the measure is refused, and the error
    // states what could not be proven of it.
    let stuck = count_program(" decreases left").replace("left - 3", "left - 0");
    let errors = refused(&stuck);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("`left` is smaller than when the round began")),
        "{errors:?} for {stuck}"
    );
}

/// What a round of a loop with a measure does to a counter that starts at
/// `left`: `if left < g { break }`, then `left = left - k`, written in one of
/// two ways.
#[derive(Debug)]
struct Round {
    ty: Int,
    guard: i128,
    step: i128,
    /// Whether the round is an `if` with an `else` that breaks.
    with_else: bool,
}

fn round(g: &mut Gen) -> Round {
    Round {
        ty: *g.pick(INTS),
        guard: g.below(4) as i128,
        step: g.below(4) as i128,
        with_else: g.one_in(2),
    }
}

/// For every `loop decreases e`, the program compiles exactly when each place
/// the loop goes round again has `e` smaller than the round began with and
/// not below zero.
fn a_loop_with_decreases_compiles_exactly_when_the_measure_gets_smaller_and_stays_at_zero_or_above(part: u64) {
    generate::check_part(53, 160, part, 4, round, |r| {
        let (t, guard, step) = (r.ty.name, r.guard, r.step);
        let rest = if r.with_else {
            format!(
                "    if left >= {guard} {{\n      left = left - {step}\n    }} else {{\n      break\n    }}\n"
            )
        } else {
            format!("    if left < {guard} {{ break }}\n    left = left - {step}\n")
        };
        let source = with_header(format!(
            "fn f(n: {t}) -> {t} {{\n  mut left: {t} = n\n  loop decreases left {{\n{rest}  }}\n  left\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{f(5)}}\")\n}}\n"
        ));
        let errors = refused(&source);
        let fits = step <= guard;
        let smaller = step >= 1;
        assert_eq!(
            errors.is_empty(),
            fits && smaller,
            "{errors:?} for {source}"
        );
        let named = if !smaller {
            "`left` is smaller than when the round began".to_string()
        } else if !r.ty.signed {
            format!("left - {step}")
        } else {
            "`left` is not below zero where the round ends".to_string()
        };
        if !errors.is_empty() {
            assert!(
                errors.iter().any(|e| e.contains(&named)),
                "{errors:?} does not mention {named} for {source}"
            );
        }
    });
}

/// A round that always ends in `break` has no place where the loop goes
/// round again, so it needs no smaller measure.
fn a_round_that_always_ends_in_break_has_no_place_to_go_round_again() {
    for ty in INTS.iter().filter(|t| !t.signed) {
        let t = ty.name;
        for round in [
            "left = wrapping_add(left, 1)\n    break",
            "if left == 0 { break } else { break }",
        ] {
            let source = with_header(format!(
                "fn f(n: {t}) -> {t} {{\n  mut left: {t} = n\n  loop decreases left {{\n    {round}\n  }}\n  left\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{f(5)}}\")\n}}\n"
            ));
            assert_eq!(refused(&source), Vec::<String>::new(), "for {source}");
        }
    }
}

/// A counter of an unsigned type that starts at `start`, and has `step`
/// taken off each round while it is at least `step`.
#[derive(Debug)]
struct Countdown {
    ty: Int,
    start: i128,
    step: i128,
}

fn countdown(g: &mut Gen) -> Countdown {
    let ty = *g.pick(
        &INTS
            .iter()
            .copied()
            .filter(|t| !t.signed)
            .collect::<Vec<_>>(),
    );
    let max = ty.max();
    let (start, step) = match g.below(3) {
        // At the limit, in a few steps.
        0 => (max, max / (1 + g.below(6) as i128)),
        // A few steps, with something left over.
        1 => {
            let step = 1 + g.below(3) as i128;
            (
                g.below(7) as i128 * step + g.below(step as usize) as i128,
                step,
            )
        }
        // Not enough for one step, or nothing.
        _ => (g.below(3) as i128, max),
    };
    Countdown { ty, start, step }
}

/// For every program with a `loop decreases` that the compiler accepts, run
/// from the limits of its type, the loop ends, after as many rounds as the
/// steps that fit.
fn every_loop_with_decreases_that_compiles_ends() {
    generate::check(59, 60, countdown, |c| {
        let (t, start, step) = (c.ty.name, c.start, c.step);
        let source = with_header(format!(
            "fn rounds(n: {t}) -> u64 {{\n  mut left: {t} = n\n  mut times: u64 = 0\n  loop decreases left {{\n    if left < {step} {{ break }}\n    left = left - {step}\n    times = wrapping_add(times, 1)\n  }}\n  times\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{rounds({start})}}\")\n}}\n"
        ));
        prints(&source, vec![(start / step).to_string()]);
    });
}

/// The measure is never computed: the program is that of the same loop
/// without `decreases`.
fn a_measure_is_never_computed_when_the_program_runs() {
    for ty in INTS.iter().filter(|t| !t.signed) {
        let t = ty.name;
        let program = |head: &str, effects: &str| {
            with_header(format!(
                "fn f(n: {t}) -> {t}{effects} {{\n  mut left: {t} = n\n  loop{head} {{\n    if left < 3 {{ break }}\n    left = left - 3\n  }}\n  left\n}}\n\nfn main() <console, alloc{effects2}> {{\n  print(\"{{f(10)}}\")\n}}\n",
                effects2 = if effects.is_empty() { "" } else { ", diverge" },
            ))
        };
        let with = lower(program(" decreases left", "").as_bytes()).expect("compiles");
        let without = lower(program("", " <diverge>").as_bytes()).expect("compiles");
        assert_eq!(with, without, "for {t}");
    }
}

/// For every program with a loop over a range, what it runs each time round
/// is the counter and one comparison: one addition, one comparison, no call,
/// and nothing asked of the system for memory.
fn a_loop_over_a_range_is_one_counter_and_one_comparison_each_time_round() {
    for ty in INTS {
        let source = with_header(format!(
            "fn main() <console> {{\n  a: {t} = {a}\n  b: {t} = {b}\n  loop i in a..b {{ print(\"x\") }}\n}}\n",
            t = ty.name,
            a = ty.min(),
            b = ty.max()
        ));
        let program = scalar::passes(&lower(source.as_bytes()).expect("compiles"));
        let (mut compares, mut adds, mut calls, mut allocations) = (0, 0, 0, 0);
        for f in &program.functions {
            for block in &f.blocks {
                for instruction in &block.instructions {
                    match &instruction.op {
                        Op::Compare { .. } => compares += 1,
                        Op::Binary { .. } => adds += 1,
                        Op::Call { .. } => calls += 1,
                        Op::System {
                            call: System::Allocate,
                            ..
                        } => allocations += 1,
                        _ => {}
                    }
                }
            }
        }
        assert_eq!(
            (compares, adds, calls, allocations),
            (1, 1, 0, 0),
            "for {source}"
        );
        // The loop is a cycle of blocks: some block jumps back to a block
        // that comes before it.
        let loops = (program
            .functions
            .iter()
            .flat_map(|f| f.blocks.iter().enumerate()))
        .any(|(at, block)| block.end.successors().any(|to| to <= at));
        assert!(loops, "no loop in {source}");
    }
}

/// A range of two literals is one number, whose type is decided by how the
/// counter is used, as for a literal bound to a name, and is `Int` when
/// nothing decides.
fn two_literal_ends_of_a_range_take_the_type_the_counter_is_used_as() {
    for ty in INTS {
        let (t, max) = (ty.name, ty.max());
        let source = |from: i128, by: i128| {
            with_header(format!(
                "fn f() -> {t} {{\n  mut s: {t} = 0\n  loop i in {from}..{max} {{ s = i + {by} }}\n  s\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{f()}}\")\n}}\n"
            ))
        };
        prints(&source(max - 3, 1), vec![max.to_string()]);
        let too_far = source(max - 3, 2);
        let errors = refused(&too_far);
        assert!(
            errors.iter().any(|e| e.contains("i + 2")),
            "{errors:?} does not state the goal about `i + 2` for {too_far}"
        );
    }
    // Nothing decides, so the numbers are `Int`.
    let nothing = "use std.console (console, print)\n\nfn main() <console, alloc> {\n  loop i in 0..3 { print(\"{i}\") }\n}\n";
    prints(nothing, vec!["0".into(), "1".into(), "2".into()]);
}

/// `count_to` and `steps` of `open-loop.md`, whose measure is below zero if the
/// place is past the end, though no round that goes on begins there.
fn a_distance_to_an_end_is_proven_where_the_loop_goes_round_again_and_nowhere_before() {
    let page = "use std.bits (u64)\nuse std.console (console, print)\nuse std.int (wrapping_add)\n\n\
        fn count_to(size: u64) -> u64 {\n  mut at: u64 = 0\n  mut n: u64 = 0\n  loop decreases size - at {\n    if at >= size { break }\n    at = at + 1\n    n = wrapping_add(n, 1)\n  }\n  n\n}\n\n\
        fn skip(src: List[Byte], at: u64) -> next: u64\n  requires at < src.size\n  ensures next > at and next <= src.size\n{\n  at + 1\n}\n\n\
        fn steps(src: List[Byte]) -> u64 {\n  mut at: u64 = 0\n  mut n: u64 = 0\n  loop decreases src.size - at {\n    if at >= src.size { break }\n    at = skip(src, at)\n    n = wrapping_add(n, 1)\n  }\n  n\n}\n\n\
        fn main() <console, alloc> {\n  print(\"{count_to(3)} {steps([1, 2, 3, 4])}\")\n}\n";
    prints(page, vec!["3 4".into()]);
    // The place goes toward the end by `step`, and the loop breaks where the
    // place is at or past the end, or only past it.
    for (guard, step) in [(">=", 1), (">=", 2), (">=", 0), (">", 1)] {
        let source = with_header(format!(
            "fn f(size: u64) -> u64 {{\n  mut at: u64 = 0\n  loop decreases size - at {{\n    if at {guard} size {{ break }}\n    at = at + {step}\n  }}\n  at\n}}\n\nfn main() <console, alloc> {{\n  print(\"{{f(3)}}\")\n}}\n"
        ));
        let errors = refused(&source);
        // Past the end the measure is below zero, which is only left alone where
        // the loop breaks the moment the place reaches the end, by one step.
        assert_eq!(
            errors.is_empty(),
            guard == ">=" && step == 1,
            "{errors:?} for {source}"
        );
    }
}

/// `loop i in 0..256` with `b: Byte = i`, `bit_and(i, 255)`, or `show(i)` runs
/// 256 times and stops, and a range that goes past `Byte` is refused at the
/// narrower use rather than at the end of the range.
fn a_loop_over_0_to_256_binding_a_byte_prints_0_to_255_once_and_stops() {
    let expected: Vec<String> = (0..256).map(|n| n.to_string()).collect();
    let bind = "use std.console (console, print)\n\nfn main() <console, alloc> {\n  loop i in 0..256 {\n    b: Byte = i\n    print(\"{b}\")\n  }\n}\n";
    prints(bind, expected.clone());
    let masked = "use std.bits (bit_and)\nuse std.console (console, print)\n\nfn main() <console, alloc> {\n  loop i in 0..256 {\n    b: Byte = bit_and(i, 255)\n    print(\"{b}\")\n  }\n}\n";
    prints(masked, expected.clone());
    let passed = "use std.console (console, print)\n\nfn show(b: Byte) <console, alloc> {\n  print(\"{b}\")\n}\n\nfn main() <console, alloc> {\n  loop i in 0..256 {\n    show(i)\n  }\n}\n";
    prints(passed, expected);
    // One past `Byte`: the counter holds `0..=257`, so `b: Byte = i` is refused
    // at that binding.
    let too_wide = "use std.console (console, print)\n\nfn main() <console, alloc> {\n  loop i in 0..257 {\n    b: Byte = i\n    print(\"{b}\")\n  }\n}\n";
    let errors = check(too_wide.as_bytes()).expect_err(too_wide);
    let use_line = 1 + too_wide
        .lines()
        .position(|l| l.contains("b: Byte = i"))
        .unwrap();
    assert!(
        errors
            .iter()
            .any(|e| e.pos.line == use_line && e.message.contains("`i`")),
        "{errors:?} does not refuse `b: Byte = i` at line {use_line}"
    );
}

#[derive(Debug)]
struct EdgeRange {
    ty: Int,
    from: i128,
    to: i128,
    overflows_use: bool,
}

/// A short range whose end sits at the upper edge of a whole-number type
/// (`max + 1`, which the type does not hold) or one past it (`max + 2`, where
/// binding to the type must be refused).
fn edge_range(g: &mut Gen) -> EdgeRange {
    let ty = *g.pick(INTS);
    let overflows_use = g.one_in(4);
    let to = ty.max() + 1 + i128::from(overflows_use);
    let count = if overflows_use {
        1 + g.below(4) as i128
    } else {
        g.below(5) as i128
    };
    let from = to - count;
    EdgeRange {
        ty,
        from,
        to,
        overflows_use,
    }
}

fn a_loop_whose_end_sits_at_the_edge_of_a_whole_number_type_runs_as_many_times_as_its_values() {
    generate::check(1315, 24, edge_range, |r| {
        let t = r.ty.name;
        let expected = r.to - r.from;
        let limit = expected + 2;
        let bind_line = format!("    x: {t} = i");
        let source = with_header(format!(
            "fn main() <console, alloc> {{\n  mut count: Nat = 0\n  mut last: {t} = 0\n  loop i in {from}..{to} {{\n{bind_line}\n    last = x\n    count = wrapping_add(count, 1)\n    if count == {limit} {{ break }}\n  }}\n  print(\"{{count}} {{last}}\")\n}}\n",
            from = r.from,
            to = r.to,
        ));
        if r.overflows_use {
            let errors = check(source.as_bytes()).expect_err(&source);
            let use_line = 1 + source.lines().position(|l| l == bind_line).unwrap();
            assert!(
                errors
                    .iter()
                    .any(|e| e.pos.line == use_line && e.message.contains("`i`")),
                "{errors:?} does not refuse `{bind_line}` at line {use_line} for {source}"
            );
        } else {
            let last = if expected == 0 { 0 } else { r.to - 1 };
            prints(&source, vec![format!("{expected} {last}")]);
        }
    });
}

fn a_loop_whose_end_sits_at_the_edge_of_each_whole_number_type_counts_right_on_every_target() {
    let counts = generate::sample(1315, 0, |g: &mut Gen| {
        INTS.iter().map(|_| 1 + g.below(4) as i128).collect::<Vec<_>>()
    });
    let mut body = String::new();
    let mut expected = String::new();
    for (k, (ty, count)) in INTS.iter().zip(counts).enumerate() {
        let t = ty.name;
        let to = ty.max() + 1;
        let from = to - count;
        let limit = count + 2;
        body += &format!(
            "  mut n{k}: Nat = 0\n  mut last{k}: {t} = 0\n  loop i in {from}..{to} {{\n    x: {t} = i\n    last{k} = x\n    n{k} = wrapping_add(n{k}, 1)\n    if n{k} == {limit} {{ break }}\n  }}\n  print(\"{{n{k}}} {{last{k}}}\")\n"
        );
        expected += &format!("{count} {}\n", to - 1);
    }
    let source = with_header(format!("fn main() <console, alloc> {{\n{body}}}\n"));
    let said = Outcome {
        stdout: expected.into_bytes(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &said);
    }
}

fn a_discarded_loop_binder_works_in_nested_and_sequential_loops() {
    generate::check(
        1384,
        16,
        |g: &mut Gen| {
            (
                g.below(5),
                g.below(5),
                g.below(5),
                g.below(5),
                g.one_in(4),
            )
        },
        |&(a, b, c, d, read_underscore)| {
            let extra = if read_underscore {
                "      x = _\n      _ = x\n"
            } else {
                ""
            };
            let source = with_header(format!(
                "fn main() <console, alloc> {{\n  mut total: Nat = 0\n  loop _ in 0..{a} {{\n    loop _ in 0..{b} {{\n{extra}      total = wrapping_add(total, 1)\n    }}\n  }}\n  loop _ in 0..{c} {{\n    total = wrapping_add(total, 1)\n  }}\n  loop _ in 0..{d} {{\n    total = wrapping_add(total, 1)\n  }}\n  print(\"{{total}}\")\n}}\n"
            ));
            if read_underscore {
                let errors = refused(&source);
                assert!(
                    !errors.is_empty() && errors.iter().any(|m| m.contains("`_`")),
                    "expected reading `_` to be refused, got {errors:?}\n{source}"
                );
            } else {
                let expected = a * b + c + d;
                prints(&source, vec![expected.to_string()]);
            }
        },
    );
}

fn a_discarded_loop_binder_works_over_values_take_lists_invariants_and_outer_discards() {
    // Enclosing `_ = ...`, `fn f(_: Nat)`, nested & sequential `loop _ in ...`
    // over ranges, lists, and `take` lists with heap-owning elements, plus an
    // invariant on a discarded-counter range loop.
    let valid = with_header(
        "fn helper(_: Nat) -> Nat <alloc> {\n  _ = 1\n  mut count: Nat = 0\n  mut a: Nat = 0\n  mut b: Nat = 0\n  loop _ in 0..3 invariant a == b {\n    if a < 10 {\n      a = a + 1\n      b = b + 1\n    }\n    loop _ in 0..4 {\n      count = wrapping_add(count, 1)\n    }\n  }\n  _ = a - b\n  loop _ in 0..2 {\n    count = wrapping_add(count, 1)\n  }\n  xs: List[u64] = [1, 2]\n  ys: List[u64] = [3, 4, 5]\n  loop _ in xs {\n    loop _ in ys {\n      count = wrapping_add(count, 1)\n    }\n  }\n  outer: List[List[u64]] = [[1], [2]]\n  loop _ in take outer {\n    inner: List[List[u64]] = [[3], [4], [5]]\n    loop _ in take inner {\n      count = wrapping_add(count, 1)\n    }\n  }\n  count\n}\n\nfn main() <console, alloc> {\n  print(\"{helper(0)}\")\n}\n"
            .to_string(),
    );
    // 3*4 + 2 + 2*3 + 2*3 = 12 + 2 + 6 + 6 = 26
    prints(&valid, vec!["26".to_string()]);

    // Reading `_` inside a `loop _ in xs` is still refused.
    let read_over = with_header(
        "fn main() <console, alloc> {\n  xs: List[u64] = [1, 2]\n  loop _ in xs {\n    x = _\n    _ = x\n  }\n}\n"
            .to_string(),
    );
    let errors = refused(&read_over);
    assert!(
        !errors.is_empty() && errors.iter().any(|m| m.contains("`_`")),
        "{errors:?}\n{read_over}"
    );

    // `loop _ in take ts` still refuses dropping an element without `Discard`.
    let undiscardable = with_header(
        "struct Ticket {\n  id: Nat\n}\n\nwithout Copy for Ticket\nwithout Discard for Ticket\n\nfn drop_all(ts: take List[Ticket]) {\n  loop _ in take ts { }\n}\n\nfn main() <alloc> {\n  drop_all([Ticket(id: 1)])\n}\n"
            .to_string(),
    );
    let errors = refused(&undiscardable);
    assert!(
        !errors.is_empty() && errors.iter().any(|m| m.contains("Ticket")),
        "{errors:?}\n{undiscardable}"
    );

    // An invalid invariant on `loop _ in 0..3` is still refused.
    let bad_invariant = with_header(
        "fn main() {\n  mut acc: Nat = 0\n  loop _ in 0..3 invariant acc == 0 {\n    acc = wrapping_add(acc, 1)\n  }\n}\n"
            .to_string(),
    );
    let errors = refused(&bad_invariant);
    assert!(
        !errors.is_empty() && errors.iter().any(|m| m.contains("invariant")),
        "{errors:?}\n{bad_invariant}"
    );
}

fn nested_discarded_take_loops_drop_each_element_without_leaking_memory() {
    let make = |rounds: usize| {
        format!(
            "use std.bits (u64)\nuse std.console (console, print)\nuse std.int (wrapping_add, wrapping_mul)\nuse std.list (push)\nuse std.task (Task, join, spawn, task, test_scheduler)\n\nfn build(n: u64) -> List[u64] <alloc> {{\n  mut acc: List[u64] = []\n  loop i in 0..n {{ push(mut acc, i) }}\n  acc\n}}\n\nfn run_rounds(n: u64) -> u64 <task, alloc> {{\n  mut done: u64 = 0\n  loop r in 0..n {{\n    mut outer: List[Task[u64]] = []\n    loop _ in 0..2 {{ push(mut outer, spawn {{ build(1024).size }}) }}\n    loop _ in take outer {{\n      mut inner: List[Task[u64]] = []\n      loop _ in 0..2 {{ push(mut inner, spawn {{ r }}) }}\n      loop _ in take inner {{\n        done = wrapping_add(done, 1)\n        break\n      }}\n    }}\n    // Give detached children a chance to finish and return their stacks.\n    j = spawn {{ wrapping_add(r, 1) }}\n    done = wrapping_add(done, wrapping_mul(join(take j), 0))\n  }}\n  done\n}}\n\nfn main() <console, alloc, diverge> {{\n  with test_scheduler(1)\n  a = spawn {{ run_rounds({rounds}) }}\n  print(\"{{join(take a)}}\")\n}}\n"
        )
    };
    let allocated = |source: &str| -> (String, usize) {
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
        assert_eq!(scalar::check(&program), Ok(()));
        let (outcome, requests) = scalar::run_counting(&scalar::passes(&program), usize::MAX);
        assert_eq!(outcome.status, 0);
        (
            String::from_utf8(outcome.stdout).expect("utf8"),
            requests.iter().sum(),
        )
    };
    let (few_out, few_bytes) = allocated(&make(2));
    let (many_out, many_bytes) = allocated(&make(12));
    assert_eq!((few_out, many_out), ("4\n".to_string(), "24\n".to_string()));
    assert_eq!(
        many_bytes, few_bytes,
        "extra bytes allocated for 10 extra rounds (few={few_bytes}, many={many_bytes})"
    );
}

fn a_discarded_range_loop_does_not_attach_range_bounds_to_an_outer_binding() {
    // `k` is the last outer binding in `body.names` before `loop _ in 0..xs.size`.
    // The discarded loop must not attach `0 <= k < xs.size` to `k`.
    let source =
        "fn bad(xs: List[Byte], k: Nat) {\n  loop _ in 0..xs.size {\n    _ = xs[k]\n  }\n}\n\nfn main() <alloc> {\n  bad([1, 2, 3], 100)\n}\n";
    let errors = refused(source);
    assert!(
        !errors.is_empty() && errors.iter().any(|m| m.contains("k < xs.size")),
        "expected indexing with unproven outer `k` to be refused, got {errors:?}\n{source}"
    );
}


