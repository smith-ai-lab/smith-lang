//! Slicing a `List[T]` with `xs[..]`, `xs[a..]`, `xs[..b]`, and `xs[a..b]`
//! produces a borrowed `Slice[T]` without consuming `xs`, compiles iff `arith`
//! proves `0 <= a <= b <= xs.size`, and prevents mutating or moving `xs` while
//! a derived slice is still live.

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::lists::header;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "list_slice_forms_produce_expected_slices_and_leave_list_usable",
        list_slice_forms_produce_expected_slices_and_leave_list_usable,
    ),
    (
        "fs_read_all_sliced_into_text_from_utf8_without_freeze",
        fs_read_all_sliced_into_text_from_utf8_without_freeze,
    ),
    (
        "list_slice_compiles_iff_arith_proves_bounds_in_range",
        list_slice_compiles_iff_arith_proves_bounds_in_range,
    ),
    (
        "list_slice_borrowing_prevents_mutation_or_move_while_live_and_allows_after_last_use",
        list_slice_borrowing_prevents_mutation_or_move_while_live_and_allows_after_last_use,
    ),
    (
        "list_slice_evaluates_at_comptime",
        list_slice_evaluates_at_comptime,
    ),
];

pub const MACHINE: &[Test] = &[(
    "every_executable_matches_evaluator_for_list_slicing",
    every_executable_matches_evaluator_for_list_slicing,
)];

const ELEMS: &[&str] = &["Byte", "u32", "u64"];

fn lowered(source: &str) -> scalar::Program {
    lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"))
}

/// `xs[1..3]`, `xs[..]`, `xs[..2]`, `xs[2..]`, sub-slicing, and `copy(xs[1..3])`
/// produce the expected `Slice` elements while leaving `xs` usable afterward.
fn list_slice_forms_produce_expected_slices_and_leave_list_usable() {
    let source = "use std.console (Console, print)
use std.int (wrapping_add)
use std.list (copy)

fn total(xs: List[u64]) -> u64 {
  mut sum: u64 = 0
  loop v in xs { sum = wrapping_add(sum, v) }
  sum
}

fn main() <Console, Alloc> {
  xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  all = xs[..]
  head = xs[..2]
  tail = xs[2..]
  sub = s[0..1]
  copied = copy(xs[1..3])
  mut loop_sum: u64 = 0
  loop v in xs[1..3] { loop_sum = wrapping_add(loop_sum, v) }
  print(\"{s} {all} {head} {tail} {sub} {copied} {loop_sum} {total(xs)} {xs.size}\")
}
";
    let out = scalar::run(&lowered(source));
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[2, 3] [1, 2, 3, 4] [1, 2] [3, 4] [2] [2, 3] 5 10 4\n"
    );
}

