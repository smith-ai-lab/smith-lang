//! A value at the top level of a file may omit its type and infer it from its
//! initializer, or state its type explicitly. It is worked out when the program
//! is built: a function that reads it gets what the same expression written in
//! its place gives, and a read asks the system for no memory and calls nothing.
//! Ambiguous initializers (`xs = []`), assigning to a value, a second
//! definition of its name, one that needs an effect, and one that is defined by
//! itself are each refused.

use smith::check;
use smith::diag::{Error, Pos};
use smith::lower;
use smith::lower_project;
use smith::scalar;

use crate::Test;
use crate::generate::{self, Gen};
use crate::programs::pos_after;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "a_value_at_the_top_level_infers_its_type_when_omitted_and_accepts_explicit_type",
        a_value_at_the_top_level_infers_its_type_when_omitted_and_accepts_explicit_type,
    ),
    (
        "inferred_top_level_values_cover_primitives_structs_tuples_enums_package_and_cross_module_pub",
        inferred_top_level_values_cover_primitives_structs_tuples_enums_package_and_cross_module_pub,
    ),
    (
        "ambiguous_or_cyclic_inferred_top_level_values_and_untyped_fn_are_refused",
        ambiguous_or_cyclic_inferred_top_level_values_and_untyped_fn_are_refused,
    ),
    (
        "imported_top_level_values_refuse_mut_shadowing_and_private_access",
        imported_top_level_values_refuse_mut_shadowing_and_private_access,
    ),
    (
        "a_function_reads_a_value_at_the_top_level_that_another_value_and_a_function_make",
        a_function_reads_a_value_at_the_top_level_that_another_value_and_a_function_make,
    ),
    (
        "a_value_at_the_top_level_gives_what_its_expression_written_in_its_place_gives_and_no_call_reads_it",
        a_value_at_the_top_level_gives_what_its_expression_written_in_its_place_gives_and_no_call_reads_it,
    ),
    (
        "reading_a_list_at_the_top_level_in_every_round_of_a_loop_asks_for_no_memory",
        reading_a_list_at_the_top_level_in_every_round_of_a_loop_asks_for_no_memory,
    ),
    (
        "reading_a_list_of_texts_or_of_lists_at_the_top_level_in_every_round_of_a_loop_asks_for_no_memory",
        reading_a_list_of_texts_or_of_lists_at_the_top_level_in_every_round_of_a_loop_asks_for_no_memory,
    ),
    (
        "a_list_at_the_top_level_that_is_pushed_to_is_copied_and_stays_as_it_was",
        a_list_at_the_top_level_that_is_pushed_to_is_copied_and_stays_as_it_was,
    ),
    (
        "a_list_or_a_slice_at_the_top_level_of_texts_or_of_lists_gives_each_element_in_order",
        a_list_or_a_slice_at_the_top_level_of_texts_or_of_lists_gives_each_element_in_order,
    ),
    (
        "assigning_to_a_value_at_the_top_level_or_defining_its_name_again_is_one_error_at_the_name",
        assigning_to_a_value_at_the_top_level_or_defining_its_name_again_is_one_error_at_the_name,
    ),
    (
        "a_value_at_the_top_level_that_needs_an_effect_or_is_defined_by_itself_is_one_error_at_its_name",
        a_value_at_the_top_level_that_needs_an_effect_or_is_defined_by_itself_is_one_error_at_its_name,
    ),
    (
        "top_level_constant_bounds_propagate_locally_into_arith_and_requires",
        top_level_constant_bounds_propagate_locally_into_arith_and_requires,
    ),
    (
        "pub_constant_bounds_propagate_across_module_boundaries",
        pub_constant_bounds_propagate_across_module_boundaries,
    ),
];

/// The executables of the programs are checked against the evaluator.
pub const MACHINE: &[Test] = &[
    (
        "every_executable_reads_the_values_at_the_top_level_as_the_evaluator_does",
        every_executable_reads_the_values_at_the_top_level_as_the_evaluator_does,
    ),
    (
        "every_executable_gives_each_element_of_a_list_at_the_top_level_of_texts_or_of_lists_in_order",
        every_executable_gives_each_element_of_a_list_at_the_top_level_of_texts_or_of_lists_in_order,
    ),
];

fn errors(source: &str) -> Vec<Error> {
    match check(source.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors,
    }
}

/// What the evaluator prints for the program.
fn printed(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    String::from_utf8(scalar::run(&program).stdout).unwrap()
}

/// What a top-level value may be given and an explicit type that holds it.
const VALUES: &[(&str, &str)] = &[
    ("100", "u64"),
    ("\"text\"", "str"),
    ("Rect(w: 1, h: 1)", "Rect"),
    ("[\"fn\", \"if\"]", "List[str]"),
    ("area(Rect(w: 1, h: 1))", "u64"),
];

/// A file with one top-level value, written with or without its type.
fn file(name: &str, value: &str, ty: Option<&str>, above: usize) -> String {
    let mut out = String::from("\nstruct Rect {\n  w: u64\n  h: u64\n}\n\n");
    out += "fn area(r: Rect) -> u64 { r.w }\n\n";
    for i in 0..above {
        out += &format!("fn above{i}() -> u64 {{ {i} }}\n\n");
    }
    out += name;
    if let Some(ty) = ty {
        out += &format!(": {ty}");
    }
    out += &format!(" = {value}\n\nfn main() {{}}\n");
    out
}

