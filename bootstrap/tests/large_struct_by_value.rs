//! Regression tests for passing large structs containing owned `str`,
//! `Option[str]`, and `List[str]` fields by value and returning them:
//! - unboxed large structs (`64..=128` scalars, passed on the stack / in locals)
//! - auto-boxed large structs (`> 128` scalars)
//! - compile-time refusal of fixed-size arrays, slices, or texts stored directly
//!   into `List[...]` struct fields, enum payloads, or `take List[...]`
//!   parameters (which previously bypassed `as_list` lowering and shifted/corrupted
//!   struct scalar slots with string payload bytes).

use smith::scalar::{self, Outcome, handler};
use smith::{check, lower};

use crate::Test;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "unboxed_large_owned_struct_by_value_and_poisoned",
        unboxed_large_owned_struct_by_value_and_poisoned,
    ),
    (
        "auto_boxed_large_owned_struct_by_value_and_poisoned",
        auto_boxed_large_owned_struct_by_value_and_poisoned,
    ),
    (
        "array_or_slice_in_owned_list_field_or_take_param_is_refused",
        array_or_slice_in_owned_list_field_or_take_param_is_refused,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "unboxed_large_owned_struct_by_value_on_runnable_targets",
        unboxed_large_owned_struct_by_value_on_runnable_targets,
    ),
    (
        "auto_boxed_large_owned_struct_by_value_on_runnable_targets",
        auto_boxed_large_owned_struct_by_value_on_runnable_targets,
    ),
];

fn run_poisoned(source: &str) -> Outcome {
    let mut program = lower(source.as_bytes())
        .unwrap_or_else(|e| panic!("failed to lower:\n{e:?}\n--- source ---\n{source}"));
    let plain = scalar::run(&program);
    assert_eq!(plain.status, 0, "unpoisoned evaluator failed:\n{source}");
    handler::poison_freed(&mut program);
    assert_eq!(scalar::check(&program), Ok(()));
    let (poisoned, _) = scalar::run_poisoning_freed_frames(&program, usize::MAX);
    assert_eq!(
        poisoned.status, 0,
        "poison_freed evaluator failed:\n{source}"
    );
    assert_eq!(
        poisoned.stdout, plain.stdout,
        "poison_freed output differed:\n{source}"
    );
    plain
}

fn says(lines: &[&str]) -> Outcome {
    let mut stdout = lines.join("\n").into_bytes();
    stdout.push(b'\n');
    Outcome { stdout, status: 0 }
}

/// Builds a program with a struct having `n_str` `str` fields (2 scalars each),
/// `n_opt` `Option[str]` fields (3 scalars each), and `n_list` `List[str]`
/// fields (3 scalars each), plus 2 `i32` fields (total = 2*n_str + 3*n_opt +
/// 3*n_list + 2 scalars). Exercises constructing with heap-allocated strings,
/// passing by value (lent and `take`) through nested helpers that build
/// adjacent string templates, updating with `..take`, and returning by value.
fn large_owned_struct_program(n_str: usize, n_opt: usize, n_list: usize) -> String {
    let mut src = String::from(
        "use std.console (Console, print)\nuse std.int (wrapping_add)\n\nstruct PageView {\n",
    );
    for i in 0..n_str {
        src.push_str(&format!("  s{i}: str\n"));
    }
    for i in 0..n_opt {
        src.push_str(&format!("  o{i}: Option[str]\n"));
    }
    for i in 0..n_list {
        src.push_str(&format!("  l{i}: List[str]\n"));
    }
    src.push_str("  step: i32\n  code: i32\n}\n\n");

    let last_s = n_str - 1;
    let mid_s = n_str / 2;
    let last_o = n_opt - 1;
    let mid_o = n_opt / 2;
    let last_l = n_list - 1;

    src.push_str(&format!(
        r#"fn opt_or(x: Option[str], fallback: str) -> str <Alloc> {{
  match x {{
    .some(v) {{ "{{v}}" }}
    .none {{ "{{fallback}}" }}
  }}
}}

fn first_or(xs: List[str], fallback: str) -> str <Alloc> {{
  if xs.size > 0 {{
    item = xs[0]
    "{{item}}"
  }} else {{
    "{{fallback}}"
  }}
}}

fn render_inner(v: PageView, prefix: str) -> str <Alloc> {{
  a = opt_or(v.o0, "none0")
  b = opt_or(v.o{mid_o}, "nonem")
  c = opt_or(v.o{last_o}, "nonel")
  x = first_or(v.l0, "el0")
  y = first_or(v.l{last_l}, "ell")
  "{{prefix}}|{{v.s0}}|{{v.s{mid_s}}}|{{v.s{last_s}}}|{{a}}|{{b}}|{{c}}|{{x}}|{{y}}|{{v.step}}:{{v.code}}"
}}

fn render_shell(v: PageView) -> str <Alloc> {{
  hdr = "<header>{{v.s0}}/{{v.s{last_s}}}</header>"
  body = render_inner(v, "inner")
  "{{hdr}}::{{body}}"
}}

fn transform_view(v: take PageView, tag: str) -> PageView <Alloc> {{
  next_s = "{{tag}}-{{v.s{last_s}}}"
  next_o: Option[str] = .some("opt-{{tag}}")
  next_l: List[str] = ["list-{{tag}}", "tail-{{tag}}"]
  PageView(
    ..take v,
    s0: "head-{{tag}}",
    s{last_s}: next_s,
    o{last_o}: next_o,
    l{last_l}: next_l,
    step: wrapping_add(v.step, 1),
  )
}}

fn make_view(n: i32) -> PageView <Alloc> {{
  PageView(
"#,
    ));

    for i in 0..n_str {
        src.push_str(&format!("    s{i}: \"str-{i}-{{n}}\",\n"));
    }
    for i in 0..n_opt {
        if i % 2 == 0 {
            src.push_str(&format!("    o{i}: .some(\"opt-{i}-{{n}}\"),\n"));
        } else {
            src.push_str(&format!("    o{i}: .none,\n"));
        }
    }
    for i in 0..n_list {
        src.push_str(&format!(
            "    l{i}: [\"item-{i}-a-{{n}}\", \"item-{i}-b-{{n}}\"],\n"
        ));
    }
    src.push_str(
        r#"    step: n,
    code: 7,
  )
}

fn main() <Console, Alloc> {
  v0 = make_view(1)
  r0 = render_shell(v0)
  print("{r0}")
  v1 = transform_view(take v0, "upd")
  r1 = render_shell(v1)
  print("{r1}")
}
"#,
    );
    src
}

