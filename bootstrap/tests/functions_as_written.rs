//! A function is found by the module that wrote its name, as the module wrote
//! it, and not by a name the tokens were rewritten to. A name a file imports
//! means that name in that file, and a name that a parameter holds is the
//! parameter wherever a module has a function of that name.

use smith::{check, lower_project};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "a_name_listed_from_one_library_module_is_no_other_modules_name",
        a_name_listed_from_one_library_module_is_no_other_modules_name,
    ),
    (
        "a_parameter_named_as_a_function_of_its_module_calls_for_nothing",
        a_parameter_named_as_a_function_of_its_module_calls_for_nothing,
    ),
    (
        "an_effect_a_file_does_not_list_is_no_effect_of_the_file",
        an_effect_a_file_does_not_list_is_no_effect_of_the_file,
    ),
    (
        "a_trait_function_not_listed_by_the_file_is_not_called_bare",
        a_trait_function_not_listed_by_the_file_is_not_called_bare,
    ),
    (
        "a_trait_of_another_module_does_not_clash_with_a_listed_trait_function",
        a_trait_of_another_module_does_not_clash_with_a_listed_trait_function,
    ),
    (
        "a_function_named_like_an_unlisted_trait_function_builds_and_same_module_clashes",
        a_function_named_like_an_unlisted_trait_function_builds_and_same_module_clashes,
    ),
];