/// `match fs.read_all(path) { .ok(bytes) { text.from_utf8(bytes[..]) } ... }`
/// compiles and runs without `freeze(take bytes)`.
fn fs_read_all_sliced_into_text_from_utf8_without_freeze() {
    let source = "use std.console (Console, print)
use std.fs as fs
use std.text as text

fn read_utf8(path: str) -> Result[str, str] <fs.Fs, Alloc> {
  match fs.read_all(path) {
    .ok(bytes) {
      match text.from_utf8(bytes[..]) {
        .ok(s) { .ok(s) }
        .err(_) { .err(\"utf8\") }
      }
    }
    .err(_) { .err(\"io\") }
  }
}

fn main() <Console, Alloc> {
  with fs.memory([])
  _ = fs.write_all(\"m/hello\", \"hello smith\")
  match read_utf8(\"m/hello\") {
    .ok(s) { print(\"{s}\") }
    .err(e) { print(\"err {e}\") }
  }
}
";
    let out = scalar::run(&lowered(source));
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hello smith\n");
}

#[derive(Clone, Copy, Debug)]
enum Ends {
    Both,
    Start,
    End,
    Full,
}

/// For generated lists and bounds, `xs[a..b]` (and short forms) compiles iff
/// `arith` proves `0 <= a <= b <= xs.size`, and refuses unproven or negative
/// bounds with a proof error.
fn list_slice_compiles_iff_arith_proves_bounds_in_range() {
    generate::check(
        4601,
        24,
        |g: &mut Gen| {
            let ends = *g.pick(&[Ends::Both, Ends::Start, Ends::End, Ends::Full]);
            let elem = g.below(ELEMS.len());
            let n = g.below(7);
            let items: Vec<u64> = (0..n).map(|_| g.below(50) as u64).collect();
            let a = g.below(n + 3);
            let b = g.below(n + 3);
            (ends, elem, items, a, b)
        },
        |(ends, elem, items, a, b)| {
            let t = ELEMS[*elem];
            let n = items.len();
            let (lo, hi, slice_expr) = match ends {
                Ends::Both => (*a, *b, format!("xs[{a}..{b}]")),
                Ends::Start => (0, *b, format!("xs[..{b}]")),
                Ends::End => (*a, n, format!("xs[{a}..]")),
                Ends::Full => (0, n, "xs[..]".to_string()),
            };
            let valid = lo <= hi && hi <= n;
            let written: Vec<String> = items.iter().map(u64::to_string).collect();
            let uses = header(&[("std.console", &["Console", "print"])], t);
            let source = format!(
                "{uses}fn main() <Console, Alloc> {{
  xs: List[{t}] = [{}]
  s = {slice_expr}
  print(\"{{s.size}}\")
  loop v in s {{ print(\"{{v}}\") }}
}}
",
                written.join(", ")
            );
            if valid {
                let out = scalar::run(&lowered(&source));
                let mut expected = format!("{}\n", hi - lo);
                for v in &items[lo..hi] {
                    expected.push_str(&format!("{v}\n"));
                }
                assert_eq!(out.stdout, expected.into_bytes(), "for {source}");
            } else {
                let errors = check(source.as_bytes()).expect_err("out-of-bounds slice must fail");
                assert!(
                    errors
                        .iter()
                        .any(|e| e.message.contains("xs") && e.message.contains("<=")),
                    "{errors:?} for {source}"
                );
            }
        },
    );

    // Unproven dynamic bounds are refused, and proven dynamic bounds compile.
    let dynamic_refused = "fn cut(xs: List[u64], a: Nat, b: Nat) -> u64 {
  s = xs[a..b]
  s.size
}
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3]
  _ = cut(xs, 1, 2)
}
";
    let errors = check(dynamic_refused.as_bytes()).expect_err("unproven dynamic bounds");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("xs") && e.message.contains("<=")),
        "{errors:?}"
    );

    let dynamic_proven = "fn cut(xs: List[u64], a: Nat, b: Nat) -> u64
  requires a <= b and b <= xs.size
{
  s = xs[a..b]
  s.size
}
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3]
  _ = cut(xs, 1, 2)
}
";
    check(dynamic_proven.as_bytes()).expect("proven dynamic bounds should compile");

    // Negative bound (`i64` without `>= 0`) is refused.
    let negative_refused = "fn cut(xs: List[u64], a: i64, b: Nat) -> u64
  requires b <= xs.size
{
  s = xs[a..b]
  s.size
}
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3]
  _ = cut(xs, 0, 2)
}
";
    let errors = check(negative_refused.as_bytes()).expect_err("unproven non-negative bound");
    assert!(
        errors.iter().any(|e| e.message.contains("`a >= 0`")),
        "{errors:?}"
    );
}

/// Borrowing rules prevent mutating or moving `xs` while a derived slice is
/// still live, prevent returning a slice of a lent/`mut` list, and allow
/// mutating/moving `xs` after the last use of the slice.
fn list_slice_borrowing_prevents_mutation_or_move_while_live_and_allows_after_last_use() {
    let refused_cases: &[(&str, &str)] = &[
        (
            "push while slice is live",
            "use std.list (push)
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  push(mut xs, 5)
  _ = s[0]
}
",
        ),
        (
            "element assign while slice is live",
            "fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  xs[1] = 99
  _ = s[0]
}
",
        ),
        (
            "reassign mut list while slice is live",
            "fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  xs = [9, 8]
  _ = s[0]
}
",
        ),
        (
            "move list to binding while slice is live",
            "fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  ys = xs
  _ = s[0]
  _ = ys.size
}
",
        ),
        (
            "freeze list while slice is live",
            "use std.list (freeze)
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  f = freeze(take xs)
  _ = s[0]
  _ = f.size
}
",
        ),
        (
            "transitive sub-slice invalidated by push",
            "use std.list (push)
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  s2 = s[0..1]
  push(mut xs, 5)
  _ = s2[0]
}
",
        ),
        (
            "slice stored in tuple invalidated by push",
            "use std.list (push)
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  p = (xs[1..3], 42)
  push(mut xs, 5)
  (a, _) = p
  _ = a.size
}
",
        ),
        (
            "slice stored in struct invalidated by push",
            "use std.list (push)
struct View {
  s: Slice[u64]
}
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  v = View(s: xs[1..3])
  push(mut xs, 5)
  _ = v.s.size
}
",
        ),
        (
            "loop back-edge invalidates outer slice",
            "use std.list (push)
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  loop i in 0..2 {
    _ = s[0]
    push(mut xs, i)
  }
}
",
        ),
        (
            "mutating list while looping over its slice",
            "use std.list (push)
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  loop v in xs[1..3] {
    push(mut xs, v)
  }
}
",
        ),
        (
            "same-call aliasing of slice and mut list",
            "use std.list (push)
fn mix(s: Slice[u64], xs: mut List[u64]) -> u64 <Alloc> {
  push(mut xs, 9)
  s.size
}
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  _ = mix(xs[1..3], mut xs)
}
",
        ),
        (
            "returning slice of lent list parameter",
            "fn bad(xs: List[u64]) -> Slice[u64]
  requires xs.size >= 2
{
  xs[..2]
}
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3]
  _ = bad(xs)
}
",
        ),
        (
            "returning slice of mut list parameter",
            "fn bad(xs: mut List[u64]) -> Slice[u64]
  requires xs.size >= 2
{
  xs[..2]
}
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3]
  _ = bad(mut xs)
}
",
        ),
        (
            "returning closure capturing slice of lent list",
            "fn bad(xs: List[u64]) -> fn(u64) -> u64
  requires xs.size >= 2
{
  s = xs[..2]
  fn(_: u64) -> u64 { s.size }
}
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3]
  _ = bad(xs)
}
",
        ),
        (
            "closure capturing slice stored in struct invalidated by push",
            "use std.list (push)
struct Holder {
  f: fn(u64) -> u64
}
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  h = Holder(f: fn(_: u64) -> u64 { s.size })
  push(mut xs, 5)
  g = h.f
  _ = g(0)
}
",
        ),
        (
            "closure capturing slice bound to name invalidated by push",
            "use std.list (push)
fn main() <Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  g = fn(_: u64) -> u64 { s.size }
  push(mut xs, 5)
  _ = g(0)
}
",
        ),
        (
            "same-call aliasing with list moved into struct",
            "struct Box {
  list: List[u64]
}
fn mix(s: Slice[u64], b: take Box) -> u64 {
  _ = b.list.size
  s.size
}
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3, 4]
  _ = mix(xs[1..3], Box(list: xs))
}
",
        ),
        (
            "same-call aliasing with list moved into tuple",
            "fn mix(s: Slice[u64], p: take (List[u64], u64)) -> u64 {
  (l, _) = p
  _ = l.size
  s.size
}
fn main() <Alloc> {
  xs: List[u64] = [1, 2, 3, 4]
  _ = mix(xs[1..3], (xs, 1))
}
",
        ),
    ];

    for (label, source) in refused_cases {
        let errors = check(source.as_bytes()).err().unwrap_or_default();
        assert!(
            !errors.is_empty() && errors.iter().any(|e| e.message.contains("xs")),
            "expected borrow error mentioning `xs` for {label}, got {errors:?}"
        );
    }

    let container_refused_cases: &[(&str, &str, &str)] = &[
        (
            "push to outer list while slice of indexed inner list is live",
            "xss",
            "use std.list (push)
fn main() <Alloc> {
  mut xss: List[List[u64]] = [[1, 2, 3]]
  s = xss[0][..]
  push(mut xss, [4, 5])
  _ = s.size
}
",
        ),
        (
            "assign outer list element while slice of indexed inner list is live",
            "xss",
            "fn main() <Alloc> {
  mut xss: List[List[u64]] = [[1, 2, 3]]
  s = xss[0][..]
  xss[0] = [4, 5]
  _ = s.size
}
",
        ),
        (
            "returning slice of indexed inner list of lent parameter",
            "xss",
            "fn bad(xss: List[List[u64]]) -> Slice[u64]
  requires xss.size >= 1
{
  xss[0][..]
}
fn main() <Alloc> {
  xss: List[List[u64]] = [[1, 2, 3]]
  _ = bad(xss)
}
",
        ),
        (
            "aliased loop element field slice invalidated by pushing to container field",
            "a",
            "use std.list (push)
struct Box {
  xs: List[u64]
}
struct Arena {
  boxes: List[Box]
}
fn main() <Alloc> {
  mut a = Arena(boxes: [Box(xs: [1, 2, 3])])
  mut escaped: Slice[u64] = []
  loop b in a.boxes {
    escaped = b.xs[..]
  }
  push(mut a.boxes, Box(xs: [4, 5]))
  _ = escaped.size
}
",
        ),
    ];

    for (label, expected_name, source) in container_refused_cases {
        let errors = check(source.as_bytes()).err().unwrap_or_default();
        assert!(
            !errors.is_empty() && errors.iter().any(|e| e.message.contains(expected_name)),
            "expected borrow error mentioning `{expected_name}` for {label}, got {errors:?}"
        );
    }

    // Allowed cases: mutation/move after last use, simultaneous reads, rebinding.
    let allowed = "use std.console (Console, print)