fn unboxed_large_owned_struct_by_value_and_poisoned() {
    // 22*2 + 12*3 + 6*3 + 2 = 44 + 36 + 18 + 2 = 100 scalars (<= 128, unboxed).
    let src = large_owned_struct_program(22, 12, 6);
    let out = run_poisoned(&src);
    assert_eq!(
        out,
        says(&[
            "<header>str-0-1/str-21-1</header>::inner|str-0-1|str-11-1|str-21-1|opt-0-1|opt-6-1|nonel|item-0-a-1|item-5-a-1|1:7",
            "<header>head-upd/upd-str-21-1</header>::inner|head-upd|str-11-1|upd-str-21-1|opt-0-1|opt-6-1|opt-upd|item-0-a-1|list-upd|2:7",
        ])
    );

    // 28*2 + 14*3 + 8*3 + 2 = 56 + 42 + 24 + 2 = 124 scalars (right below 128).
    let src124 = large_owned_struct_program(28, 14, 8);
    let out124 = run_poisoned(&src124);
    assert_eq!(
        out124,
        says(&[
            "<header>str-0-1/str-27-1</header>::inner|str-0-1|str-14-1|str-27-1|opt-0-1|nonem|nonel|item-0-a-1|item-7-a-1|1:7",
            "<header>head-upd/upd-str-27-1</header>::inner|head-upd|str-14-1|upd-str-27-1|opt-0-1|nonem|opt-upd|item-0-a-1|list-upd|2:7",
        ])
    );
}

fn auto_boxed_large_owned_struct_by_value_and_poisoned() {
    // 32*2 + 16*3 + 8*3 + 2 = 64 + 48 + 24 + 2 = 138 scalars (> 128, auto-boxed).
    let src = large_owned_struct_program(32, 16, 8);
    let out = run_poisoned(&src);
    assert_eq!(
        out,
        says(&[
            "<header>str-0-1/str-31-1</header>::inner|str-0-1|str-16-1|str-31-1|opt-0-1|opt-8-1|nonel|item-0-a-1|item-7-a-1|1:7",
            "<header>head-upd/upd-str-31-1</header>::inner|head-upd|str-16-1|upd-str-31-1|opt-0-1|opt-8-1|opt-upd|item-0-a-1|list-upd|2:7",
        ])
    );
}