/// A value at the top level parses and type-checks both when its type is
/// omitted and when its type is stated explicitly.
fn a_value_at_the_top_level_infers_its_type_when_omitted_and_accepts_explicit_type() {
    generate::check(
        7301,
        20,
        |g: &mut Gen| (g.below(VALUES.len()), g.below(3), g.below(2) == 0),
        |(value, above, explicit)| {
            let ty = explicit.then_some(VALUES[*value].1);
            let source = file("limit", VALUES[*value].0, ty, *above);
            let found = errors(&source);
            assert!(found.is_empty(), "{found:?}\n{source}");
        },
    );
}

/// Inferred top-level bindings work for str, ints, floats, structs, tuples,
/// enums, `Package`, reverse-order dependencies, and `pub` cross-module imports
/// (both listed, aliased, and qualified), while explicit annotations remain
/// accepted.
fn inferred_top_level_values_cover_primitives_structs_tuples_enums_package_and_cross_module_pub() {
    let source = "\
use std.console (Console, print)
use std.project (Package)

struct Vec2 {
  x: f64
  y: f64
}

enum Status {
  ok
  fail: u64
}

package = Package(name: \"calc\")
explicit_pkg: Package = Package(name: \"calc\")
max_size = 1024
explicit_num: u64 = 10
label = \"ok\"
pi = 3.14
origin = Vec2(x: 0.0, y: 0.0)
pair = (7, \"hi\")
status = Status.ok
dep = base + 5
base = 10

fn main() <Console, Alloc> {
  n: u64 = max_size
  (p0, p1) = pair
  print(\"{package.name} {explicit_pkg.name} {n} {explicit_num} {label} {pi} {origin.x} {p0} {p1} {dep}\")
  match status {
    .ok { print(\"status=ok\") }
    .fail(code) { print(\"fail={code}\") }
  }
}
";
    assert_eq!(
        printed(source),
        "calc calc 1024 10 ok 3.14 0.0 7 hi 15\nstatus=ok\n"
    );

    let config = "\
pub struct Vec2 {
  pub x: f64
  pub y: f64
}

pub max_size = 1024
pub label = \"ok\"
pub origin = Vec2(x: 1.5, y: 2.5)
";
    let main_src = "\
use config
use config (max_size as limit, label, origin)
use std.console (Console, print)

double_max = limit + config.max_size

fn main() <Console, Alloc> {
  print(\"{label} {limit} {config.max_size} {double_max} {origin.x} {origin.y} {config.label}\")
}
";
    let program = lower_project(main_src.as_bytes(), &[("config", config)])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let out = String::from_utf8(scalar::run(&program).stdout).unwrap();
    assert_eq!(out, "ok 1024 1024 2048 1.5 2.5 ok\n");
}

/// Ambiguous initializers (`xs = []`, `opt = .none`), cyclic inferred bindings
/// (`a = b; b = a`, `a = a`), and top-level `fn` declarations omitting
/// parameter or return types are all refused cleanly.
fn ambiguous_or_cyclic_inferred_top_level_values_and_untyped_fn_are_refused() {
    let empty_list = "xs = []\n\nfn main() {}\n";
    let found = errors(empty_list);
    assert!(!found.is_empty(), "expected error for `xs = []`");
    assert!(
        found
            .iter()
            .any(|e| e.message.contains("type") || e.fix.as_deref().is_some_and(|f| f.contains("type"))),
        "{found:?}"
    );

    let empty_opt = "opt = .none\n\nfn main() {}\n";
    let found = errors(empty_opt);
    assert!(!found.is_empty(), "expected error for `opt = .none`");

    let cyclic_pair = "a = b\nb = a\n\nfn main() {}\n";
    let found = errors(cyclic_pair);
    assert!(!found.is_empty(), "expected error for cyclic `a = b; b = a`");
    assert!(
        found.iter().any(|e| e.message.contains("defined by itself")),
        "{found:?}"
    );

    let cyclic_self = "a = a\n\nfn main() {}\n";
    let found = errors(cyclic_self);
    assert!(!found.is_empty(), "expected error for self-cyclic `a = a`");
    assert!(
        found.iter().any(|e| e.message.contains("defined by itself")),
        "{found:?}"
    );

    // Top-level `fn` still requires explicit parameter and return types.
    let untyped_param = "fn add(a, b: u64) -> u64 { a + b }\n\nfn main() {}\n";
    assert!(
        !errors(untyped_param).is_empty(),
        "expected error for untyped fn parameter"
    );

    let untyped_return = "fn answer() { \"hi\" }\n\nfn main() { answer() }\n";
    let found = errors(untyped_return);
    assert!(
        !found.is_empty(),
        "expected error for fn omitting return type while returning a value"
    );
}

/// Imported or qualified top-level values cannot be passed `mut`, assigned to,
/// or shadowed inside a function, and private top-level values cannot be
/// imported or accessed from another module.
fn imported_top_level_values_refuse_mut_shadowing_and_private_access() {
    let config = "\
pub struct Vec2 {
  pub x: f64
  pub y: f64
}

pub fn bump(v: mut Vec2) {
  v.x = v.x + 1.0
}

pub max_size = 1024
pub origin = Vec2(x: 0.0, y: 0.0)
pub xs: List[u64] = [1, 2, 3]
secret = 42
";
    let expect_refused = |main_src: &str, needle: &str| {
        let errs = lower_project(main_src.as_bytes(), &[("config", config)])
            .err()
            .unwrap_or_else(|| panic!("expected error for:\n{main_src}"));
        assert!(
            errs.iter().any(|e| e.message.contains(needle)),
            "expected `{needle}` in {errs:?}\n{main_src}"
        );
    };

    // Passing imported or qualified top-level values `mut` is refused.
    expect_refused(
        "use config (bump, origin)\n\nfn main() {\n  bump(mut origin)\n}\n",
        "passed `mut`",
    );
    expect_refused(
        "use config\n\nfn main() {\n  config.bump(mut config.origin)\n}\n",
        "passed `mut`",
    );
    expect_refused(
        "use config (xs)\n\nfn main() <Alloc> {\n  push(mut xs, 4)\n}\n",
        "passed `mut`",
    );

    // Assigning to or rebinding an imported top-level value is refused.
    expect_refused(
        "use config (max_size)\n\nfn main() {\n  max_size = 200\n  _ = max_size\n}\n",
        "fixed",
    );
    expect_refused(
        "use config (max_size)\n\nfn main() {\n  mut max_size = 200\n  _ = max_size\n}\n",
        "already defined",
    );

    // Private top-level values cannot be imported or qualified-accessed.
    expect_refused(
        "use config (secret)\n\nfn main() {\n  _ = secret\n}\n",
        "secret",
    );
    expect_refused(
        "use config\n\nfn main() {\n  _ = config.secret\n}\n",
        "secret",
    );
}

/// The program of the issue: a struct value, and a value a function makes of it.
fn a_function_reads_a_value_at_the_top_level_that_another_value_and_a_function_make() {
    let source = "use std.console (Console, print)\n\nstruct Rect {\n  w: 0..100\n  h: 0..100\n}\n\nunit = Rect(w: 1, h: 1)\n\nfn area(r: Rect) -> Int { r.w * r.h }\n\nunit_area = area(unit)\n\nfn main() <Console, Alloc> {\n  print(\"{unit_area} {unit.w}\")\n}\n";
    assert_eq!(printed(source), "1 1\n");
}

/// The kinds of value the generator makes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Number,
    Pair,
    Choice,
    Tuple,
    List,
    Text,
    /// A list of texts.
    Texts,
    /// A list of lists of numbers.
    Rows,
    /// A slice of texts.
    Words,
}

const KINDS: &[Kind] = &[
    Kind::Number,
    Kind::Pair,
    Kind::Choice,
    Kind::Tuple,
    Kind::List,
    Kind::Text,
    Kind::Texts,
    Kind::Rows,
    Kind::Words,
];

/// Values at the top level, each of a kind, written as the file writes it and
/// as its expression is written in its place, with each value it reads
/// written out.
#[derive(Clone, Debug)]
struct Values {
    kinds: Vec<Kind>,
    written: Vec<String>,
    in_place: Vec<String>,
}

fn values(g: &mut Gen) -> Values {
    let mut v = Values {
        kinds: Vec::new(),
        written: Vec::new(),
        in_place: Vec::new(),
    };
    for _ in 0..1 + g.below(4) {
        let kind = *g.pick(KINDS);
        let (written, in_place) = expr(g, kind, 2, &v);
        v.kinds.push(kind);
        v.written.push(written);
        v.in_place.push(in_place);
    }
    v
}

/// An expression of the kind, as it is written with the values before it and
/// with them written out.
fn expr(g: &mut Gen, kind: Kind, depth: usize, v: &Values) -> (String, String) {
    let earlier: Vec<usize> = (0..v.kinds.len()).filter(|&k| v.kinds[k] == kind).collect();
    if !earlier.is_empty() && g.one_in(3) {
        let k = *g.pick(&earlier);
        return (format!("v{k}"), v.in_place[k].clone());
    }
    let part = |g: &mut Gen, kind: Kind| expr(g, kind, depth.saturating_sub(1), v);
    let call = |name: &str, parts: &[(String, String)]| {
        let (w, p): (Vec<&str>, Vec<&str>) = parts.iter().map(|(w, p)| (w.as_str(), p.as_str())).unzip();
        (format!("{name}({})", w.join(", ")), format!("{name}({})", p.join(", ")))
    };
    match kind {
        Kind::Number => match if depth == 0 { 0 } else { g.below(6) } {
            0 => {
                let n = g.below(1000).to_string();
                (n.clone(), n)
            }
            1 => {
                let (a, b) = (part(g, Kind::Number), part(g, Kind::Number));
                call("add", &[a, b])
            }
            2 => {
                let xs = part(g, Kind::List);
                call("sum", &[xs])
            }
            3 => {
                let p = part(g, Kind::Pair);
                call("first", &[p])
            }
            4 => {
                let c = part(g, Kind::Choice);
                call("pick", &[c])
            }
            _ => {
                let t = part(g, Kind::Tuple);
                call("left", &[t])
            }
        },
        Kind::Pair => {
            let (a, b) = (part(g, Kind::Number), part(g, Kind::Number));
            (format!("P(a: {}, b: {})", a.0, b.0), format!("P(a: {}, b: {})", a.1, b.1))
        }
        Kind::Choice => match g.below(2) {
            0 => (".none".to_string(), ".none".to_string()),
            _ => {
                let n = part(g, Kind::Number);
                (format!(".one({})", n.0), format!(".one({})", n.1))
            }
        },
        Kind::Tuple => {
            let (n, p) = (part(g, Kind::Number), part(g, Kind::Pair));
            (format!("({}, {})", n.0, p.0), format!("({}, {})", n.1, p.1))
        }
        Kind::List | Kind::Texts | Kind::Rows | Kind::Words => {
            let of = match kind {
                Kind::List => Kind::Number,
                Kind::Rows => Kind::List,
                _ => Kind::Text,
            };
            let items: Vec<(String, String)> = (0..g.below(4)).map(|_| part(g, of)).collect();
            let (w, p): (Vec<String>, Vec<String>) = items.into_iter().unzip();
            let (w, p) = (format!("[{}]", w.join(", ")), format!("[{}]", p.join(", ")));
            match kind {
                Kind::Words => (format!("freeze({w})"), format!("freeze({p})")),
                _ => (w, p),
            }
        }
        Kind::Text => {
            let text: String = (0..g.below(4)).map(|_| *g.pick(&['a', 'b', 'c'])).collect();
            (format!("\"{text}\""), format!("\"{text}\""))
        }
    }
}

const HEAD: &str = "use std.console (Console, print)\nuse std.int (wrapping_add)\nuse std.list (freeze)\n\nstruct P {\n  a: u64\n  b: u64\n}\n\nenum Choice {\n  none\n  one: u64\n}\n\nfn add(x: u64, y: u64) -> u64 { wrapping_add(x, y) }\n\nfn sum(xs: List[u64]) -> u64 {\n  mut total: u64 = 0\n  loop x in xs {\n    total = wrapping_add(total, x)\n  }\n  total\n}\n\nfn first(p: P) -> u64 { p.a }\n\nfn pick(c: Choice) -> u64 {\n  match c {\n    .none { 0 }\n    .one(n) { n }\n  }\n}\n\nfn left(t: (u64, P)) -> u64 {\n  (n, p) = t\n  wrapping_add(n, p.b)\n}\n\nfn show_pair(p: P) -> str <Alloc> { \"{p.a}/{p.b}\" }\n\nfn show_choice(c: Choice) -> str <Alloc> {\n  match c {\n    .none { \"none\" }\n    .one(n) { \"one {n}\" }\n  }\n}\n\nfn show_tuple(t: (u64, P)) -> str <Alloc> {\n  (n, p) = t\n  \"{n} {show_pair(p)}\"\n}\n\nfn show_list(xs: List[u64]) -> str <Alloc> { \"{xs.size} {sum(xs)}\" }\n\nfn show_texts(xs: List[str]) -> str <Alloc> {\n  mut all = \"\"\n  loop x in xs {\n    all = \"{all}{x},\"\n  }\n  all\n}\n\nfn show_rows(xs: List[List[u64]]) -> str <Alloc> {\n  mut all = \"\"\n  loop row in xs {\n    all = \"{all}{show_list(row)};\"\n  }\n  all\n}\n\nfn show_words(xs: Slice[str]) -> str <Alloc> {\n  mut all = \"\"\n  loop x in xs {\n    all = \"{all}{x}.\"\n  }\n  all\n}\n\n";

/// The type a value of the kind states, and the function that shows one.
fn typed(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Number => ("u64", ""),
        Kind::Pair => ("P", "show_pair"),
        Kind::Choice => ("Choice", "show_choice"),
        Kind::Tuple => ("(u64, P)", "show_tuple"),
        Kind::List => ("List[u64]", "show_list"),
        Kind::Text => ("str", ""),
        Kind::Texts => ("List[str]", "show_texts"),
        Kind::Rows => ("List[List[u64]]", "show_rows"),
        Kind::Words => ("Slice[str]", "show_words"),
    }
}

/// The program that defines the values at the top level and prints each, and
/// the one that prints each expression written in its place.
fn programs(v: &Values) -> (String, String) {
    let mut top = String::from(HEAD);
    for (k, (kind, written)) in v.kinds.iter().zip(&v.written).enumerate() {
        top += &format!("v{k}: {} = {written}\n\n", typed(*kind).0);
    }
    let mut in_place = String::from(HEAD);
    let main = |values: &[String]| {
        let mut out = String::from("fn main() <Console, Alloc> {\n");
        for (kind, value) in v.kinds.iter().zip(values) {
            out += &format!("  print(\"{{{}({value})}}\")\n", typed(*kind).1);
        }
        out + "}\n"
    };
    let names: Vec<String> = (0..v.kinds.len()).map(|k| format!("v{k}")).collect();
    top += &main(&names);
    in_place += &main(&v.in_place);
    (top, in_place)
}

/// For every value the generator builds from literals, structs, enums, tuples,
/// lists, other values, and calls of functions that carry no effect, reading it
/// prints what its expression written in its place prints, and the program
/// holds no function for it, so no call reads it.
fn a_value_at_the_top_level_gives_what_its_expression_written_in_its_place_gives_and_no_call_reads_it()
 {
    generate::check(7303, 24, values, |v| {
        let (top, in_place) = programs(v);
        assert_eq!(printed(&top), printed(&in_place), "{top}");
        let program = lower(top.as_bytes()).unwrap();
        for k in 0..v.kinds.len() {
            let name = format!(".v{k}");
            assert!(
                program.functions.iter().all(|f| !f.name.ends_with(&name)),
                "a function gives `v{k}`\n{top}"
            );
        }
    });
}

fn every_executable_reads_the_values_at_the_top_level_as_the_evaluator_does() {
    generate::check(7304, 2, values, |v| {
        let (top, _) = programs(v);
        let program = lower(top.as_bytes()).unwrap();
        let ran = scalar::run(&program);
        for target in targets::runnable() {
            targets::runs_as(top.as_bytes(), target, &ran);
        }
    });
}

/// A program that reads a list of 1,000 numbers at the top level in each of
/// 1,000 rounds of a loop asks the system for no memory and the handler of
/// `alloc` for none.
fn reading_a_list_at_the_top_level_in_every_round_of_a_loop_asks_for_no_memory() {
    let numbers: Vec<String> = (0..1000).map(|n| n.to_string()).collect();
    let source = format!(
        "use std.console (Console, print)\nuse std.int (wrapping_add)\n\ntable: List[u64] = [{}]\n\nfn main() <Console> {{\n  mut acc: u64 = 0\n  loop i in 0..1000 {{\n    if i < table.size {{\n      acc = wrapping_add(acc, table[i])\n    }}\n  }}\n  if acc == 499500 {{\n    print(\"read\")\n  }} else {{\n    print(\"wrong\")\n  }}\n}}\n",
        numbers.join(", ")
    );
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let (outcome, requests) = scalar::run_counting(&program, usize::MAX);
    let (_, taken) = scalar::run_taking(&program, usize::MAX);
    assert_eq!(String::from_utf8(outcome.stdout).unwrap(), "read\n");
    assert!(requests.is_empty(), "{requests:?}");
    assert!(taken.is_empty(), "{taken:?}");
}


/// A program that reads a list of texts and a list of lists at the top level
/// in each of 50 rounds of a loop asks the system for no memory and the handler
/// of `alloc` for none.
fn reading_a_list_of_texts_or_of_lists_at_the_top_level_in_every_round_of_a_loop_asks_for_no_memory()
 {
    // In each round, the 11 bytes of the texts and the 6 of the lists.
    let total = 50 * (11 + 6);
    let source = format!(
        "use std.console (Console, print)\nuse std.int (wrapping_add)\n\nkeywords: List[str] = [\"if\", \"loop\", \"match\"]\n\ngrid: List[List[u64]] = [[1, 2], [], [3]]\n\nfn main() <Console> {{\n  mut acc: u64 = 0\n  loop i in 0..50 {{\n    loop k in keywords {{\n      acc = wrapping_add(acc, k.size)\n    }}\n    loop row in grid {{\n      loop x in row {{\n        acc = wrapping_add(acc, x)\n      }}\n    }}\n  }}\n  if acc == {total} {{\n    print(\"read\")\n  }} else {{\n    print(\"wrong\")\n  }}\n}}\n"
    );
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let (outcome, requests) = scalar::run_counting(&program, usize::MAX);
    let (_, taken) = scalar::run_taking(&program, usize::MAX);
    assert_eq!(String::from_utf8(outcome.stdout).unwrap(), "read\n");
    assert!(requests.is_empty(), "{requests:?}");
    assert!(taken.is_empty(), "{taken:?}");
}

/// Values at the top level whose data hold the addresses of other data, as the
/// generator made them: a list of texts, a list of lists of numbers, and a
/// slice of texts, and the program that prints each element of each in order,
/// and then pushes to each list and prints the sizes of what it pushed to and
/// of the value, which a push leaves as it was.
#[derive(Clone, Debug)]
pub struct Listed {
    texts: Vec<String>,
    rows: Vec<Vec<u64>>,
    words: Vec<String>,
    pub source: String,
}

pub fn listed(g: &mut Gen) -> Listed {
    let word = |g: &mut Gen| -> String { (0..g.below(5)).map(|_| *g.pick(&['a', 'b', 'c'])).collect() };
    let texts: Vec<String> = (0..g.below(5)).map(|_| word(g)).collect();
    let rows: Vec<Vec<u64>> = (0..g.below(4))
        .map(|_| (0..g.below(4)).map(|_| g.below(1000) as u64).collect())
        .collect();
    let words: Vec<String> = (0..g.below(4)).map(|_| word(g)).collect();
    let quoted = |xs: &[String]| xs.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(", ");
    let lists: Vec<String> = (rows.iter())
        .map(|r| format!("[{}]", r.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")))
        .collect();
    let source = format!(
        "use std.console (Console, print)\nuse std.list (freeze, push)\n\nkeywords: List[str] = [{}]\n\ngrid: List[List[u64]] = [{}]\n\nnames: Slice[str] = freeze([{}])\n\nfn main() <Console, Alloc> {{\n  loop k in keywords {{\n    print(k)\n  }}\n  loop row in grid {{\n    loop x in row {{\n      print(\"{{x}}\")\n    }}\n    print(\"-\")\n  }}\n  loop n in names {{\n    print(n)\n  }}\n  mut more = keywords\n  push(mut more, \"end\")\n  mut longer = grid\n  push(mut longer, [1])\n  print(\"{{more.size}} {{keywords.size}} {{longer.size}} {{grid.size}}\")\n}}\n",
        quoted(&texts),
        lists.join(", "),
        quoted(&words),
    );
    Listed {
        texts,
        rows,
        words,
        source,
    }
}

impl Listed {
    /// What the program prints.
    fn printed(&self) -> String {
        let mut out = String::new();
        for t in &self.texts {
            out += &format!("{t}\n");
        }
        for row in &self.rows {
            for x in row {
                out += &format!("{x}\n");
            }
            out += "-\n";
        }
        for w in &self.words {
            out += &format!("{w}\n");
        }
        let (texts, rows) = (self.texts.len(), self.rows.len());
        out + &format!("{} {texts} {} {rows}\n", texts + 1, rows + 1)
    }
}

/// Each element of a list of texts, of a list of lists, and of a slice of
/// texts at the top level is read in the order it was written, and pushing to
/// a list read from one leaves the value as it was.
fn a_list_or_a_slice_at_the_top_level_of_texts_or_of_lists_gives_each_element_in_order() {
    generate::check(7307, 12, listed, |l| {
        assert_eq!(printed(&l.source), l.printed(), "{}", l.source);
    });
}

fn every_executable_gives_each_element_of_a_list_at_the_top_level_of_texts_or_of_lists_in_order() {
    generate::check(7308, 2, listed, |l| {
        let program = lower(l.source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        let ran = scalar::run(&program);
        assert_eq!(String::from_utf8_lossy(&ran.stdout), l.printed(), "{}", l.source);
        for target in targets::runnable() {
            targets::runs_as(l.source.as_bytes(), target, &ran);
        }
    });
}

/// A list read from the top level and pushed to is copied first, so the value
/// is what it was the next time it is read.
fn a_list_at_the_top_level_that_is_pushed_to_is_copied_and_stays_as_it_was() {
    let source = "use std.console (Console, print)\nuse std.list (push)\n\ntable: List[u64] = [1, 2, 3]\n\nfn grown() -> List[u64] <Alloc> {\n  mut xs = table\n  push(mut xs, 4)\n  xs\n}\n\nfn main() <Console, Alloc> {\n  xs = grown()\n  print(\"{xs.size} {table.size}\")\n}\n";
    assert_eq!(printed(source), "4 3\n");
}

/// The ways a file assigns to a value or defines its name again: the text
/// before the name, and the text after it, in the body of `main` or at the top
/// level, and whether it assigns.
const AGAIN: &[(&str, &str, bool, bool)] = &[
    ("  ", " = Rect(w: 2, h: 2)\n", true, true),
    ("  ", ".w = 2\n", true, true),
    ("  mut ", " = Rect(w: 2, h: 2)\n", true, false),
    ("  ", ": Rect = Rect(w: 2, h: 2)\n", true, false),
    ("  loop ", " in 0..3 {}\n", true, false),
    ("  match o {\n    .some(", ") {}\n    .none {}\n  }\n", true, false),
    ("fn ", "() -> u64 { 1 }\n\n", false, false),
    ("", ": u64 = 2\n\n", false, false),
];

/// Assigning to a value, and a second definition of its name in a function, as
/// a function, or as a value, is one error at the second name, which names it.
fn assigning_to_a_value_at_the_top_level_or_defining_its_name_again_is_one_error_at_the_name() {
    generate::check(
        7305,
        24,
        |g: &mut Gen| (g.below(AGAIN.len()), g.below(2) == 0),
        |(form, long)| {
            let name = if *long { "unit_limit" } else { "limit" };
            let (before, after, in_main, assigns) = AGAIN[*form];
            let mut source = format!(
                "use std.console (Console, print)\n\nstruct Rect {{\n  w: 0..9\n  h: 0..9\n}}\n\n{name}: Rect = Rect(w: 1, h: 1)\n\n"
            );
            let mut at = Pos::START;
            if !in_main {
                source += before;
                at = pos_after(&source);
                source += name;
                source += after;
            }
            source += "fn main() <Console, Alloc> {\n  o: Option[Rect] = .none\n";
            if in_main {
                source += before;
                at = pos_after(&source);
                source += name;
                source += after;
            }
            source += &format!("  print(\"{{{name}.w}}\")\n}}\n");
            let found = errors(&source);
            let here: Vec<&Error> = found.iter().filter(|e| e.pos == at).collect();
            assert_eq!(here.len(), 1, "{found:?}\n{source}");
            assert!(here[0].message.contains(&format!("`{name}`")), "{}", here[0]);
            let said = if assigns { "assigned" } else { "already" };
            assert!(here[0].message.contains(said), "{}\n{source}", here[0]);
            assert!(found.iter().all(|e| !e.message.contains('@')), "{found:?}");
        },
    );
}

/// The ways a value needs an effect or is defined by itself: the items of the
/// file, written with `NAME` for the value's name, and the names of the values
/// it makes wrong.
const WRONG: &[(&str, &[&str])] = &[
    (
        "fn loud() -> u64 <Console> {\n  print(\"x\")\n  1\n}\n\nNAME: u64 = loud()\n",
        &["NAME"],
    ),
    ("fn forever() -> u64 <Diverge> { 1 }\n\nNAME: u64 = forever()\n", &["NAME"]),
    ("fn made() -> List[u64] <Alloc> { [1] }\n\nNAME: u64 = made().size\n", &["NAME"]),
    ("NAME: u64 = add(NAME, 1)\n", &["NAME"]),
    ("NAME: u64 = other\n\nother: u64 = NAME\n", &["NAME", "other"]),
    ("NAME: u64 = twice()\n\nfn twice() -> u64 { add(NAME, NAME) }\n", &["NAME"]),
];

/// A value that prints, calls a function that carries `diverge` or another
/// effect, or is defined by itself, directly or through another value or a
/// function, is one error at its name, which says that a value at the top level
/// is worked out when the program is built.
fn a_value_at_the_top_level_that_needs_an_effect_or_is_defined_by_itself_is_one_error_at_its_name()
 {
    generate::check(
        7306,
        18,
        |g: &mut Gen| (g.below(WRONG.len()), g.below(2) == 0),
        |(form, long)| {
            let name = if *long { "unit_limit" } else { "limit" };
            let (items, wrong) = WRONG[*form];
            let head = "use std.console (Console, print)\nuse std.int (wrapping_add)\n\nfn add(x: u64, y: u64) -> u64 { wrapping_add(x, y) }\n\n";
            let source = format!(
                "{head}{}\nfn main() <Console, Alloc> {{\n  print(\"{{{name}}}\")\n}}\n",
                items.replace("NAME", name)
            );
            let found = errors(&source);
            for value in wrong {
                let value = value.replace("NAME", name);
                let line = source
                    .lines()
                    .position(|l| l.starts_with(&format!("{value}: ")))
                    .expect("the value")
                    + 1;
                let at = Pos { line, col: 1 };
                let here: Vec<&Error> = found.iter().filter(|e| e.pos == at).collect();
                assert_eq!(here.len(), 1, "{found:?}\n{source}");
                assert!(
                    here[0].message.contains("worked out when the program is built"),
                    "{}\n{source}",
                    here[0]
                );
            }
            assert!(found.iter().all(|e| !e.message.contains('@')), "{found:?}");
        },
    );
}

/// Top-level integer constants propagate their proven literal and range bounds
/// locally into `arith`, `requires`, overflow, and indexing checks, while
/// non-literal values only propagate their declared/proven range.
fn top_level_constant_bounds_propagate_locally_into_arith_and_requires() {
    let valid = "\
use std.console (Console, print)

LIMIT: Nat = 200
OFFSET: Int = -5
DOUBLE: Nat = LIMIT * 2
UNANNOTATED = 150
SINGLE: 200..201 = 200

fn compute_bounded() -> 10..201 { 50 }
BOUNDED: 10..201 = compute_bounded()

fn need_at_least(x: Nat) -> Nat
  requires x >= 100
{
  x
}

fn need_bounded(x: Nat) -> Nat
  requires x >= 10 and x <= 200
{
  x
}

fn to_byte() -> 0..256 { LIMIT }

fn add_below(x: Nat) -> Nat
  requires x < LIMIT
{
  x + 1
}

fn mul_by_limit(x: Nat) -> Nat
  requires x < 100
{
  x * LIMIT
}

fn sub_offset(x: 0..100) -> 0..106 { x - OFFSET }

fn under_limit(x: Nat) -> 0..200
  requires x < LIMIT
{
  x
}

fn at_limit(xs: List[Nat]) -> Nat
  requires xs.size > LIMIT
{
  xs[LIMIT]
}

fn main() <Console, Alloc> {
  a = need_at_least(LIMIT)
  b = need_at_least(DOUBLE)
  c = need_at_least(UNANNOTATED)
  d = need_at_least(SINGLE)
  e = need_bounded(BOUNDED)
  print(\"{a} {b} {c} {d} {e} {to_byte()} {add_below(199)} {mul_by_limit(5)} {sub_offset(10)} {under_limit(42)}\")
}
";
    assert_eq!(
        printed(valid),
        "200 400 150 200 50 200 200 1000 15 42\n"
    );

    // Soundness: a small constant still fails a stricter `requires`.
    let too_small = "\
SMALL: Nat = 2

fn need_four(x: Nat) -> Nat
  requires x >= 4
{
  x
}

fn main() {
  _ = need_four(SMALL)
}
";
    assert!(
        !errors(too_small).is_empty(),
        "expected SMALL = 2 to be rejected by requires x >= 4"
    );

    // Soundness: a non-literal `Nat` constant does not assume its runtime value.
    let dynamic_nat = "\
fn compute() -> Nat { 200 }
DYNAMIC: Nat = compute()

fn need_four(x: Nat) -> Nat
  requires x >= 4
{
  x
}

fn main() {
  _ = need_four(DYNAMIC)
}
";
    assert!(
        !errors(dynamic_nat).is_empty(),
        "expected non-literal DYNAMIC: Nat = compute() to be rejected by requires x >= 4"
    );

    // Soundness: a non-literal ranged constant cannot exceed its declared range proof.
    let dynamic_range_too_tight = "\
fn compute() -> 10..201 { 50 }
BOUNDED: 10..201 = compute()

fn need_eleven(x: Nat) -> Nat
  requires x >= 11
{
  x
}

fn main() {
  _ = need_eleven(BOUNDED)
}
";
    assert!(
        !errors(dynamic_range_too_tight).is_empty(),
        "expected BOUNDED: 10..201 to be rejected by requires x >= 11"
    );
}

/// Exported `pub` integer constants (both plain typed like `Nat`/`Int`,
/// derived constant expressions, and explicit singleton/interval ranges)
/// propagate their proven bounds across module boundaries via both `use`
/// imports and qualified `mod.CONST` access, including with warm module cache.
fn pub_constant_bounds_propagate_across_module_boundaries() {
    let limits = "\
pub MAX_ITEMS: Nat = 200
pub SINGLE_MAX: 200..201 = 200
pub DERIVED: Nat = MAX_ITEMS + 50
pub SMALL: Nat = 2
pub SIGNED_BASE: Int = -10

fn compute_range() -> 10..201 { 50 }
pub RANGE_CONST: 10..201 = compute_range()

fn compute_nat() -> Nat { 200 }
pub DYNAMIC_NAT: Nat = compute_nat()

pub fn check_under(x: Nat) -> Nat
  requires x <= MAX_ITEMS
{
  x + 1
}
";

    let valid_main = "\
use limits
use limits (MAX_ITEMS, SINGLE_MAX, DERIVED, SMALL, SIGNED_BASE, RANGE_CONST, check_under)
use std.console (Console, print)

fn need_at_least(x: Nat) -> Nat
  requires x >= 100
{
  x
}

fn need_range(x: Nat) -> Nat
  requires x >= 10 and x <= 200
{
  x
}

fn to_byte_plain() -> 0..256 { MAX_ITEMS }
fn to_byte_qual() -> 0..256 { limits.SINGLE_MAX }

fn add_under_max(x: Nat) -> Nat
  requires x < MAX_ITEMS
{
  x + 1
}

fn mul_by_max(x: Nat) -> Nat
  requires x < 100
{
  x * limits.MAX_ITEMS
}

fn add_into_byte(x: Nat) -> 0..256
  requires x < 50
{
  x + limits.MAX_ITEMS
}

fn pick_list(xs: List[Nat]) -> Nat
  requires xs.size > MAX_ITEMS
{
  xs[MAX_ITEMS]
}

fn pick_array(arr: [4]0..1000) -> Nat {
  arr[SMALL] + arr[limits.SMALL]
}

fn shift_signed(x: 0..50) -> 0..61 { x - SIGNED_BASE }

fn main() <Console, Alloc> {
  a = need_at_least(MAX_ITEMS)
  b = need_at_least(limits.MAX_ITEMS)
  c = need_at_least(SINGLE_MAX)
  d = need_at_least(limits.SINGLE_MAX)
  e = need_at_least(DERIVED)
  r = need_range(RANGE_CONST)
  arr: [4]0..1000 = [10, 20, 30, 40]
  print(\"{a} {b} {c} {d} {e} {r} {to_byte_plain()} {to_byte_qual()} {add_under_max(10)} {mul_by_max(3)} {add_into_byte(5)} {pick_array(arr)} {shift_signed(5)} {check_under(199)}\")
}
";

    let program = lower_project(valid_main.as_bytes(), &[("limits", limits)])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let out = String::from_utf8(scalar::run(&program).stdout).unwrap();
    assert_eq!(
        out,
        "200 200 200 200 250 50 200 200 11 600 205 60 15 200\n"
    );

    // Warm module cache: a second compilation reusing cached `limits` must still
    // propagate `pub` constant bounds cleanly.
    let cache_dir = std::env::temp_dir().join(format!(
        "smith-const-bounds-cache-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&cache_dir);
    smith::cache::with_dir(cache_dir.clone(), || {
        let p1 = lower_project(valid_main.as_bytes(), &[("limits", limits)])
            .unwrap_or_else(|e| panic!("cold cache: {e:?}"));
        let p2 = lower_project(valid_main.as_bytes(), &[("limits", limits)])
            .unwrap_or_else(|e| panic!("warm cache: {e:?}"));
        assert_eq!(
            scalar::run(&p1).stdout,
            scalar::run(&p2).stdout,
            "warm cache output mismatch"
        );
    });
    let _ = std::fs::remove_dir_all(&cache_dir);

    // Negative test: imported `pub SMALL: Nat = 2` is rejected when `requires x >= 4`.
    let reject_small_imported = "\
use limits (SMALL)

fn need_four(x: Nat) -> Nat
  requires x >= 4
{
  x
}

fn main() {
  _ = need_four(SMALL)
}
";
    assert!(
        lower_project(reject_small_imported.as_bytes(), &[("limits", limits)]).is_err(),
        "expected imported SMALL = 2 to fail requires x >= 4"
    );

    // Negative test: qualified `limits.SMALL` is also rejected when `requires x >= 4`.
    let reject_small_qualified = "\
use limits

fn need_four(x: Nat) -> Nat
  requires x >= 4
{
  x
}

fn main() {
  _ = need_four(limits.SMALL)
}
";
    assert!(
        lower_project(reject_small_qualified.as_bytes(), &[("limits", limits)]).is_err(),
        "expected qualified limits.SMALL = 2 to fail requires x >= 4"
    );

    // Negative test: callee's own `requires x <= MAX_ITEMS` still rejects `201`.
    let reject_callee_requires = "\
use limits (check_under)

fn main() {
  _ = check_under(201)
}
";
    assert!(
        lower_project(reject_callee_requires.as_bytes(), &[("limits", limits)]).is_err(),
        "expected check_under(201) to fail requires x <= MAX_ITEMS"
    );

    // Soundness: imported non-literal `DYNAMIC_NAT` is rejected by `requires x >= 4`.
    let reject_dynamic = "\
use limits (DYNAMIC_NAT)

fn need_four(x: Nat) -> Nat
  requires x >= 4
{
  x
}

fn main() {
  _ = need_four(DYNAMIC_NAT)
}
";
    assert!(
        lower_project(reject_dynamic.as_bytes(), &[("limits", limits)]).is_err(),
        "expected imported non-literal DYNAMIC_NAT to fail requires x >= 4"
    );

    // Soundness: imported non-literal `RANGE_CONST: 10..201` is rejected by `requires x >= 11`.
    let reject_range_too_tight = "\
use limits (RANGE_CONST)

fn need_eleven(x: Nat) -> Nat
  requires x >= 11
{
  x
}

fn main() {
  _ = need_eleven(RANGE_CONST)
}
";
    assert!(
        lower_project(reject_range_too_tight.as_bytes(), &[("limits", limits)]).is_err(),
        "expected imported RANGE_CONST: 10..201 to fail requires x >= 11"
    );

    // Soundness: a parameter shadowing an imported `pub` constant must never
    // fall through to the imported constant when the call argument has no `Lin`.
    let shadow_mod = "pub x: Nat = 100\n";
    let reject_shadow_param = "\
use m (x)

fn f(x: Nat) -> Nat
  requires x >= 50
{
  x
}

fn main() {
  _ = f(0 ^ 1)
}
";
    assert!(
        lower_project(reject_shadow_param.as_bytes(), &[("m", shadow_mod)]).is_err(),
        "expected parameter `x` shadowing imported `m.x = 100` to reject `f(0 ^ 1)`"
    );
}

