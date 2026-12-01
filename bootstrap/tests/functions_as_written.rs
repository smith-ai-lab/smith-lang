//! A function is found by the module that wrote its name, as the module wrote
//! it, and not by a name the tokens were rewritten to. A name a file imports
//! means that name in that file, and a name that a parameter holds is the
//! parameter wherever a module has a function of that name.

use smith::{check, lower_project};

use crate::Test;
use crate::generate::{self, Gen};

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
    (
        "two_modules_with_same_named_effect_are_distinct_and_aliased_effects_work",
        two_modules_with_same_named_effect_are_distinct_and_aliased_effects_work,
    ),
    (
        "messages_preserve_at_in_strings_and_never_leak_module_suffixes",
        messages_preserve_at_in_strings_and_never_leak_module_suffixes,
    ),
    (
        "fix_effects_suggests_only_in_scope_effect_group_in_entry_and_modules",
        fix_effects_suggests_only_in_scope_effect_group_in_entry_and_modules,
    ),
    (
        "aliased_effect_is_named_as_written_in_top_level_value_and_for_loop",
        aliased_effect_is_named_as_written_in_top_level_value_and_for_loop,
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

/// Two modules declaring effects of the same name are distinct effects, can
/// both be imported with `as` and handled in one file, and listing one does not
/// satisfy the other.
fn two_modules_with_same_named_effect_are_distinct_and_aliased_effects_work() {
    let mod_a = "pub effect fx {\n  pub fn op_a() -> 0..100\n}\n";
    let mod_b = "pub effect fx {\n  pub fn op_b() -> 0..100\n}\n";
    let both = "use a (fx as fa, op_a)\nuse b (fx as fb, op_b)\nuse std.console (console, print)\n\n\
                fn run() -> Int <fa, fb> {\n  op_a() + op_b()\n}\n\n\
                fn main() <console, alloc> {\n  n = fa(op_a: { 10 }) {\n    fb(op_b: { 32 }) {\n      run()\n    }\n  }\n  print(\"{n}\")\n}\n";
    let built = lower_project(both.as_bytes(), &[("a", mod_a), ("b", mod_b)])
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(smith::scalar::run(&built).stdout, b"42\n");

    let wrong = "use a (fx, op_a)\nuse b (op_b)\n\n\
                 fn f() -> Int <fx> {\n  op_a() + op_b()\n}\n\n\
                 fn main() {\n  x = fx(op_a: { 1 }) { f() }\n}\n";
    let Err(found) = lower_project(wrong.as_bytes(), &[("a", mod_a), ("b", mod_b)]) else {
        panic!("accepted effect from module `a` as effect from module `b`");
    };
    assert!(
        found.iter().any(|e| e.message.contains("needs the `fx` effect")),
        "{found:?}"
    );
    for e in &found {
        assert!(!e.message.contains("@b") && !e.message.contains("@a"), "{e:?}");
        if let Some(fix) = &e.fix {
            assert!(!fix.contains("@b") && !fix.contains("@a"), "{e:?}");
        }
    }

    // A group from another module expands to its module's effects even when
    // the caller does not import the underlying effect.
    let mod_g = "pub effect fx {\n  pub fn op() -> Int\n}\n\n\
                 pub effects grp = <fx>\n\n\
                 pub fn run_it(body: fn() -> Int <grp>) -> Int {\n  fx(op: { 7 }) { body() }\n}\n";
    let caller = "use g (grp, op, run_it)\nuse std.console (console, print)\n\n\
                  fn work() -> Int <grp> {\n  op()\n}\n\n\
                  fn main() <console, alloc> {\n  print(\"{run_it { work() }}\")\n}\n";
    let built = lower_project(caller.as_bytes(), &[("g", mod_g)])
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(smith::scalar::run(&built).stdout, b"7\n");
}

/// Strings containing `@` in source code (such as in a `requires` or a type
/// error in an imported module) are preserved intact in messages, and no
/// message or fix leaks `@<module>`.
fn messages_preserve_at_in_strings_and_never_leak_module_suffixes() {
    let tags = ["x@y", "a@b.c", "user@host", "k@m"];
    generate::check(642, 8, |g: &mut Gen| g.pick(&tags), |&tag| {
        let module = format!(
            "pub fn same(s: str) -> Int\n  requires s == \"{tag}\"\n{{\n  1\n}}\n\n\
             fn helper() -> Int {{\n  \"not_an_int\"\n}}\n\n\
             pub fn trigger() -> Int {{\n  same(\"other\") + helper()\n}}\n"
        );
        let entry = "use app.m (trigger)\n\nfn main() {\n  x = trigger()\n}\n";
        let Err(found) = lower_project(entry.as_bytes(), &[("app.m", &module)]) else {
            panic!("expected errors for {tag}");
        };
        assert!(
            found.iter().any(|e| {
                e.message.contains(tag) || e.goal.as_deref().is_some_and(|g| g.contains(tag))
            }),
            "tag `{tag}` was not preserved in {found:?}"
        );
        for e in &found {
            assert!(!e.message.contains("@app.m"), "leaked @app.m in {e:?}");
            if let Some(fix) = &e.fix {
                assert!(!fix.contains("@app.m"), "leaked @app.m in fix of {e:?}");
            }
            if let Some(goal) = &e.goal {
                assert!(!goal.contains("@app.m"), "leaked @app.m in goal of {e:?}");
            }
        }
    });
}

/// A suggested effect-group fix only names a group that is actually in scope
/// in the function's module, both in the entry file (not confusing two
/// same-named groups from different modules) and in non-entry modules.
fn fix_effects_suggests_only_in_scope_effect_group_in_entry_and_modules() {
    let mod_a = "pub effect fx_a {\n  pub fn op_a() -> Int\n}\n\n\
                 pub effects grp = <fx_a>\n";
    let mod_b = "pub effect fx_b {\n  pub fn op_b() -> Int\n}\n\n\
                 pub effects grp = <fx_b>\n";

    // Entry file imports `a`'s `grp` as `ga` and `b`'s `op_b` without `b`'s `grp`:
    // missing `fx_b` must not suggest `<ga>`.
    let entry = "use a (grp as ga)\nuse b (op_b)\n\n\
                 fn ok() <ga> {}\n\n\
                 fn f() -> Int {\n  op_b()\n}\n\n\
                 fn main() {\n  x = f()\n}\n";
    let Err(found) = lower_project(entry.as_bytes(), &[("a", mod_a), ("b", mod_b)]) else {
        panic!("accepted missing effect `fx_b`");
    };
    let err = found
        .iter()
        .find(|e| e.message.contains("needs the `fx_b` effect"))
        .unwrap_or_else(|| panic!("expected missing fx_b error, got {found:?}"));
    let fix = err.fix.as_deref().unwrap_or("");
    assert!(
        !fix.contains("<ga>"),
        "fix suggested wrong module's group: {err:?}"
    );
    assert!(
        fix.contains("<fx_b>"),
        "fix should name missing effect `fx_b`: {err:?}"
    );

    // Non-entry module `m` imports `a`'s `grp` as `ga` and misses `fx_a`:
    // the fix should suggest `m`'s in-scope alias `<ga>`.
    let mod_m = "use a (grp as ga, op_a)\n\n\
                 pub fn run() -> Int {\n  op_a()\n}\n";
    let entry_m = "use m (run)\n\nfn main() {\n  x = run()\n}\n";
    let Err(found) = lower_project(entry_m.as_bytes(), &[("a", mod_a), ("m", mod_m)]) else {
        panic!("accepted missing effect in module `m`");
    };
    let err = found
        .iter()
        .find(|e| e.message.contains("needs the `fx_a` effect"))
        .unwrap_or_else(|| panic!("expected missing fx_a error, got {found:?}"));
    let fix = err.fix.as_deref().unwrap_or("");
    assert!(
        fix.contains("<ga>"),
        "fix in non-entry module should suggest in-scope alias `<ga>`: {err:?}"
    );
}

/// Top-level value and `for`-loop effect errors name an aliased effect as the
/// module wrote it rather than by its declared name.
fn aliased_effect_is_named_as_written_in_top_level_value_and_for_loop() {
    let mod_a = "pub effect fx_a {\n  pub fn op_a() -> Int\n}\n";

    let top_level = "use a (fx_a as fa, op_a)\n\n\
                     x: Int = op_a()\n\n\
                     fn main() {\n  y = x\n}\n";
    let Err(found) = lower_project(top_level.as_bytes(), &[("a", mod_a)]) else {
        panic!("accepted effect in top-level value");
    };
    assert!(
        found
            .iter()
            .any(|e| e.message.contains("needs the `fa` effect") && !e.message.contains("`fx_a`")),
        "expected alias `fa` in top-level value diagnostic, got {found:?}"
    );

    let in_for = "use a (fx_a as fa, op_a)\n\n\
                  fn f() -> [3]Int <fa, alloc> {\n  for i { op_a() }\n}\n\n\
                  fn main() <alloc> {\n  x = fa(op_a: { 1 }) { f() }\n}\n";
    let Err(found) = lower_project(in_for.as_bytes(), &[("a", mod_a)]) else {
        panic!("accepted effect in for loop");
    };
    assert!(
        found
            .iter()
            .any(|e| e.message.contains("needs the `fa` effect") && !e.message.contains("`fx_a`")),
        "expected alias `fa` in for-loop diagnostic, got {found:?}"
    );
}

