//! A call of a function no larger than the bound is replaced by the function,
//! wherever it is called from and however often, and a call of a larger one
//! is not, and the program prints what it printed without the pass.
//!
//! The functions are made larger one statement at a time, so the tests say
//! nothing of what the bound is: they find where it lies from the sizes the
//! lowering gives.

use smith::scalar::{self, Constant, Function, Op, Program};
use smith::lower;

use crate::Test;
use crate::cli::{folder, smith, stderr};
use crate::generate;
use crate::targets::buildable;

pub const ONCE: &[Test] = &[
    (
        "a_function_called_from_three_places_is_inlined_when_no_larger_than_the_bound_and_not_when_larger",
        a_function_called_from_three_places_is_inlined_when_no_larger_than_the_bound_and_not_when_larger,
    ),
    (
        "a_program_with_a_function_of_any_size_prints_what_it_printed_before_inlining",
        a_program_with_a_function_of_any_size_prints_what_it_printed_before_inlining,
    ),
    (
        "a_runtime_wrapper_called_from_multiple_places_is_inlined_and_keeps_its_name_in_the_map",
        a_runtime_wrapper_called_from_multiple_places_is_inlined_and_keeps_its_name_in_the_map,
    ),
];

/// The number that the function multiplies by, to find it again.
const MARK: u64 = 7_654_321;

/// A program that calls `grow` from three places in a loop, `lines` of
/// which are statements that read what it is given.
fn source(lines: usize) -> String {
    let mut s = String::from("use std.console (Console, print)\nuse std.int (wrapping_add, wrapping_mul)\n\nfn grow(a: Int) -> Int {\n");
    s.push_str(&format!("  mut r = wrapping_mul(a, {MARK})\n"));
    for _ in 0..lines {
        s.push_str("  r = wrapping_add(r, a)\n");
    }
    s.push_str("  r\n}\n\nfn main() <Console, Alloc> {\n  mut t: Int = 0\n");
    s.push_str("  loop i in 0..3 {\n    t = wrapping_add(t, grow(i))\n    t = wrapping_add(t, grow(t))\n  }\n");
    s.push_str("  print(\"{t}\")\n  print(\"{grow(5)}\")\n}\n");
    s
}

fn built(lines: usize) -> Program {
    let source = source(lines);
    lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"))
}

/// Whether a function that multiplies by the mark, but `main`, is called.
fn is_called(program: &Program) -> bool {
    let holds = |f: &Function| {
        (f.blocks.iter().flat_map(|b| &b.instructions))
            .any(|i| i.op == Op::Constant(Constant::Int(MARK)))
    };
    (program.functions.iter().flat_map(|f| &f.blocks))
        .flat_map(|b| &b.instructions)
        .any(|i| match i.op {
            Op::Call { function, .. } => function != program.main && holds(&program.functions[function]),
            _ => false,
        })
}

/// How many statements make the function as large as it can be and still be
/// inlined: one more is called. What the function calls is inlined into it
/// first, so its size is not that of the lowering.
fn most_that_fit() -> usize {
    let mut lines = 0;
    while !is_called(&scalar::inline(built(lines + 1))) {
        lines += 1;
        assert!(lines < 1000, "no function is too large to be inlined");
    }
    lines
}

fn a_function_called_from_three_places_is_inlined_when_no_larger_than_the_bound_and_not_when_larger() {
    let fits = most_that_fit();
    assert!(fits > 0, "a function with nothing in it is called");
    assert!(!is_called(&scalar::inline(built(fits))));
    // The function that is called is larger than the bound, by the size
    // that the rule counts.
    let after = scalar::inline(built(fits + 1));
    let grow = after.functions.iter().enumerate().find(|(n, f)| {
        *n != after.main
            && (f.blocks.iter().flat_map(|b| &b.instructions))
                .any(|i| i.op == Op::Constant(Constant::Int(MARK)))
    });
    assert!(scalar::size(grow.unwrap().1) > scalar::LEAF_BOUND);
}

fn a_program_with_a_function_of_any_size_prints_what_it_printed_before_inlining() {
    let fits = most_that_fit();
    generate::check(
        397,
        6,
        |g| g.below(fits * 2 + 2),
        |lines| {
            let program = built(*lines);
            let said = scalar::run(&program);
            let inlined = scalar::inline(program.clone());
            scalar::check(&inlined).unwrap();
            assert_eq!(scalar::run(&inlined), said, "for {}", source(*lines));
            assert_eq!(scalar::inline(program.clone()), inlined, "twice, for {}", source(*lines));
            assert_eq!(scalar::run(&scalar::passes(&program)), said, "for {}", source(*lines));
        },
    );
}

fn a_runtime_wrapper_called_from_multiple_places_is_inlined_and_keeps_its_name_in_the_map() {
    let src = "\
use std.console (Console, print)
use std.list (push)

fn put_byte(xs: mut List[Byte], b: 0..128) <Alloc> {
  push(mut xs, b + 1)
}

fn main() <Console, Alloc> {
  mut xs: List[Byte] = []
  loop i in 0..4 {
    put_byte(mut xs, i)
    put_byte(mut xs, i + 1)
    put_byte(mut xs, i + 2)
  }
  print(\"{xs.size}\")
}
";
    let program = lower(src.as_bytes()).unwrap();
    let before = scalar::run(&program);
    let inlined = scalar::inline(program.clone());
    scalar::check(&inlined).unwrap();
    assert_eq!(scalar::run(&inlined), before);
    // `put_byte` only calls `<push>` (whose only call is the cold `<grow>`),
    // so it is inlined into `main` at all three sites and leaves no function of its own.
    assert!(
        !inlined.functions.iter().any(|f| f.name.ends_with(".put_byte")),
        "put_byte was not inlined: {:?}",
        inlined.functions.iter().map(|f| &f.name).collect::<Vec<_>>()
    );

    // Building with `--map` has no `fn` line for `put_byte`, and `at` lines
    // still name both `put_byte` and `<push>` where their instructions live.
    let dir = folder("inline_wrapper_map");
    std::fs::write(dir.join("wrap.smith"), src).unwrap();
    for target in buildable() {
        let built = smith(&dir, &["build", "--map", "--target", target.name(), "wrap.smith"]);
        assert!(built.status.success(), "{}: {}", target.name(), stderr(&built));
        let map = std::fs::read_to_string(dir.join("wrap.map")).unwrap();
        let fn_names: Vec<&str> = map
            .lines()
            .filter_map(|l| l.strip_prefix("fn "))
            .filter_map(|l| l.split(' ').nth(3))
            .collect();
        assert!(
            !fn_names.iter().any(|n| n.ends_with(".put_byte")),
            "{}: put_byte still has fn line: {fn_names:?}",
            target.name()
        );
        let at_lines: Vec<&str> = map.lines().filter(|l| l.starts_with("at ")).collect();
        assert!(
            at_lines.iter().any(|l| l.contains(".put_byte")),
            "{}: map lost put_byte at line:\n{map}",
            target.name()
        );
        assert!(
            at_lines.iter().any(|l| l.contains("<push>")),
            "{}: map lost <push> at line:\n{map}",
            target.name()
        );
    }
}
