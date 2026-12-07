//! Of two impls that both fit a use, the one for fewer types is used, chosen
//! at the concrete type and not inside a generic function. Two that fit and
//! neither stands for the other are refused.

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};

use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "of_the_impls_that_fit_a_use_the_one_for_the_fewest_types_is_the_one_used",
        of_the_impls_that_fit_a_use_the_one_for_the_fewest_types_is_the_one_used,
    ),
    (
        "a_generic_function_uses_the_impl_of_the_type_it_is_called_with",
        a_generic_function_uses_the_impl_of_the_type_it_is_called_with,
    ),
    (
        "two_impls_that_fit_with_neither_for_fewer_types_are_refused",
        two_impls_that_fit_with_neither_for_fewer_types_are_refused,
    ),
    (
        "bound_specialization_picks_strictly_stronger_bounds",
        bound_specialization_picks_strictly_stronger_bounds,
    ),
    (
        "bound_specialization_with_parameterized_bounds_and_nested_generic_types",
        bound_specialization_with_parameterized_bounds_and_nested_generic_types,
    ),
    (
        "incomparable_bounds_refused_unless_resolved_by_diamond_impl",
        incomparable_bounds_refused_unless_resolved_by_diamond_impl,
    ),
    (
        "duplicate_impl_with_same_type_shape_and_bounds_is_refused",
        duplicate_impl_with_same_type_shape_and_bounds_is_refused,
    ),
    (
        "bound_specialization_picks_copy_impl_for_copy_and_fallback_for_non_copy",
        bound_specialization_picks_copy_impl_for_copy_and_fallback_for_non_copy,
    ),
];

pub const MACHINE: &[Test] = &[(
    "bound_specialization_matches_between_evaluator_and_native",
    bound_specialization_matches_between_evaluator_and_native,
)];

fn printed(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    String::from_utf8(scalar::run(&program).stdout).expect("text")
}

/// The impls a generated program writes, from the most general to the most
/// specific of a chain: `T`, `P`, `List[T]`, and `List[P]`.
const IMPLS: [(&str, &str); 4] = [
    ("[T] R[T]", "any"),
    ("R[P]", "p"),
    ("[T] R[List[T]]", "list"),
    ("R[List[P]]", "list of p"),
];

/// The impls, by their place in `IMPLS`, that fit each type that is asked
/// about, from the most general: `P`, `str`, `List[str]`, and `List[P]`.
const FITS: [(&str, &[usize]); 4] = [
    ("P(a: \"a\")", &[0, 1]),
    ("\"a\"", &[0]),
    ("strs", &[0, 2]),
    ("ps", &[0, 2, 3]),
];

fn of_the_impls_that_fit_a_use_the_one_for_the_fewest_types_is_the_one_used() {
    let sets = |g: &mut Gen| (0..4).map(|_| g.one_in(2)).collect::<Vec<bool>>();
    generate::check(8401, 6, sets, |written| {
        let mut source = String::from(
            "use std.console (Console, print)\n\ntrait R[T] {\n  fn r(x: T) -> str\n}\n\nstruct P {\n  a: str\n}\n\n",
        );
        for (i, (head, said)) in IMPLS.iter().enumerate() {
            if written[i] {
                let (generics, rest) = match head.strip_prefix("[T] ") {
                    Some(rest) => ("[T]", rest),
                    None => ("", *head),
                };
                let ty = &rest[2..rest.len() - 1];
                source += &format!(
                    "impl{generics} R[{ty}] {{\n  fn r(x: {ty}) -> str {{ \"{said}\" }}\n}}\n\n"
                );
            }
        }
        source += "fn main() <Console, Alloc> {\n  strs: List[str] = []\n  ps: List[P] = []\n";
        let mut expected = String::new();
        for (value, fits) in FITS {
            // The impl for fewest types is the last of the chain that is written.
            let used = fits.iter().rev().find(|&&i| written[i]);
            if let Some(&i) = used {
                source += &format!("  print(R[{}].r({value}))\n", ty_of(value));
                expected += &format!("{}\n", IMPLS[i].1);
            }
        }
        source += "}\n";
        assert_eq!(printed(&source), expected, "for\n{source}");
    });
}

fn ty_of(value: &str) -> &'static str {
    match value {
        "strs" => "List[str]",
        "ps" => "List[P]",
        "\"a\"" => "str",
        _ => "P",
    }
}

fn a_generic_function_uses_the_impl_of_the_type_it_is_called_with() {
    let source = "use std.console (Console, print)\nuse std.serialize (Serialize)\n\n\
trait Respond[T] {\n  fn respond(value: T) -> str\n}\n\n\
impl[T] Respond[T]\n  requires Serialize[T]\n{\n  fn respond(value: T) -> str { \"json\" }\n}\n\n\
struct Page {\n  title: str\n}\n\nstruct Plain {\n  title: str\n}\n\n\
impl Respond[Page] {\n  fn respond(value: Page) -> str { \"page\" }\n}\n\n\
fn send[T](x: T) -> str\n  requires Serialize[T]\n{\n  Respond[T].respond(x)\n}\n\n\
fn main() <Console> {\n  print(send(Page(title: \"a\")))\n  print(send(Plain(title: \"a\")))\n}\n";
    assert_eq!(printed(source), "page\njson\n");
}

