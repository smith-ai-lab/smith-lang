//! A trait's function with a bounded generic `impl` for a tuple, an `Option`,
//! a struct, a type alias of a struct, and a `List` compiles and gives the same
//! result whether its argument is written as a literal or through a name.

use smith::lower;
use smith::scalar;

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[(
    "a_bounded_generic_impl_gives_the_same_result_for_a_literal_and_a_name",
    a_bounded_generic_impl_gives_the_same_result_for_a_literal_and_a_name,
)];

#[derive(Clone, Copy, Debug)]
enum Shape {
    Tuple,
    Option,
    Struct,
    Alias,
    List,
}

#[derive(Clone, Copy, Debug)]
enum Inner {
    Byte,
    Str,
}

#[derive(Debug)]
struct Case {
    shape: Shape,
    inner: Inner,
    flag: bool,
}

impl Inner {
    fn ty(self) -> &'static str {
        match self {
            Inner::Byte => "Byte",
            Inner::Str => "str",
        }
    }

    fn setup(self) -> &'static str {
        match self {
            Inner::Byte => "  v: Byte = 3\n",
            Inner::Str => "  v = \"hi\"\n",
        }
    }

    fn value(self) -> u64 {
        match self {
            Inner::Byte => 1,
            Inner::Str => 2,
        }
    }
}

fn gen_case(g: &mut Gen) -> Case {
    let shapes = [
        Shape::Tuple,
        Shape::Option,
        Shape::Struct,
        Shape::Alias,
        Shape::List,
    ];
    let inners = [Inner::Byte, Inner::Str];
    Case {
        shape: *g.pick(&shapes),
        inner: *g.pick(&inners),
        flag: g.one_in(2),
    }
}

fn printed(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    String::from_utf8(scalar::run(&program).stdout).expect("text")
}

fn program(case: &Case, through_name: bool) -> (String, u64) {
    let inner = case.inner.ty();
    let setup = case.inner.setup();
    let expected_inner = case.inner.value();

    let (decls, impl_def, call_literal, call_named, expected) = match case.shape {
        Shape::Tuple => {
            let b = if case.flag { "true" } else { "false" };
            (
                String::new(),
                "impl[T: Pick] Pick[(T, bool)] {\n  fn pick(x: (T, bool)) -> Nat {\n    (a, flag) = x\n    if flag { pick(a) } else { 0 }\n  }\n}\n",
                format!("  print(\"{{pick((v, {b}))}}\")\n"),
                format!("  arg: ({inner}, bool) = (v, {b})\n  print(\"{{pick(arg)}}\")\n"),
                if case.flag { expected_inner } else { 0 },
            )
        }
        Shape::Option => (
            String::new(),
            "impl[T: Pick] Pick[Option[T]] {\n  fn pick(x: Option[T]) -> Nat {\n    match x {\n      .some(a) { pick(a) }\n      .none { 0 }\n    }\n  }\n}\n",
            "  print(\"{pick(Option.some(v))}\")\n".to_string(),
            format!("  arg: Option[{inner}] = .some(v)\n  print(\"{{pick(arg)}}\")\n"),
            expected_inner,
        ),
        Shape::Struct => (
            "struct Box[T] {\n  item: T\n}\n\n".to_string(),
            "impl[T: Pick] Pick[Box[T]] {\n  fn pick(x: Box[T]) -> Nat { pick(x.item) }\n}\n",
            "  print(\"{pick(Box(item: v))}\")\n".to_string(),
            format!("  arg: Box[{inner}] = Box(item: v)\n  print(\"{{pick(arg)}}\")\n"),
            expected_inner,
        ),
        Shape::Alias => (
            "struct Box[T] {\n  item: T\n}\n\ntype Alias[T] = Box[T]\n\n".to_string(),
            "impl[T: Pick] Pick[Alias[T]] {\n  fn pick(x: Alias[T]) -> Nat { pick(x.item) }\n}\n",
            "  print(\"{pick(Box(item: v))}\")\n".to_string(),
            format!("  arg: Box[{inner}] = Box(item: v)\n  print(\"{{pick(arg)}}\")\n"),
            expected_inner,
        ),
        Shape::List => {
            let (items, expected) = if case.flag {
                ("[v]", expected_inner)
            } else {
                ("[]", 0)
            };
            (
                format!("fn of_list(xs: take List[{inner}]) -> List[{inner}] {{ xs }}\n\n"),
                "impl[T: Pick] Pick[List[T]] {\n  fn pick(x: List[T]) -> Nat {\n    if x.size > 0 { pick(x[0]) } else { 0 }\n  }\n}\n",
                format!("  print(\"{{pick(of_list({items}))}}\")\n"),
                format!("  arg: List[{inner}] = {items}\n  print(\"{{pick(arg)}}\")\n"),
                expected,
            )
        }
    };

    let body = if through_name {
        call_named
    } else {
        call_literal
    };
    let source = format!(
        "use std.console (console, print)\n\n\
{decls}\
trait Pick[T] {{\n  fn pick(x: T) -> Nat\n}}\n\n\
impl Pick[Byte] {{\n  fn pick(x: Byte) -> Nat {{ 1 }}\n}}\n\n\
impl Pick[str] {{\n  fn pick(x: str) -> Nat {{ 2 }}\n}}\n\n\
{impl_def}\n\
fn main() <console, alloc> {{\n\
{setup}\
{body}\
}}\n"
    );
    (source, expected)
}

fn a_bounded_generic_impl_gives_the_same_result_for_a_literal_and_a_name() {
    generate::check(91332, 16, gen_case, |case| {
        let (literal_src, expected) = program(case, false);
        let (named_src, _) = program(case, true);
        let expected_out = format!("{expected}\n");
        let literal_out = printed(&literal_src);
        let named_out = printed(&named_src);
        assert_eq!(literal_out, expected_out, "literal for {case:?}");
        assert_eq!(named_out, expected_out, "named for {case:?}");
        assert_eq!(literal_out, named_out, "literal vs named for {case:?}");
    });
}