fn array_or_slice_in_owned_list_field_or_take_param_is_refused() {
    let bad_cases = [
        // Fixed-size array stored in a struct `List[str]` field.
        r#"
struct Box {
  items: List[str]
}
fn main() <Alloc> {
  arr = ["a", "b"]
  _ = Box(items: arr)
}
"#,
        // Fixed-size array stored via struct update into a `List[str]` field.
        r#"
struct Box {
  tag: str
  items: List[str]
}
fn main() <Alloc> {
  b = Box(tag: "t", items: ["x"])
  arr = ["a", "b"]
  _ = Box(..take b, items: arr)
}
"#,
        // Fixed-size array stored in an enum `Option[List[str]]` payload.
        r#"
fn main() <Alloc> {
  arr = ["a", "b"]
  opt: Option[List[str]] = .some(arr)
  _ = opt
}
"#,
        // Slice stored in a struct `List[i32]` field.
        r#"
struct Box {
  items: List[i32]
}
fn main() <Alloc> {
  sl: Slice[i32] = [1, 2]
  _ = Box(items: sl)
}
"#,
    ];
    for src in bad_cases {
        let res = check(src.as_bytes());
        assert!(
            res.is_err(),
            "expected compile-time refusal for:\n{src}\ngot: {res:?}"
        );
    }

    let take_list_bad_cases = [
        // Fixed-size `Copy` array `[2]i32` passed to a `take List[i32]` parameter.
        (
            r#"
fn take_ints(xs: take List[i32]) -> List[i32] { xs }
fn main() {
  arr = [1, 2]
  _ = take_ints(arr)
}
"#,
            "takes a list, which it may grow, and this is an array, which has a fixed size",
        ),
        // Fixed-size array `[2]str` passed to a `take List[str]` parameter.
        (
            r#"
fn take_list(xs: take List[str]) -> List[str] { xs }
fn main() <Alloc> {
  arr = ["a", "b"]
  _ = take_list(arr)
}
"#,
            "takes a list, which it may grow, and this is an array, which has a fixed size",
        ),
        // Slice passed to a `take List[i32]` parameter.
        (
            r#"
fn take_ints(xs: take List[i32]) -> List[i32] { xs }
fn main() {
  sl: Slice[i32] = [1, 2]
  _ = take_ints(sl)
}
"#,
            "takes a list, which it may grow, and this is a slice, which cannot change",
        ),
        // Text passed to a `take List[u8]` parameter.
        (
            r#"
fn take_bytes(xs: take List[u8]) -> List[u8] { xs }
fn main() {
  t = "abc"
  _ = take_bytes(t)
}
"#,
            "takes a list, which it may grow, and this is a text, which cannot change",
        ),
    ];
    for (src, expected_msg) in take_list_bad_cases {
        let errs = check(src.as_bytes()).expect_err(&format!(
            "expected compile-time refusal for:\n{src}"
        ));
        assert!(
            errs.iter().any(|e| e.message.contains(expected_msg)),
            "expected error containing {expected_msg:?} for:\n{src}\ngot: {errs:?}"
        );
    }

    // Lent `List[str]` accepts a fixed-size `[2]str` array, and lent `List[u8]` accepts `str`.
    let ok_lent = r#"
use std.console (Console, print)

fn show_first(xs: List[str]) <Console> {
  if xs.size > 0 {
    print(xs[0])
  }
}

fn show_len(xs: List[u8]) <Console, Alloc> {
  print("{xs.size}")
}

fn main() <Console, Alloc> {
  arr = ["ok-a", "ok-b"]
  show_first(arr)
  show_len("abc")
}
"#;
    assert_eq!(run_poisoned(ok_lent), says(&["ok-a", "3"]));
}

fn unboxed_large_owned_struct_by_value_on_runnable_targets() {
    for (n_str, n_opt, n_list) in [(22, 12, 6), (28, 14, 8)] {
        let src = large_owned_struct_program(n_str, n_opt, n_list);
        let expected = run_poisoned(&src);
        for target in targets::runnable() {
            targets::runs_as(src.as_bytes(), target, &expected);
        }
        for target in targets::buildable() {
            targets::build(src.as_bytes(), target)
                .unwrap_or_else(|e| panic!("build failed for target {target:?}: {e:?}"));
        }
    }
}

fn auto_boxed_large_owned_struct_by_value_on_runnable_targets() {
    let src = large_owned_struct_program(32, 16, 8);
    let expected = run_poisoned(&src);
    for target in targets::runnable() {
        targets::runs_as(src.as_bytes(), target, &expected);
    }
    for target in targets::buildable() {
        targets::build(src.as_bytes(), target)
            .unwrap_or_else(|e| panic!("build failed for target {target:?}: {e:?}"));
    }
}