fn two_impls_that_fit_with_neither_for_fewer_types_are_refused() {
    let source = "use std.console (Console, print)\n\ntrait R[T] {\n  fn r(x: T) -> str\n}\n\nstruct P {\n  a: str\n}\n\n\
impl[T] R[(T, P)] {\n  fn r(x: (T, P)) -> str { \"first\" }\n}\n\n\
impl[U] R[(P, U)] {\n  fn r(x: (P, U)) -> str { \"second\" }\n}\n\n\
fn main() <Console> {\n  print(R[(P, P)].r((P(a: \"a\"), P(a: \"b\"))))\n}\n";
    let errors = check(source.as_bytes()).expect_err("refused");
    assert!(
        errors.iter().any(|e| e.message.contains("already implemented")),
        "{errors:?}"
    );
}

fn bound_specialization_program(fast_first: bool) -> String {
    let base_impl = "impl[T: Base[T]] Work[T] {\n  fn run(x: T) -> str { base(x) }\n}\n\n";
    let fast_impl = "impl[T: Base[T]] Work[T]\n  requires Fast[T]\n{\n  fn run(x: T) -> str { fast(x) }\n}\n\n";
    let impls = if fast_first {
        format!("{fast_impl}{base_impl}")
    } else {
        format!("{base_impl}{fast_impl}")
    };
    format!(
        "use std.console (Console, print)\n\n\
trait Base[T] {{\n  fn base(x: T) -> str\n}}\n\n\
trait Fast[T] {{\n  fn fast(x: T) -> str\n}}\n\n\
trait Work[T] {{\n  fn run(x: T) -> str\n}}\n\n\
{impls}\
struct Slow {{\n  label: str\n}}\n\n\
struct Quick {{\n  label: str\n}}\n\n\
impl Base[Slow] {{\n  fn base(x: Slow) -> str {{ x.label }}\n}}\n\n\
impl Base[Quick] {{\n  fn base(x: Quick) -> str {{ \"slow\" }}\n}}\n\n\
impl Fast[Quick] {{\n  fn fast(x: Quick) -> str {{ x.label }}\n}}\n\n\
fn go[T: Base[T]](x: T) -> str {{\n  Work.run(x)\n}}\n\n\
fn main() <Console> {{\n  print(Work.run(Slow(label: \"base\")))\n  print(Work.run(Quick(label: \"fast\")))\n  print(go(Slow(label: \"gen-base\")))\n  print(go(Quick(label: \"gen-fast\")))\n}}\n"
    )
}

fn bound_specialization_picks_strictly_stronger_bounds() {
    let expected = "base\nfast\ngen-base\ngen-fast\n";
    for fast_first in [false, true] {
        let source = bound_specialization_program(fast_first);
        assert_eq!(printed(&source), expected, "fast_first={fast_first}\n{source}");
    }
}

fn bound_specialization_with_parameterized_bounds_and_nested_generic_types() {
    let source = "use std.console (Console, print)\n\n\
trait Seq[I, out T] {\n  fn pick(x: I) -> T\n}\n\n\
trait DirectAccess[I, out T] {\n  fn jump(x: I) -> T\n}\n\n\
struct Step[I] {\n  inner: I\n}\n\n\
impl[I: Seq[I, T], T] Seq[Step[I], T] {\n  fn pick(x: Step[I]) -> T { Seq.pick(x.inner) }\n}\n\n\
impl[I: Seq[I, T], T] Seq[Step[I], T]\n  requires DirectAccess[I, T]\n{\n  fn pick(x: Step[I]) -> T { DirectAccess.jump(x.inner) }\n}\n\n\
struct Linear {\n  v: str\n}\n\n\
struct Indexed {\n  v: str\n}\n\n\
impl Seq[Linear, str] {\n  fn pick(x: Linear) -> str { x.v }\n}\n\n\
impl Seq[Indexed, str] {\n  fn pick(x: Indexed) -> str { \"linear\" }\n}\n\n\
impl DirectAccess[Indexed, str] {\n  fn jump(x: Indexed) -> str { x.v }\n}\n\n\
fn first_of[I: Seq[I, T], T](x: I) -> T {\n  Seq.pick(x)\n}\n\n\
fn main() <Console> {\n  print(Seq.pick(Step(inner: Linear(v: \"seq\"))))\n  print(Seq.pick(Step(inner: Indexed(v: \"ra\"))))\n  print(first_of(Step(inner: Linear(v: \"g-seq\"))))\n  print(first_of(Step(inner: Indexed(v: \"g-ra\"))))\n}\n";
    assert_eq!(printed(source), "seq\nra\ng-seq\ng-ra\n");
}

