//! Compile-time evaluation of `<Alloc>`-only expressions whose inputs are all
//! known at compile time and whose result type is immutable (`str`, `Slice[T]`,
//! numbers, `bool`, and structs/enums/tuples thereof — not mutable `List[T]`),
//! baking the result into static read-only `Program::data` and discharging
//! `<Alloc>` at that site.

use smith::check;
use smith::diag::Error;
use smith::lower;
use smith::scalar;

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "interpolation_with_compile_time_local_discharges_alloc_and_allocates_zero_at_runtime",
        interpolation_with_compile_time_local_discharges_alloc_and_allocates_zero_at_runtime,
    ),
    (
        "calling_alloc_only_function_with_constant_args_discharges_alloc_and_bakes_static_data",
        calling_alloc_only_function_with_constant_args_discharges_alloc_and_bakes_static_data,
    ),
    (
        "lookup_table_returning_slice_discharges_alloc_and_reads_static_data",
        lookup_table_returning_slice_discharges_alloc_and_reads_static_data,
    ),
    (
        "immutable_compound_results_discharge_alloc_while_mutable_list_does_not",
        immutable_compound_results_discharge_alloc_while_mutable_list_does_not,
    ),
    (
        "runtime_argument_still_requires_alloc",
        runtime_argument_still_requires_alloc,
    ),
    (
        "diverge_or_io_alongside_alloc_never_evaluates_at_compile_time",
        diverge_or_io_alongside_alloc_never_evaluates_at_compile_time,
    ),
    (
        "step_budget_exceeded_refuses_pure_caller_and_runs_when_alloc_declared",
        step_budget_exceeded_refuses_pure_caller_and_runs_when_alloc_declared,
    ),
    (
        "comptime_subexpr_in_pure_wrapper_and_struct_binding_does_not_leak",
        comptime_subexpr_in_pure_wrapper_and_struct_binding_does_not_leak,
    ),
];

pub const MACHINE: &[Test] = &[(
    "every_executable_reads_compile_time_alloc_values_as_the_evaluator_does",
    every_executable_reads_compile_time_alloc_values_as_the_evaluator_does,
)];

fn errors(source: &str) -> Vec<Error> {
    match check(source.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors,
    }
}

fn has_datum(program: &scalar::Program, bytes: &[u8]) -> bool {
    program.data.iter().any(|d| d.bytes == bytes)
}

/// `fn banner() -> str { name = "Joe"; "Hello {name}" }` compiles without
/// `<Alloc>`, returns `"Hello Joe"`, bakes the text into static read-only data,
/// and performs zero heap allocations at runtime.
fn interpolation_with_compile_time_local_discharges_alloc_and_allocates_zero_at_runtime() {
    let names = ["Joe", "Ana", "Smith", "world"];
    generate::check(
        14241,
        8,
        |g: &mut Gen| (g.below(names.len()), g.below(50)),
        |(i, n)| {
            let name = names[*i];
            let source = format!(
                "use std.console (Console, print)

fn banner() -> str {{
  name = \"{name}\"
  \"Hello {{name}} #{{{n}}}\"
}}

fn main() <Console> {{
  print(banner())
}}
"
            );
            let warnings = check(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
            assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}\n{source}");
            let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
            let expected = format!("Hello {name} #{n}");
            assert!(
                has_datum(&program, expected.as_bytes()),
                "expected `{expected}` baked in Program::data"
            );
            let (outcome, taken) = scalar::run_taking(&program, usize::MAX);
            assert_eq!(outcome.status, 0);
            assert_eq!(String::from_utf8(outcome.stdout).unwrap(), format!("{expected}\n"));
            assert!(taken.is_empty(), "expected zero runtime heap allocations, got {taken:?}");
            let (_, requests) = scalar::run_counting(&program, usize::MAX);
            assert!(
                requests.is_empty(),
                "expected zero system memory requests, got {requests:?}"
            );
        },
    );
}

