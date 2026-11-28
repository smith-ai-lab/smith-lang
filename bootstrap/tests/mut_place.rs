//! A call that changes a value with `mut` and gives a result takes its type
//! parameters from its arguments and from the type its place asks for its
//! result, as any call does, as `knowledge/language/inference.md` says. A
//! program whose calls leave a type to their place builds to the code of the
//! same program with the type written out.

use smith::diag::Error;
use smith::target::Target;
use smith::{check, compile, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "a_call_that_passes_mut_takes_the_type_of_its_result_from_its_place_and_builds_what_the_type_written_out_builds",
        a_call_that_passes_mut_takes_the_type_of_its_result_from_its_place_and_builds_what_the_type_written_out_builds,
    ),
    (
        "a_mistake_in_an_argument_passed_mut_is_the_one_error_of_its_line_whatever_its_place_asks",
        a_mistake_in_an_argument_passed_mut_is_the_one_error_of_its_line_whatever_its_place_asks,
    ),
];

fn errors(source: &str) -> Vec<Error> {
    match check(source.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors,
    }
}

fn output_of(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    String::from_utf8(scalar::run(&program).stdout).expect("text")
}

/// A count that each call adds one to, a trait whose function gives a type
/// that only its place names, a generic function whose type a whole number
/// written out does not settle, and one whose function type gives such a
/// number.
const HEAD: &str = "use std.console (console, print)
use std.bits (i32, u8)

struct Count {
  n: u8
}

trait Bump[C] {
  fn bump(c: mut C)
}

impl Bump[Count] {
  fn bump(c: mut Count) {
    if c.n < 200 { c.n = c.n + 1 }
  }
}

trait Drawn[T] {
  fn draw[C: Bump](c: mut C) -> T
}

impl Drawn[u8] {
  fn draw[C: Bump](c: mut C) -> u8 {
    bump(mut c)
    7
  }
}

impl Drawn[bool] {
  fn draw[C: Bump](c: mut C) -> bool {
    bump(mut c)
    true
  }
}

impl Drawn[i32] {
  fn draw[C: Bump](c: mut C) -> i32 {
    bump(mut c)
    -3
  }
}

fn first[T](c: mut Count, x: take T) -> T {
  bump(mut c)
  x
}

fn over[T](c: mut Count, f: fn(u8) -> T) -> T {
  bump(mut c)
  n = c.n
  f(n)
}

";

/// The type a call gives, which only its place names.
const ELEMENTS: [&str; 3] = ["u8", "bool", "i32"];

/// How a call reaches the generic function: a function, a trait's
/// function, or a function given a function type.
#[derive(Clone, Copy, Debug)]
enum Through {
    Function,
    Trait,
    FunctionType,
}

#[derive(Clone, Debug)]
struct Step {
    through: Through,
    element: &'static str,
    /// Whether what the call gives is assigned to a `mut` rather than bound.
    assigned: bool,
}

fn steps(g: &mut Gen) -> Vec<Step> {
    (0..1 + g.below(4))
        .map(|_| {
            let through = *g.pick(&[Through::Function, Through::Trait, Through::FunctionType]);
            // Only a whole number written out takes its type from where it is.
            let element = match through {
                Through::Trait => *g.pick(&ELEMENTS),
                _ => *g.pick(&ELEMENTS[..1].iter().chain(&ELEMENTS[2..]).copied().collect::<Vec<_>>()),
            };
            Step {
                through,
                element,
                assigned: g.below(2) == 0,
            }
        })
        .collect()
}

/// The program, with each call's type left to its place, or written out: the
/// trait named with the type, and the number bound with the type.
fn program(steps: &[Step], written: bool) -> String {
    let mut body = String::from("  mut c = Count(n: 0)\n");
    for (i, s) in steps.iter().enumerate() {
        let e = s.element;
        let value = value_of(s);
        let call = match (s.through, written) {
            (Through::Trait, false) => "draw(mut c)".to_string(),
            (Through::Trait, true) => format!("Drawn[{e}].draw(mut c)"),
            (Through::Function, false) => format!("first(mut c, {value})"),
            (Through::Function, true) => {
                body += &format!("  x{i}: {e} = {value}\n");
                format!("first(mut c, x{i})")
            }
            (Through::FunctionType, false) => format!("over(mut c, fn(n) {{ {value} }})"),
            (Through::FunctionType, true) => format!("over(mut c, fn(n: u8) -> {e} {{ {value} }})"),
        };
        if s.assigned {
            body += &format!("  mut v{i}: {e} = {}\n  v{i} = {call}\n", start_of(e));
        } else {
            body += &format!("  v{i}: {e} = {call}\n");
        }
        body += &format!("  print(\"{{v{i}}}\")\n");
    }
    body += "  print(\"{c.n}\")\n";
    format!("{HEAD}fn main() <console, alloc> {{\n{body}}}\n")
}

/// The value a `mut` of the type starts with before a call is assigned to it.
fn start_of(element: &str) -> &'static str {
    match element {
        "bool" => "false",
        _ => "0",
    }
}

/// What a step's call gives, which it prints.
fn value_of(s: &Step) -> &'static str {
    match s.element {
        "u8" => "7",
        "bool" => "true",
        _ => "-3",
    }
}

fn a_call_that_passes_mut_takes_the_type_of_its_result_from_its_place_and_builds_what_the_type_written_out_builds()
 {
    generate::check(13381, 8, steps, |steps| {
        let (placed, written) = (program(steps, false), program(steps, true));
        let found = errors(&placed);
        assert!(found.is_empty(), "{found:?} for {placed}");
        let expected: String = (steps.iter().map(|s| value_of(s).to_string()))
            .chain([steps.len().to_string()])
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(output_of(&placed), expected, "for {placed}");
        assert_eq!(output_of(&written), expected, "for {written}");
        for target in Target::ALL {
            let one = compile(placed.as_bytes(), *target).unwrap_or_else(|e| panic!("{e:?}"));
            let other = compile(written.as_bytes(), *target).unwrap_or_else(|e| panic!("{e:?}"));
            assert!(one == other, "the code for {target:?} differs between {placed} and {written}");
        }
    });
}

/// An argument passed `mut` that is no place is the one error of its line, though
/// its place asks for a type the call could give.
fn a_mistake_in_an_argument_passed_mut_is_the_one_error_of_its_line_whatever_its_place_asks() {
    for call in ["draw(mut d)", "first(mut d, 7)", "over(mut d, fn(n) { 7 })"] {
        let ty = "u8";
        let source = format!("{HEAD}fn main() <console, alloc> {{\n  mut c = Count(n: 0)\n  v: {ty} = {call}\n}}\n");
        let found = errors(&source);
        assert_eq!(found.len(), 1, "{found:?} for {source}");
        assert!(found[0].message.contains("`d`"), "{found:?} for {source}");
    }
}