fn incomparable_bounds_refused_unless_resolved_by_diamond_impl() {
    let base = "use std.console (Console, print)\n\n\
trait A[T] {\n  fn a(x: T) -> str\n}\n\n\
trait B[T] {\n  fn b(x: T) -> str\n}\n\n\
trait Work[T] {\n  fn run(x: T) -> str\n}\n\n\
impl[T: A[T]] Work[T] {\n  fn run(x: T) -> str { a(x) }\n}\n\n\
impl[T: B[T]] Work[T] {\n  fn run(x: T) -> str { b(x) }\n}\n\n\
struct OnlyA { v: str }\n\
struct OnlyB { v: str }\n\
struct Both { v: str }\n\n\
impl A[OnlyA] { fn a(x: OnlyA) -> str { x.v } }\n\
impl B[OnlyB] { fn b(x: OnlyB) -> str { x.v } }\n\
impl A[Both] { fn a(x: Both) -> str { \"from-a\" } }\n\
impl B[Both] { fn b(x: Both) -> str { \"from-b\" } }\n\n\
fn go[T: A[T]](x: T) -> str { Work.run(x) }\n\n";

    // Direct call on Both is refused as ambiguous.
    let direct_ambiguous = format!(
        "{base}fn main() <Console> {{\n  print(Work.run(Both(v: \"x\")))\n}}\n"
    );
    let errors = check(direct_ambiguous.as_bytes()).expect_err("ambiguous direct");
    assert!(
        errors.iter().any(|e| e.message.contains("both fit this use")),
        "{errors:?}"
    );

    // Generic pass-through call on Both is also refused as ambiguous.
    let generic_ambiguous = format!(
        "{base}fn main() <Console> {{\n  print(go(Both(v: \"x\")))\n}}\n"
    );
    let errors = check(generic_ambiguous.as_bytes()).expect_err("ambiguous generic");
    assert!(
        errors.iter().any(|e| e.message.contains("both fit this use")),
        "{errors:?}"
    );

    // Adding a more specific impl with both A and B resolves the diamond.
    let resolved = format!(
        "{base}impl[T: A[T]] Work[T]\n  requires B[T]\n{{\n  fn run(x: T) -> str {{ \"both\" }}\n}}\n\n\
fn main() <Console> {{\n  print(Work.run(OnlyA(v: \"a\")))\n  print(Work.run(OnlyB(v: \"b\")))\n  print(Work.run(Both(v: \"x\")))\n  print(go(Both(v: \"x\")))\n}}\n"
    );
    assert_eq!(printed(&resolved), "a\nb\nboth\nboth\n");
}

fn duplicate_impl_with_same_type_shape_and_bounds_is_refused() {
    let source = "use std.console (Console, print)\n\n\
trait Base[T] {\n  fn base(x: T) -> str\n}\n\n\
trait Work[T] {\n  fn run(x: T) -> str\n}\n\n\
struct S { v: str }\n\
impl Base[S] { fn base(x: S) -> str { x.v } }\n\n\
impl[T: Base[T]] Work[T] {\n  fn run(x: T) -> str { base(x) }\n}\n\n\
impl[U] Work[U]\n  requires Base[U]\n{\n  fn run(x: U) -> str { base(x) }\n}\n\n\
fn main() <Console> {\n  print(Work.run(S(v: \"a\")))\n}\n";
    let errors = check(source.as_bytes()).expect_err("duplicate impl");
    assert!(
        errors.iter().any(|e| e.message.contains("already implemented")),
        "{errors:?}"
    );
}

fn bound_specialization_matches_between_evaluator_and_native() {
    let source = bound_specialization_program(false);
    let outcome = scalar::Outcome {
        stdout: b"base\nfast\ngen-base\ngen-fast\n".to_vec(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}

fn bound_specialization_picks_copy_impl_for_copy_and_fallback_for_non_copy() {
    let source = "use std.console (Console, print)\n\n\
trait Work[T] {\n  fn run(x: T) -> str\n}\n\n\
impl[T] Work[T] {\n  fn run(x: T) -> str { \"any\" }\n}\n\n\
impl[T: Copy] Work[T] {\n  fn run(x: T) -> str { \"copy\" }\n}\n\n\
struct Key {\n  secret: u64\n}\n\n\
without Copy for Key\n\n\
fn go[T](x: T) -> str {\n  Work.run(x)\n}\n\n\
fn main() <Console, Alloc> {\n  n: u64 = 1\n  k = Key(secret: 7)\n  xs: List[u64] = [1, 2]\n  print(Work.run(n))\n  print(Work.run(k))\n  print(Work.run(xs))\n  print(go(n))\n  print(go(k))\n  print(go(xs))\n}\n";
    assert_eq!(printed(source), "copy\nany\nany\ncopy\nany\nany\n");
}