fn errors(source: &str) -> Vec<String> {
    match check(source.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

/// Each program lists a name that another module of the library defines or
/// lists, and uses it, with the module that has the other one, which a file
/// that writes names as they are once confused.
fn a_name_listed_from_one_library_module_is_no_other_modules_name() {
    let programs = [
        "use std.json (Cases, to_json)\nuse std.html (Html, render, text)\n\nfn show(h: Html) {\n}\n\nfn main() <alloc> {\n  show(render() {\n    text(to_json(1))\n  })\n}\n",
        "use std.html (Html, render)\n\nfn f(s: Html) {\n}\n\nfn main() <alloc> {\n  f(render() { })\n}\n",
        "use std.mcp (Incoming)\nuse std.jsonrpc (read)\n\nfn f(i: Incoming) {\n}\n\nfn main() <alloc> {\n  match read(\"1\") {\n    .ok(r) { }\n    .err(e) { }\n  }\n}\n",
        "use std.text (text, finish)\nuse std.mcp (Incoming)\n\nfn f(i: Incoming) {\n}\n\nfn main() <alloc> {\n  t = finish(text())\n}\n",
    ];
    for source in programs {
        let found = errors(source);
        assert!(found.is_empty(), "{found:?} for\n{source}");
    }
}

/// A function of a module that is reached only by a name that a parameter of
/// another function of the module holds is not reached: its mistake is not
/// reported.
fn a_parameter_named_as_a_function_of_its_module_calls_for_nothing() {
    let module = "pub fn pick(first: Int, second: Int) -> Int {\n  second\n}\n\n\
                  pub fn second() -> Int {\n  1 / 0\n}\n";
    let source = "use app.m (pick)\n\nfn main() {\n  x = pick(1, 2)\n}\n";
    let built = lower_project(source.as_bytes(), &[("app.m", module)]);
    assert!(built.is_ok(), "{:?}", built.err());
}

/// An effect that a module declares is its own name, and a file that lists
/// the operation but not the effect cannot write the effect.
fn an_effect_a_file_does_not_list_is_no_effect_of_the_file() {
    let module = "pub effect fx {\n  pub fn op0()\n}\n";
    let source = "use app.fx (op0)\n\nfn f() <fx> {\n  op0()\n}\n\nfn main() <fx> {\n  f()\n}\n";
    let built = lower_project(source.as_bytes(), &[("app.fx", module)]);
    let Err(found) = built else {
        panic!("accepted");
    };
    assert!(
        found.iter().any(|e| e.message.contains("no effect named `fx`")),
        "{found:?}"
    );
}

/// A trait function whose trait is loaded via another module, or whose trait
/// is listed without listing the function, is not callable bare.
fn a_trait_function_not_listed_by_the_file_is_not_called_bare() {
    let shapes = "use std.bits (i32)\n\n\
                  pub struct S {\n  pub w: i32\n}\n\n\
                  pub fn make(w: i32) -> S { S(w: w) }\n\n\
                  pub trait TA[X] {\n  fn measure(x: X) -> i32\n}\n\n\
                  impl TA[S] {\n  fn measure(x: S) -> i32 { x.w }\n}\n";
    let source = "use shapes (S, TA, make)\n\n\
                  fn main() {\n  x = measure(make(1))\n}\n";
    let Err(found) = lower_project(source.as_bytes(), &[("shapes", shapes)]) else {
        panic!("accepted unlisted trait function call");
    };
    assert!(
        found
            .iter()
            .any(|e| e.message.contains("no function named `measure`")),
        "{found:?}"
    );
}

/// A second trait with the same function name loaded only through an imported
/// module does not make a bare call of the first trait's listed function
/// ambiguous.
fn a_trait_of_another_module_does_not_clash_with_a_listed_trait_function() {
    let shapes = "use std.bits (i32)\n\n\
                  pub struct S {\n  pub w: i32\n}\n\n\
                  pub fn make(w: i32) -> S { S(w: w) }\n\n\
                  pub trait TA[X] {\n  fn measure(x: X) -> i32\n}\n\n\
                  impl TA[S] {\n  fn measure(x: S) -> i32 { x.w }\n}\n";
    let solids = "use shapes (S)\nuse std.bits (i32)\n\n\
                  pub trait TB[X] {\n  fn measure(x: X) -> i32\n}\n\n\
                  impl TB[S] {\n  fn measure(x: S) -> i32 { 0 }\n}\n";
    let helper = "use shapes (S, make)\nuse solids (TB)\nuse std.bits (i32)\n\n\
                  pub fn touch() -> i32 { TB.measure(make(1)) }\n";
    let source = "use helper (touch)\nuse shapes (S, TA, make, measure)\nuse std.console (console, print)\n\n\
                  fn main() <console, alloc> {\n  print(\"{measure(make(7))} {touch()}\")\n}\n";
    let built = lower_project(
        source.as_bytes(),
        &[("shapes", shapes), ("solids", solids), ("helper", helper)],
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(smith::scalar::run(&built).stdout, b"7 0\n");
}

/// Defining a function with the same name as a trait function of a trait in
/// another module that this file does not list succeeds; defining both in the
/// same module is refused regardless of order.
fn a_function_named_like_an_unlisted_trait_function_builds_and_same_module_clashes() {
    let source = "use std.console (console, print)\nuse std.mcp (Incoming)\n\n\
                  fn f(i: Incoming) {}\n\n\
                  fn read(s: str) -> str { s }\n\n\
                  fn main() <console, alloc> {\n  print(read(\"ok\"))\n}\n";
    let built = smith::lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(smith::scalar::run(&built).stdout, b"ok\n");

    let clash_fn_first = "pub fn dup(x: Int) -> Int { x }\n\n\
                          pub trait T[X] {\n  fn dup(x: X) -> Int\n}\n";
    let clash_trait_first = "pub trait T[X] {\n  fn dup(x: X) -> Int\n}\n\n\
                             pub fn dup(x: Int) -> Int { x }\n";
    let caller = "use app.m (dup)\n\nfn main() {\n  x = dup(1)\n}\n";
    for module in [clash_fn_first, clash_trait_first] {
        let Err(found) = lower_project(caller.as_bytes(), &[("app.m", module)]) else {
            panic!("accepted same-module clash:\n{module}");
        };
        assert!(
            found
                .iter()
                .any(|e| e.message.contains("already a function named `dup`")),
            "{found:?}"
        );
    }
}
