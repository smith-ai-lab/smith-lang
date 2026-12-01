//! No function is in the prelude: functions of the prelude's traits are called
//! with their trait's name (`Add.add`, `Ord.compare`, `Convert.convert`), a
//! bare call of one with no such function in scope is one error naming the
//! trait form, and a file may define or import functions of those names beside
//! operators, indexing, `try`, `loop`, and interpolation.

use smith::diag;
use smith::scalar;

use crate::Test;
use crate::programs::pos_after;

pub const ONCE: &[Test] = &[
    (
        "a_file_defines_add_div_and_compare_beside_operators_on_numbers_and_its_own_type",
        a_file_defines_add_div_and_compare_beside_operators_on_numbers_and_its_own_type,
    ),
    (
        "a_file_imports_div_from_std_html_beside_a_division",
        a_file_imports_div_from_std_html_beside_a_division,
    ),
    (
        "a_bare_call_of_a_prelude_trait_function_is_one_error_that_names_the_trait_form",
        a_bare_call_of_a_prelude_trait_function_is_one_error_that_names_the_trait_form,
    ),
];

fn run(source: &str) -> String {
    let program = smith::lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "{source}");
    String::from_utf8(out.stdout).unwrap()
}

/// A file defines `fn add`, `fn div`, `fn compare`, and other names of prelude
/// trait functions, and uses `+`, `/`, `<`, indexing, `try`, `loop`,
/// interpolation, and `Trait.function(...)` beside them.
fn a_file_defines_add_div_and_compare_beside_operators_on_numbers_and_its_own_type() {
    let source = "\
use std.bits (i32)
use std.console (console, print)
use std.int (wrapping_add)

struct Boxed {
  n: i32
}

impl Add[Boxed] {
  fn valid(a: Boxed, b: Boxed) -> bool { true }
  fn add(a: Boxed, b: Boxed) -> Boxed { Boxed(n: wrapping_add(a.n, b.n)) }
}

impl Ord[Boxed] {
  fn compare(a: Boxed, b: Boxed) -> Order { Ord.compare(b.n, a.n) }
}

fn add(x: i32) -> i32 {
  if x < 100 { x + 1 } else { x }
}

fn div(x: i32) -> i32 {
  x / 2
}

fn compare(x: i32) -> str {
  if x < 0 { \"neg\" } else { \"nonneg\" }
}

fn at(xs: List[i32]) -> i32 {
  if 0 < xs.size { xs[0] } else { 0 }
}

fn each(xs: List[i32]) -> i32 {
  mut sum: i32 = 0
  loop v in xs {
    if sum > -1000 and sum < 1000 and v < 1000 and v > -1000 {
      sum = sum + v
    }
  }
  sum
}

fn split(x: Option[i32]) -> Option[i32] {
  v = try x
  .some(v)
}

fn main() <console, alloc> {
  a: i32 = 10
  b: i32 = 2
  p = Boxed(n: 3)
  q = Boxed(n: 4)
  r = p + q
  print(\"{add(5)} {div(8)} {compare(-1)}\")
  print(\"{a + b} {a / b} {a < b}\")
  print(\"{r.n} {p < q}\")
  print(\"{Add.add(a, b)} {Div.div(a, b)} {Ord.compare(a, b)}\")
  xs: List[i32] = [3, 4, 5]
  print(\"{at(xs)} {each(xs)} {split(.some(9))}\")
}
";
    assert_eq!(
        run(source),
        "6 4 neg\n12 5 false\n7 false\n12 5 .greater\n3 12 .some(9)\n"
    );
}

/// A file imports `div` from `std.html` and calls it beside `/` and `Div.div`.
fn a_file_imports_div_from_std_html_beside_a_division() {
    let html = "pub fn div(body: str) -> str <alloc> {\n  \"<div>{body}</div>\"\n}\n";
    let source = "\
use std.bits (i32)
use std.console (console, print)
use std.html (div)

fn main() <console, alloc> {
  a: i32 = 20
  b: i32 = 4
  print(div(\"hi\"))
  print(\"{a / b} {Div.div(a, b)}\")
}
";
    let library = [
        ("html", html),
        ("console", smith::library_text("console")),
        ("bits", smith::library_text("bits")),
    ];
    let program = smith::lower_in(source.as_bytes(), &library)
        .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "{source}");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "<div>hi</div>\n5 5\n");
}

/// A bare call of a prelude trait function with no such function in scope is
/// one error at the call that names `Trait.function`.
fn a_bare_call_of_a_prelude_trait_function_is_one_error_that_names_the_trait_form() {
    let cases = [
        ("compare(1, 2)", "Ord.compare"),
        ("add(1, 2)", "Add.add"),
        ("div(4, 2)", "Div.div"),
        ("eq(1, 2)", "Eq.eq"),
        ("fmt(1)", "Fmt.fmt"),
        ("repr(1)", "Repr.repr"),
        ("hash(1)", "Hash.hash"),
        ("convert(1)", "Convert.convert"),
        ("at([1, 2], 0)", "Index.at"),
        ("valid(1, 2)", "Add.valid"),
    ];
    for (call, expected) in cases {
        let before = "fn main() <alloc> {\n  _ = ";
        let source = format!("{before}{call}\n}}\n");
        let errors = smith::check(source.as_bytes()).unwrap_err();
        assert_eq!(errors.len(), 1, "for `{call}`: {errors:?}");
        assert_eq!(errors[0].pos, pos_after(before), "for `{call}`: {errors:?}");
        let shown = diag::render("test.smith", source.as_bytes(), &errors);
        assert!(
            shown.contains(expected),
            "expected `{expected}` in:\n{shown}"
        );
    }
}
