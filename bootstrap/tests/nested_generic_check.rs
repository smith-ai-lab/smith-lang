//! Checking nested generic types does work proportional to the program's size
//! rather than expanding identical sub-types exponentially on every trait
//! search or ownership walk.

use smith::work::{steps, trait_searches};

use crate::Test;
use crate::counting::allocated;

pub const ONCE: &[Test] = &[
    (
        "nested_generic_repr_case_checks_with_bounded_trait_searches",
        nested_generic_repr_case_checks_with_bounded_trait_searches,
    ),
    (
        "nested_generic_check_scales_linearly_with_nesting_depth",
        nested_generic_check_scales_linearly_with_nesting_depth,
    ),
];

const HELLO: &[u8] = include_bytes!("cases/hello.smith");
const REPRO: &[u8] = include_bytes!("cases/nested_generic_repr.smith");

fn nested_type(depth: usize, leaf: &str) -> String {
    let mut ty = leaf.to_string();
    for _ in 0..depth {
        ty = format!("Bag[{ty}]");
    }
    ty
}

fn nested_program(depth: usize) -> String {
    let concrete_ty = nested_type(depth, "str");
    let param_ty = nested_type(depth, "T");
    format!(
        r#"use std.console (Console, print)

enum Cat[T] {{
  cat: T
  dog: ((T, T), Option[str])
}}

struct Bag[T] {{
  name: (Cat[T], Cat[T])
}}

fn shown[T: Fmt](x: T) -> str <Alloc> {{ "{{x}}" }}

fn show_nested[T](x: {param_ty}) -> str <Alloc>
  requires Fmt[T]
  requires Repr[T]
{{
  "{{x}}"
}}

fn check_concrete(v: Option[{concrete_ty}]) <Console, Alloc> {{
  match v {{
    .some(x) {{
      print("{{x}}")
      print(shown(x))
      print(show_nested(x))
    }}
    .none {{}}
  }}
}}

fn main() <Console, Alloc> {{
  v: Option[{concrete_ty}] = .none
  check_concrete(v)
}}
"#
    )
}

fn nested_generic_repr_case_checks_with_bounded_trait_searches() {
    // Warm up per-process prelude / std.console caches once.
    smith::check(HELLO).expect("hello checks");

    let before_searches = trait_searches();
    let before_steps = steps();
    let (res, alloc) = allocated(|| smith::check(REPRO));
    let delta_searches = trait_searches() - before_searches;
    let delta_steps = steps() - before_steps;
    let warnings = res.expect("nested_generic_repr checks");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

    assert!(
        delta_searches <= 250,
        "checking nested_generic_repr performed {delta_searches} trait searches (expected <= 250)"
    );
    assert!(
        alloc.calls <= 35_000,
        "checking nested_generic_repr made {} allocations (expected <= 35000)",
        alloc.calls
    );
    assert!(
        delta_steps <= 25_000,
        "checking nested_generic_repr took {delta_steps} steps (expected <= 25000)"
    );
}

fn nested_generic_check_scales_linearly_with_nesting_depth() {
    // Warm up per-process prelude / std.console caches once.
    smith::check(HELLO).expect("hello checks");

    let measure = |depth: usize| {
        let src = nested_program(depth);
        let before_searches = trait_searches();
        let before_steps = steps();
        let (res, alloc) = allocated(|| smith::check(src.as_bytes()));
        let delta_searches = trait_searches() - before_searches;
        let delta_steps = steps() - before_steps;
        let warnings = res.expect("nested generic program checks");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        (delta_searches, alloc.calls, delta_steps)
    };

    // Each `Bag[T]` holds two `Cat[T]` and each `Cat[T]` holds three `T`, so
    // unmemoized traversal grows by 6^depth (36x from depth 2 to depth 4).
    // With memoization, doubling depth must stay well within 3x.
    let (s2, a2, t2) = measure(2);
    let (s4, a4, t4) = measure(4);

    assert!(
        s4 <= 3 * s2,
        "trait searches grew superlinearly with nesting depth: depth 2 = {s2}, depth 4 = {s4}"
    );
    assert!(
        a4 <= 3 * a2,
        "allocations grew superlinearly with nesting depth: depth 2 = {a2}, depth 4 = {a4}"
    );
    // Flat scalar slots of `Bag^depth[str]` grow as 4^depth (16x from depth 2
    // to depth 4), so `to_scalar` emits proportionally more zero-fill steps for
    // `Option::none`, while staying well below the 36x unmemoized trait walk.
    assert!(
        t4 <= 6 * t2,
        "steps grew excessively with nesting depth: depth 2 = {t2}, depth 4 = {t4}"
    );
}