/// Calling `fn greet(name: str) -> str <Alloc> { "Hello {name}" }` as
/// `greet("Joe")` inside a pure `fn banner() -> str` compiles without `<Alloc>`
/// and bakes `"Hello Joe"` into static read-only data with zero runtime
/// allocations.
fn calling_alloc_only_function_with_constant_args_discharges_alloc_and_bakes_static_data() {
    let names = ["Joe", "Ana", "Ada", "Lin"];
    generate::check(
        14242,
        8,
        |g: &mut Gen| g.below(names.len()),
        |i| {
            let name = names[*i];
            let source = format!(
                "use std.console (Console, print)

fn greet(name: str) -> str <Alloc> {{
  \"Hello {{name}}\"
}}

fn banner() -> str {{
  first = greet(\"{name}\")
  \"[{{first}}]\"
}}

fn main() <Console> {{
  print(banner())
}}
"
            );
            let warnings = check(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
            assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}\n{source}");
            let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
            let expected = format!("[Hello {name}]");
            assert!(
                has_datum(&program, expected.as_bytes()),
                "expected `{expected}` baked in Program::data"
            );
            let (outcome, taken) = scalar::run_taking(&program, usize::MAX);
            assert_eq!(outcome.status, 0);
            assert_eq!(String::from_utf8(outcome.stdout).unwrap(), format!("{expected}\n"));
            assert!(taken.is_empty(), "expected zero runtime heap allocations, got {taken:?}");
            let (_, requests) = scalar::run_counting(&program, usize::MAX);
            assert!(
                requests.is_empty(),
                "expected zero system memory requests, got {requests:?}"
            );
        },
    );
}

/// Building a lookup table via an `<Alloc>`-only terminating helper returning
/// `Slice[u8]` (via `freeze(take buf)`) and calling it with compile-time-known
/// arguments from a pure `fn` compiles without `<Alloc>` and reads the table
/// from static read-only data with zero runtime allocations.
fn lookup_table_returning_slice_discharges_alloc_and_reads_static_data() {
    let source = "use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.list (freeze, push)

fn build_table(n: u64, scale: u64) -> Slice[u8] <Alloc> {
  mut buf: List[u8] = []
  loop i in 0..n {
    push(mut buf, wrapping_add(wrapping_mul(i, scale), 1) % 256)
  }
  freeze(take buf)
}

fn sum_table() -> u64 {
  table = build_table(16, 3)
  mut total: u64 = 0
  loop i in 0..table.size {
    total = wrapping_add(total, table[i])
  }
  total
}

fn main() <Console> {
  if sum_table() == 376 {
    print(\"ok\")
  } else {
    print(\"bad\")
  }
}
";
    let warnings = check(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}\n{source}");
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let expected_table: Vec<u8> = (0u64..16).map(|i| ((i * 3 + 1) % 256) as u8).collect();
    assert!(
        has_datum(&program, &expected_table),
        "expected lookup table bytes baked into Program::data"
    );
    let (outcome, taken) = scalar::run_taking(&program, usize::MAX);
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8(outcome.stdout).unwrap(), "ok\n");
    assert!(taken.is_empty(), "expected zero runtime heap allocations, got {taken:?}");
    let (_, requests) = scalar::run_counting(&program, usize::MAX);
    assert!(
        requests.is_empty(),
        "expected zero system memory requests, got {requests:?}"
    );
}

/// Immutable compound results (structs, enums, tuples containing `str` and
/// `Slice[u8]`) discharge `<Alloc>`, while a mutable `List[T]` result does not.
fn immutable_compound_results_discharge_alloc_while_mutable_list_does_not() {
    let ok_source = "use std.console (Console, print)

struct Entry {
  label: str
  ok: bool
}

fn make_entry(who: str) -> Entry <Alloc> {
  Entry(label: \"hi {who}\", ok: true)
}

fn read_entry() -> str {
  e = make_entry(\"Joe\")
  if e.ok { e.label } else { \"no\" }
}

fn main() <Console> {
  print(read_entry())
}
";
    let warnings = check(ok_source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{ok_source}"));
    assert!(warnings.is_empty(), "{warnings:?}");
    let program = lower(ok_source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{ok_source}"));
    let (outcome, taken) = scalar::run_taking(&program, usize::MAX);
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8(outcome.stdout).unwrap(), "hi Joe\n");
    assert!(taken.is_empty(), "expected zero allocations, got {taken:?}");

    let bad_source = "use std.list (push)

fn make_list(n: u64) -> List[u8] <Alloc> {
  mut buf: List[u8] = []
  loop i in 0..n {
    push(mut buf, 1)
  }
  buf
}

fn pure_caller() -> u64 {
  xs = make_list(4)
  xs.size
}

fn main() {
  _ = pure_caller()
}
";
    let found = errors(bad_source);
    assert!(
        found.iter().any(|e| e.message.contains("Alloc")),
        "mutable List[u8] result must still require Alloc: {found:?}"
    );
}

/// Any call to an `<Alloc>` function or interpolation where at least one input
/// depends on a runtime parameter or effectful value is still rejected when
/// called from a function without `<Alloc>`.
fn runtime_argument_still_requires_alloc() {
    let cases: &[&str] = &[
        // Direct runtime parameter in interpolation
        "fn banner(name: str) -> str {\n  \"Hello {name}\"\n}\nfn main() { _ = banner(\"Joe\") }\n",
        // Local binding from runtime parameter in interpolation
        "fn banner(x: str) -> str {\n  name = x\n  \"Hello {name}\"\n}\nfn main() { _ = banner(\"Joe\") }\n",
        // Runtime parameter passed to <Alloc> function
        "fn greet(name: str) -> str <Alloc> { \"Hello {name}\" }\nfn banner(x: str) -> str { greet(x) }\nfn main() { _ = banner(\"Joe\") }\n",
        // Mixed constant + runtime parameter passed to <Alloc> function
        "fn join2(a: str, b: str) -> str <Alloc> { \"{a} {b}\" }\nfn banner(x: str) -> str { join2(\"Hello\", x) }\nfn main() { _ = banner(\"Joe\") }\n",
        // Runtime parameter passed to lookup table builder
        "use std.list (freeze, push)\nfn build_table(n: u64) -> Slice[u8] <Alloc> {\n  mut buf: List[u8] = []\n  loop i in 0..n { push(mut buf, 1) }\n  freeze(take buf)\n}\nfn use_table(n: u64) -> u64 { build_table(n).size }\nfn main() { _ = use_table(4) }\n",
        // Effectful value passed to <Alloc> function
        "use std.console (Console, print)\nfn tag() -> str <Console> {\n  print(\"t\")\n  \"x\"\n}\nfn greet(name: str) -> str <Alloc> { \"Hello {name}\" }\nfn banner() -> str <Console> { greet(tag()) }\nfn main() <Console> { _ = banner() }\n",
    ];
    generate::check(
        14245,
        cases.len() as u64,
        |g: &mut Gen| g.below(cases.len()),
        |i| {
            let source = cases[*i];
            let found = errors(source);
            assert!(
                found.iter().any(|e| e.message.contains("Alloc")),
                "expected missing Alloc error for case {i}, got {found:?}\n{source}"
            );
        },
    );
}

/// A function carrying `<Diverge>` or any I/O effect alongside `<Alloc>` is
/// never evaluated at compile time, even with constant arguments, and still
/// requires all its effects.
fn diverge_or_io_alongside_alloc_never_evaluates_at_compile_time() {
    let cases: &[(&str, &str)] = &[
        (
            "fn loud(name: str) -> str <Console, Alloc> {\n  print(\"side\")\n  \"Hello {name}\"\n}\nfn pure_fn() -> str { loud(\"Joe\") }\nfn main() { _ = pure_fn() }\n",
            "Console",
        ),
        (
            "fn loud(name: str) -> str <Console, Alloc> {\n  print(\"side\")\n  \"Hello {name}\"\n}\nfn only_console() -> str <Console> { loud(\"Joe\") }\nfn main() <Console> { _ = only_console() }\n",
            "Alloc",
        ),
        (
            "fn spin(name: str) -> str <Diverge, Alloc> {\n  mut i: u64 = 0\n  loop {\n    if i == 1 { break }\n    i = i + 1\n  }\n  \"Hello {name}\"\n}\nfn pure_fn() -> str { spin(\"Joe\") }\nfn main() { _ = pure_fn() }\n",
            "Diverge",
        ),
        (
            "fn spin(name: str) -> str <Diverge, Alloc> {\n  mut i: u64 = 0\n  loop {\n    if i == 1 { break }\n    i = i + 1\n  }\n  \"Hello {name}\"\n}\nfn only_diverge() -> str <Diverge> { spin(\"Joe\") }\nfn main() <Diverge> { _ = only_diverge() }\n",
            "Alloc",
        ),
    ];
    generate::check(
        14246,
        cases.len() as u64,
        |g: &mut Gen| g.below(cases.len()),
        |i| {
            let (body, expected_effect) = cases[*i];
            let source = format!("use std.console (Console, print)\n\n{body}");
            let found = errors(&source);
            assert!(
                found.iter().any(|e| e.message.contains(expected_effect)),
                "expected missing `{expected_effect}` error for case {i}, got {found:?}\n{source}"
            );
        },
    );
}

/// When a valid `<Alloc>`-only computation exceeds the compile-time step
/// budget in a pure caller, it is refused naming `Alloc` with the fix to add
/// `<Alloc>`; when the caller declares `<Alloc>`, it compiles with no unused-
/// `<Alloc>` warning and runs at runtime.
fn step_budget_exceeded_refuses_pure_caller_and_runs_when_alloc_declared() {
    let helper = "use std.console (Console, print)
use std.int (wrapping_add)

fn big(n: u64) -> str <Alloc> {
  mut total: u64 = 0
  loop i in 0..n {
    total = wrapping_add(total, i)
  }
  \"{total}\"
}
";
    let with_alloc = format!(
        "{helper}
fn main() <Console, Alloc> {{
  print(big(60000))
}}
"
    );
    let warnings = check(with_alloc.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{with_alloc}"));
    assert!(
        warnings.is_empty(),
        "runtime Alloc must not trigger unused-Alloc warning: {warnings:?}"
    );
    let program = lower(with_alloc.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{with_alloc}"));
    let outcome = scalar::run(&program);
    assert_eq!(outcome.status, 0);
    let expected: u64 = (0u64..60000).sum();
    assert_eq!(
        String::from_utf8(outcome.stdout).unwrap(),
        format!("{expected}\n")
    );

    let without_alloc = format!(
        "{helper}
fn pure_fn() -> str {{
  big(60000)
}}

fn main() <Console> {{
  print(pure_fn())
}}
"
    );
    let found = errors(&without_alloc);
    assert!(
        found.iter().any(|e| e.message.contains("Alloc")),
        "exceeding compile-time budget without <Alloc> must be refused naming Alloc: {found:?}"
    );
}

/// Regression test: a compile-time-evaluated `<Alloc>` sub-expression inside a
/// pure call or struct/tuple binding must not leak its cached `Fixed` value
/// onto the enclosing `Stmt::Define` binding.
fn comptime_subexpr_in_pure_wrapper_and_struct_binding_does_not_leak() {
    let source = "use std.console (Console, print)

struct Pair {
  label: str
  num: i64
}

fn greet(name: str) -> str <Alloc> {
  \"Hello {name}\"
}

fn replace_with(_s: str) -> str {
  \"REPLACED\"
}

fn wrapped() -> str {
  x = replace_with(greet(\"Joe\"))
  \"Result: {x}\"
}

fn in_struct() -> str {
  pair = Pair(label: greet(\"Joe\"), num: 42)
  \"{pair.label} {pair.num}\"
}

fn in_tuple() -> str {
  t = (greet(\"Ana\"), 7)
  \"{t}\"
}

fn main() <Console> {
  print(wrapped())
  print(in_struct())
  print(in_tuple())
}
";
    let warnings = check(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}\n{source}");
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let (outcome, taken) = scalar::run_taking(&program, usize::MAX);
    assert_eq!(outcome.status, 0);
    assert_eq!(
        String::from_utf8(outcome.stdout).unwrap(),
        "Result: REPLACED\nHello Joe 42\n(\"Hello Ana\", 7)\n"
    );
    assert!(
        taken.is_empty(),
        "expected zero runtime heap allocations, got {taken:?}"
    );
}

/// Native executables and WebAssembly read compile-time-evaluated `str` and
/// `Slice[u8]` values identically to the scalar evaluator.
fn every_executable_reads_compile_time_alloc_values_as_the_evaluator_does() {
    let source = "use std.console (Console, print)
use std.int (wrapping_add)
use std.list (freeze, push)

fn greet(name: str) -> str <Alloc> {
  \"Hello {name}\"
}

fn build_table(n: u64) -> Slice[u8] <Alloc> {
  mut buf: List[u8] = []
  loop i in 0..n {
    push(mut buf, wrapping_add(i, 10) % 256)
  }
  freeze(take buf)
}

fn banner() -> str {
  name = \"Joe\"
  a = \"Hi {name}\"
  b = greet(\"Ana\")
  \"{a} / {b}\"
}

fn main() <Console> {
  print(banner())
  t = build_table(5)
  if t.size == 5 and t[0] == 10 and t[4] == 14 {
    print(\"table ok\")
  }
}
";
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let expected = scalar::run(&program);
    assert_eq!(
        String::from_utf8(expected.stdout.clone()).unwrap(),
        "Hi Joe / Hello Ana\ntable ok\n"
    );
    for target in runnable() {
        runs_as(source.as_bytes(), target, &expected);
    }
}