use std.list (freeze, push)

fn main() <Console, Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s1 = xs[..2]
  s2 = xs[2..]
  first = s1[0] + s2[0] + xs[0]
  push(mut xs, 5)
  mut v1: u64 = 0
  mut v2: u64 = 0
  if xs.size >= 5 {
    xs[1] = 20
    if xs.size >= 3 {
      mut r = xs[1..3]
      v1 = r[0]
      push(mut xs, 6)
      if xs.size >= 6 {
        r = xs[4..6]
        v2 = r[1]
      }
    }
  }
  loop i in 0..2 {
    fresh = xs[..]
    _ = fresh.size
    push(mut xs, i)
  }
  f = freeze(take xs)
  print(\"{first} {v1} {v2} {f.size}\")
}
";
    let out = scalar::run(&lowered(allowed));
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "5 20 6 8\n");
}

/// Slicing a `List[T]` works in comptime top-level value evaluation.
fn list_slice_evaluates_at_comptime() {
    let source = "use std.console (Console, print)
use std.int (wrapping_add)

fn sum_middle() -> u64 <Alloc> {
  xs: List[u64] = [10, 20, 30, 40]
  s = xs[1..3]
  wrapping_add(s[0], s[1])
}

MIDDLE: u64 = sum_middle()

fn main() <Console> {
  print(\"{MIDDLE}\")
}
";
    let out = scalar::run(&lowered(source));
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "50\n");
}

/// Native executables agree with the evaluator on `List[T]` slicing.
fn every_executable_matches_evaluator_for_list_slicing() {
    let source = "use std.console (Console, print)
use std.list (push)

fn main() <Console, Alloc> {
  mut xs: List[u64] = [1, 2, 3, 4]
  s = xs[1..3]
  all = xs[..]
  a = s[0] + s[1] + all.size
  push(mut xs, 5)
  if xs.size >= 5 {
    tail = xs[3..]
    print(\"{a} {tail[0]} {tail[1]}\")
  }
}
";
    let program = lowered(source);
    let expected = scalar::run(&program);
    assert_eq!(expected.stdout, b"9 4 5\n");
    for target in runnable() {
        runs_as(source.as_bytes(), target, &expected);
    }
}
