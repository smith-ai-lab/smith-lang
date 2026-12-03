//! `type NAME = TYPE` names a type, and the name is the same type as what it
//! names: a program written with aliases builds the bytes of the program with
//! each alias written out, an alias that names itself is refused with its
//! chain, a use with the wrong number of type arguments is refused with the
//! count, and an alias is exported and imported as a struct is.

use smith::{Project, compile, compile_project_timed};

use crate::Test;
use crate::generate::{self, Gen};
use crate::programs::with_imports;
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "a_program_written_with_aliases_builds_the_bytes_of_the_same_program_written_out",
        a_program_written_with_aliases_builds_the_bytes_of_the_same_program_written_out,
    ),
    (
        "an_alias_that_names_itself_is_refused_at_its_declaration_with_the_chain",
        an_alias_that_names_itself_is_refused_at_its_declaration_with_the_chain,
    ),
    (
        "a_use_with_the_wrong_number_of_type_arguments_is_refused_with_the_count",
        a_use_with_the_wrong_number_of_type_arguments_is_refused_with_the_count,
    ),
    (
        "an_alias_a_module_makes_pub_is_imported_and_stands_as_what_it_names",
        an_alias_a_module_makes_pub_is_imported_and_stands_as_what_it_names,
    ),
    (
        "an_alias_has_no_impl_of_its_own_and_an_error_names_the_alias",
        an_alias_has_no_impl_of_its_own_and_an_error_names_the_alias,
    ),
    (
        "an_error_names_a_type_as_the_place_that_needs_it_writes_it",
        an_error_names_a_type_as_the_place_that_needs_it_writes_it,
    ),
    (
        "an_error_names_a_field_as_the_struct_writes_it",
        an_error_names_a_field_as_the_struct_writes_it,
    ),
    (
        "without_for_an_alias_is_refused_and_the_dead_code_warning_calls_it_an_alias",
        without_for_an_alias_is_refused_and_the_dead_code_warning_calls_it_an_alias,
    ),
    (
        "a_pub_alias_imported_or_qualified_matches_its_underlying_type",
        a_pub_alias_imported_or_qualified_matches_its_underlying_type,
    ),
    (
        "a_private_alias_is_refused_whether_imported_or_qualified",
        a_private_alias_is_refused_whether_imported_or_qualified,
    ),
    (
        "a_pub_alias_can_name_module_types_private_aliases_and_other_modules",
        a_pub_alias_can_name_module_types_private_aliases_and_other_modules,
    ),
    (
        "a_pub_alias_in_std_and_cyclic_pub_alias_behave_as_specified",
        a_pub_alias_in_std_and_cyclic_pub_alias_behave_as_specified,
    ),
    (
        "pub_type_in_entry_file_and_alias_constructors_enforce_type_arguments",
        pub_type_in_entry_file_and_alias_constructors_enforce_type_arguments,
    ),
];

/// The types an alias may name, with a value of each, and the number of type
/// arguments the alias takes.
const TARGETS: &[(&str, &str)] = &[
    ("0..65536", "80"),
    ("Int", "7"),
    ("(Int, Int)", "(1, 2)"),
    ("str", "\"hi\""),
];

/// A program with aliases of some of `TARGETS` and a function of each.
#[derive(Debug)]
struct Case {
    /// The target each alias names.
    names: Vec<usize>,
}

fn case(g: &mut Gen) -> Case {
    let count = 1 + g.below(3);
    Case {
        names: (0..count).map(|_| g.below(TARGETS.len())).collect(),
    }
}

impl Case {
    /// The program, with each type written as an alias, or out.
    fn source(&self, aliased: bool) -> String {
        let mut text = String::from("use std.console (Console, print)\n\n");
        if aliased {
            for (i, &t) in self.names.iter().enumerate() {
                text += &format!("type A{i} = {}\n", TARGETS[t].0);
            }
            text += "type Pair[T] = (T, T)\n";
            text += "\n";
        }
        let ty = |i: usize| {
            if aliased {
                format!("A{i}")
            } else {
                TARGETS[self.names[i]].0.to_string()
            }
        };
        for i in 0..self.names.len() {
            text += &format!("fn pass{i}(x: {}) -> {} {{ x }}\n", ty(i), ty(i));
        }
        let pair = if aliased { "Pair[Int]" } else { "(Int, Int)" };
        text += &format!("fn twice(p: {pair}) -> {pair} {{ p }}\n\n");
        text += "fn main() <Console, Alloc> {\n";
        for (i, &t) in self.names.iter().enumerate() {
            // A value of the alias is taken where the type is, and back.
            let other = if aliased { TARGETS[t].0.to_string() } else { ty(i) };
            text += &format!("  v{i}: {other} = {}\n  w{i}: {} = pass{i}(v{i})\n", TARGETS[t].1, ty(i));
        }
        text += "  (a, b) = twice((1, 2))\n  print(\"{a} {b}\")\n}\n";
        with_imports(&text)
    }
}

fn a_program_written_with_aliases_builds_the_bytes_of_the_same_program_written_out() {
    generate::check(91, 8, case, |case| {
        let with = compile(case.source(true).as_bytes(), any())
            .unwrap_or_else(|e| panic!("{e:?}\n{}", case.source(true)));
        let out = compile(case.source(false).as_bytes(), any())
            .unwrap_or_else(|e| panic!("{e:?}\n{}", case.source(false)));
        assert!(with == out, "the aliases change the bytes:\n{}", case.source(true));
    });
}

fn messages(source: &str) -> Vec<String> {
    match smith::check(with_imports(source).as_bytes()) {
        Ok(warnings) => warnings.into_iter().map(|w| w.message).collect(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

fn an_alias_that_names_itself_is_refused_at_its_declaration_with_the_chain() {
    generate::check(92, 6, |g| (1 + g.below(3), g.below(2) == 0), |&(length, listed)| {
        let mut text = String::from("use std.console (Console, print)\n\n");
        for i in 0..length {
            let next = format!("A{}", (i + 1) % length);
            // A `List` of it does not make it a type that is held out of line.
            text += &if listed {
                format!("type A{i} = List[{next}]\n")
            } else {
                format!("type A{i} = ({next}, Int)\n")
            };
        }
        text += "\nfn f(a: A0) {}\n\nfn main() <Console> {\n  print(\"x\")\n}\n";
        let found = messages(&text);
        let chain: Vec<String> = (0..=length).map(|i| format!("A{}", i % length)).collect();
        assert!(
            found.iter().any(|m| m.contains(&chain.join(" -> "))),
            "{found:?}"
        );
    });
}

fn a_use_with_the_wrong_number_of_type_arguments_is_refused_with_the_count() {
    generate::check(93, 8, |g| (g.below(4), 1 + g.below(3)), |&(given, takes)| {
        let params: Vec<String> = (0..takes).map(|i| format!("T{i}")).collect();
        let held: Vec<String> = params.clone();
        let args: Vec<&str> = vec!["Int"; given];
        let use_ = if given == 0 { "Many".to_string() } else { format!("Many[{}]", args.join(", ")) };
        let value = vec!["1"; takes + 1].join(", ");
        let text = format!(
            "use std.console (Console, print)\n\ntype Many[{}] = ({}, Int)\n\nfn f(x: {use_}) {{}}\n\nfn main() <Console> {{\n  f(({value}))\n  print(\"x\")\n}}\n",
            params.join(", "),
            held.join(", "),
        );
        let found = messages(&text);
        let wrong = given != takes;
        let said = found.iter().any(|m| m.contains(&format!("`Many` takes {takes} type argument")) && m.contains(&format!("this gives {given}")));
        assert_eq!(said, wrong, "{found:?}");
    });
}

fn an_alias_a_module_makes_pub_is_imported_and_stands_as_what_it_names() {
    let module = "pub type Port = 0..65536\npub type Pair[T] = (T, T)\n";
    let files = |name: &str| (name == "m").then(|| module.to_string());
    let project = Project { files: &files, entry: None };
    let with = "use std.console (Console, print)\nuse m (Pair, Port as P)\n\nfn show(p: P, q: Pair[Int]) -> (P, Pair[Int]) { (p, q) }\n\nfn main() <Console, Alloc> {\n  (a, (b, c)) = show(80, (1, 2))\n  print(\"{a} {b} {c}\")\n}\n";
    let out = "use std.console (Console, print)\n\nfn show(p: 0..65536, q: (Int, Int)) -> (0..65536, (Int, Int)) { (p, q) }\n\nfn main() <Console, Alloc> {\n  (a, (b, c)) = show(80, (1, 2))\n  print(\"{a} {b} {c}\")\n}\n";
    let built = compile_project_timed(
        with.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let plain = compile(out.as_bytes(), any()).expect("the program builds");
    assert!(built == plain, "an imported alias builds other bytes than what it names");
    // A name the module keeps private is not imported.
    let private = |name: &str| (name == "m").then(|| "type Port = 0..65536\n".to_string());
    let project = Project { files: &private, entry: None };
    let refused = compile_project_timed(
        "use std.console (Console, print)\nuse m (Port)\n\nfn main() <Console> {\n  print(\"x\")\n}\n".as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    );
    assert!(refused.is_err(), "a private alias is imported");
}

fn an_alias_has_no_impl_of_its_own_and_an_error_names_the_alias() {
    // An `impl` for the alias is an `impl` for what it names, which has one.
    let twice = messages(
        "use std.console (Console, print)\n\nstruct Dog { n: Int }\ntype Pet = Dog\n\nimpl Fmt[Dog] {\n  fn fmt(value: Dog) -> str <Alloc> { \"dog\" }\n}\nimpl Fmt[Pet] {\n  fn fmt(value: Pet) -> str <Alloc> { \"pet\" }\n}\n\nfn main() <Console, Alloc> {\n  p: Pet = Dog(n: 1)\n  print(\"{p}\")\n}\n",
    );
    assert!(twice.iter().any(|m| m.contains("`Fmt` is already implemented for")), "{twice:?}");
    // The alias is named where the program wrote it.
    let named = messages(
        "use std.console (Console, print)\n\ntype Port = 0..65536\n\nfn main() <Console> {\n  a: Port = 70000\n  print(\"x\")\n}\n",
    );
    assert!(named.iter().any(|m| m.contains("`Port`")), "{named:?}");
    assert!(named.iter().all(|m| !m.contains("u16")), "{named:?}");
}

fn an_error_names_a_type_as_the_place_that_needs_it_writes_it() {
    generate::check(94, 6, |g| (g.below(2) == 0, g.below(2) == 0), |&(alias_first, annotation)| {
        let (a, b) = if alias_first { ("open", "width") } else { ("width", "open") };
        let place = |name: &str| {
            if name == "open" {
                "fn open(p: Port) -> Int { 1 }\n"
            } else {
                "fn width(w: 0..65536) -> Int { 1 }\n"
            }
        };
        let note = if annotation { "  n: Port = \"x\"\n" } else { "" };
        let text = format!(
            "use std.console (Console, print)\n\ntype Port = 0..65536\n\n{}{}\nfn main() <Console> {{\n  open(\"a\")\n  width(\"b\")\n{note}  print(\"x\")\n}}\n",
            place(a),
            place(b),
        );
        let found = messages(&text);
        let needed = |m: &String, ty: &str| m.contains(&format!("where a `{ty}` is needed"));
        // The call that writes the alias says it, and the call that writes the
        // range says the range, in one program.
        assert_eq!(found.iter().filter(|m| needed(m, "Port")).count(), 1 + usize::from(annotation), "{found:?}");
        assert_eq!(found.iter().filter(|m| needed(m, "0..65536")).count(), 1, "{found:?}");
    });
}

fn an_error_names_a_field_as_the_struct_writes_it() {
    generate::check(95, 6, |g| g.below(2) == 0, |&alias_first| {
        let fields = if alias_first {
            "  port: Port\n  width: 0..65536\n"
        } else {
            "  width: 0..65536\n  port: Port\n"
        };
        let text = format!(
            "use std.console (Console, print)\n\ntype Port = 0..65536\n\nstruct Socket {{\n{fields}}}\n\nfn main() <Console> {{\n  s = Socket(port: \"a\", width: \"b\")\n  print(\"x\")\n}}\n"
        );
        let found = messages(&text);
        let needed = |m: &String, ty: &str| m.contains(&format!("where a `{ty}` is needed"));
        assert_eq!(found.iter().filter(|m| needed(m, "Port")).count(), 1, "{found:?}");
        assert_eq!(found.iter().filter(|m| needed(m, "0..65536")).count(), 1, "{found:?}");
    });
}

fn without_for_an_alias_is_refused_and_the_dead_code_warning_calls_it_an_alias() {
    let source = with_imports(
        "use std.console (Console, print)\n\ntype Bytes = List[Byte]\nwithout Copy for Bytes\n\nfn main() <Console> {\n  print(\"x\")\n}\n",
    );
    let errors = smith::check(source.as_bytes()).expect_err("an alias has no `without`");
    assert!(
        errors.iter().any(|e| e.message.contains("`Bytes` is another name for `List[Byte]`")
            && e.fix.as_deref().is_some_and(|f| f.contains("write a `struct`"))),
        "{errors:?}"
    );
    let dead = messages(
        "use std.console (Console, print)\n\ntype Bytes = List[Byte]\n\nfn main() <Console> {\n  print(\"x\")\n}\n",
    );
    assert!(dead.iter().any(|m| m.contains("the alias `Bytes` is dead code")), "{dead:?}");
}

/// How module `b` imports and names a `pub type` from module `a`.
#[derive(Clone, Copy, Debug)]
enum ImportStyle {
    /// `use a (Name)` -> `Name`
    Listed,
    /// `use a (Name as Local)` -> `Local`
    Aliased,
    /// `use a` -> `a.Name`
    Qualified,
    /// `use a as m` -> `m.Name`
    ModuleAliased,
}

const IMPORT_STYLES: &[ImportStyle] = &[
    ImportStyle::Listed,
    ImportStyle::Aliased,
    ImportStyle::Qualified,
    ImportStyle::ModuleAliased,
];

/// Every generic or non-generic `pub type` alias imported via `use a (Name)`,
/// `use a (Name as Local)`, `use a` (`a.Name`), or `use a as m` (`m.Name`)
/// compiles to the same bytes and enforces the same type checks as writing the
/// underlying type directly.
fn a_pub_alias_imported_or_qualified_matches_its_underlying_type() {
    generate::check(
        96,
        12,
        |g| (g.below(TARGETS.len()), IMPORT_STYLES[g.below(IMPORT_STYLES.len())]),
        |&(target, style)| {
            let (ty, val) = TARGETS[target];
            let module = format!(
                "pub type Alias = {ty}\n\
                 pub type Pair[T] = (T, T)\n\
                 pub type Wrap[T] = List[T]\n"
            );
            let files = |name: &str| (name == "a").then(|| module.clone());
            let project = Project { files: &files, entry: None };
            let (use_line, alias_ty, pair_ty, wrap_ty) = match style {
                ImportStyle::Listed => (
                    "use a (Alias, Pair, Wrap)",
                    "Alias",
                    "Pair[Alias]",
                    "Wrap[Alias]",
                ),
                ImportStyle::Aliased => (
                    "use a (Alias as Local, Pair as P, Wrap as W)",
                    "Local",
                    "P[Local]",
                    "W[Local]",
                ),
                ImportStyle::Qualified => (
                    "use a",
                    "a.Alias",
                    "a.Pair[a.Alias]",
                    "a.Wrap[a.Alias]",
                ),
                ImportStyle::ModuleAliased => (
                    "use a as net",
                    "net.Alias",
                    "net.Pair[net.Alias]",
                    "net.Wrap[net.Alias]",
                ),
            };
            let with = format!(
                "use std.console (Console, print)\n{use_line}\n\n\
                 fn pass(x: {alias_ty}) -> {alias_ty} {{ x }}\n\
                 fn twice(p: {pair_ty}) -> ({ty}, {ty}) {{ p }}\n\
                 fn hold(xs: {wrap_ty}) -> Int {{ xs.size }}\n\n\
                 fn main() <Console, Alloc> {{\n  \
                   v: {ty} = {val}\n  \
                   w: {alias_ty} = pass(v)\n  \
                   (x, y) = twice((w, v))\n  \
                   n = hold([x, y])\n  \
                   print(\"{{n}}\")\n\
                 }}\n"
            );
            let plain = format!(
                "use std.console (Console, print)\n\n\
                 fn pass(x: {ty}) -> {ty} {{ x }}\n\
                 fn twice(p: ({ty}, {ty})) -> ({ty}, {ty}) {{ p }}\n\
                 fn hold(xs: List[{ty}]) -> Int {{ xs.size }}\n\n\
                 fn main() <Console, Alloc> {{\n  \
                   v: {ty} = {val}\n  \
                   w: {ty} = pass(v)\n  \
                   (x, y) = twice((w, v))\n  \
                   n = hold([x, y])\n  \
                   print(\"{{n}}\")\n\
                 }}\n"
            );
            let built = compile_project_timed(
                with.as_bytes(),
                &project,
                any(),
                &mut smith::timings::Timings::new(),
            )
            .unwrap_or_else(|e| panic!("{e:?}\n{with}"));
            let direct = compile(plain.as_bytes(), any())
                .unwrap_or_else(|e| panic!("{e:?}\n{plain}"));
            assert!(built == direct, "cross-module alias changed bytes:\n{with}");

            // Wrong type argument count is refused across modules too.
            let wrong_arity_ty = match style {
                ImportStyle::Listed => "Pair[Int, Int]",
                ImportStyle::Aliased => "P[Int, Int]",
                ImportStyle::Qualified => "a.Pair[Int, Int]",
                ImportStyle::ModuleAliased => "net.Pair[Int, Int]",
            };
            let bad_arity = format!(
                "use std.console (Console, print)\n{use_line}\n\n\
                 fn f(p: {wrong_arity_ty}) {{}}\n\n\
                 fn main() <Console> {{\n  f((1, 2))\n  print(\"x\")\n}}\n"
            );
            let err = compile_project_timed(
                bad_arity.as_bytes(),
                &project,
                any(),
                &mut smith::timings::Timings::new(),
            )
            .expect_err("wrong arity on imported generic alias must be refused");
            assert!(
                err.iter().any(|e| e.message.contains("takes 1 type argument")
                    && e.message.contains("gives 2")),
                "{err:?}"
            );
        },
    );
}

/// A non-`pub` `type Secret = 0..10` in module `a` is refused when imported via
/// `use a (Secret)` or referenced as `a.Secret` / `m.Secret`.
fn a_private_alias_is_refused_whether_imported_or_qualified() {
    let module = "type Secret = 0..10\npub type Public = 0..10\n";
    let files = |name: &str| (name == "a").then(|| module.to_string());
    let project = Project { files: &files, entry: None };
    let cases = [
        "use std.console (Console, print)\nuse a (Secret)\n\nfn f(x: Secret) {}\n\nfn main() <Console> {\n  print(\"x\")\n}\n",
        "use std.console (Console, print)\nuse a\n\nfn f(x: a.Secret) {}\n\nfn main() <Console> {\n  print(\"x\")\n}\n",
        "use std.console (Console, print)\nuse a as m\n\nfn f(x: m.Secret) {}\n\nfn main() <Console> {\n  print(\"x\")\n}\n",
    ];
    for source in cases {
        let errors = compile_project_timed(
            source.as_bytes(),
            &project,
            any(),
            &mut smith::timings::Timings::new(),
        )
        .expect_err("a private alias must be refused");
        assert!(
            errors.iter().any(|e| e.message.contains("`Secret`")),
            "expected error mentioning `Secret` for:\n{source}\ngot: {errors:?}"
        );
    }
}

/// A `pub type` alias can reference structs, enums, private aliases, and `pub`
/// aliases from other modules (both listed and qualified), and range checks
/// behave identically to writing the underlying range directly.
fn a_pub_alias_can_name_module_types_private_aliases_and_other_modules() {
    let mod_c = "pub type BasePort = 0..65536\n";
    let mod_d = "pub type RawBase = 0..65536\n";
    let mod_a = "\
        use c (BasePort)\n\
        use d as raw\n\n\
        type PrivateSmall = 0..100\n\
        pub type Small = PrivateSmall\n\
        pub type Port = BasePort\n\
        pub type RawPort = raw.RawBase\n\
        pub struct Point {\n  pub x: Int\n  pub y: Int\n}\n\
        pub type Points = List[Point]\n\
        pub enum Color {\n  red\n  blue\n}\n\
        pub type Hue = Color\n\
        struct Hidden {\n  n: Int\n}\n\
        pub type Handle = Hidden\n\
        pub fn make_handle(n: Int) -> Handle { Hidden(n: n) }\n\
        pub fn read_handle(h: Handle) -> Int { h.n }\n\
        pub fn make_point(x: Int, y: Int) -> Point { Point(x: x, y: y) }\n\
        pub fn make_color() -> Hue { Color.red }\n";
    let files = |name: &str| match name {
        "a" => Some(mod_a.to_string()),
        "c" => Some(mod_c.to_string()),
        "d" => Some(mod_d.to_string()),
        _ => None,
    };
    let project = Project { files: &files, entry: None };
    let main_src = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn check_port(p: a.Port, r: a.RawPort, s: a.Small) -> Int {\n  \
          p + r + s\n\
        }\n\n\
        fn count_points(ps: a.Points) -> Int { ps.size }\n\n\
        fn is_red(h: a.Hue) -> Int {\n  \
          match h {\n    \
            a.Hue.red { 1 }\n    \
            a.Hue.blue { 0 }\n  \
          }\n\
        }\n\n\
        fn main() <Console, Alloc> {\n  \
          p: 0..65536 = 80\n  \
          r: a.RawPort = p\n  \
          s: a.Small = 10\n  \
          ps: a.Points = [a.make_point(1, 2)]\n  \
          h: a.Handle = a.make_handle(7)\n  \
          c: a.Hue = a.Hue.red\n  \
          total = check_port(p, r, s) + count_points(ps) + a.read_handle(h) + is_red(c)\n  \
          print(\"{total}\")\n\
        }\n";
    compile_project_timed(
        main_src.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .unwrap_or_else(|e| panic!("{e:?}\n{main_src}"));

    // Out-of-range value is refused for an imported/qualified `pub type` range alias.
    let overflow = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn main() <Console> {\n  \
          p: a.Port = 70000\n  \
          print(\"x\")\n\
        }\n";
    let err = compile_project_timed(
        overflow.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .expect_err("out-of-range value must be refused for qualified pub type");
    assert!(
        err.iter().any(|e| e.message.contains("`Port`") && e.message.contains("70000")),
        "{err:?}"
    );

    // Calling a non-struct `pub type` alias as if it were a zero-field struct is refused.
    let bad_call = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn main() <Console> {\n  \
          _ = a.Port()\n  \
          print(\"x\")\n\
        }\n";
    let err = compile_project_timed(
        bad_call.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .expect_err("calling a range type alias as a constructor must be refused");
    assert!(
        err.iter().any(|e| e.message.contains("`Port`")),
        "{err:?}"
    );
}

/// `pub type` aliases in `std` work both imported and qualified, and a cyclic
/// `pub type` in an imported module is refused with its cycle chain.
fn a_pub_alias_in_std_and_cyclic_pub_alias_behave_as_specified() {
    let listed = "\
        use std.console (Console, print)\n\
        use std.http2 (Stream)\n\n\
        fn pass(s: Stream) -> 1..2147483648 { s }\n\n\
        fn main() <Console, Alloc> {\n  \
          s: Stream = 3\n  \
          n = pass(s)\n  \
          print(\"{n}\")\n\
        }\n";
    let qualified = "\
        use std.console (Console, print)\n\
        use std.http2\n\n\
        fn pass(s: http2.Stream) -> 1..2147483648 { s }\n\n\
        fn main() <Console, Alloc> {\n  \
          s: http2.Stream = 3\n  \
          n = pass(s)\n  \
          print(\"{n}\")\n\
        }\n";
    let direct = "\
        use std.console (Console, print)\n\n\
        fn pass(s: 1..2147483648) -> 1..2147483648 { s }\n\n\
        fn main() <Console, Alloc> {\n  \
          s: 1..2147483648 = 3\n  \
          n = pass(s)\n  \
          print(\"{n}\")\n\
        }\n";
    let a = compile(listed.as_bytes(), any()).unwrap_or_else(|e| panic!("{e:?}"));
    let b = compile(qualified.as_bytes(), any()).unwrap_or_else(|e| panic!("{e:?}"));
    let c = compile(direct.as_bytes(), any()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(a == c, "std pub type imported changed bytes");
    assert!(b == c, "std pub type qualified changed bytes");

    // Cyclic `pub type` in an imported module is refused with the cycle chain.
    let cyclic_mod = "pub type LoopA = LoopB\ntype LoopB = List[LoopA]\n";
    let files = |name: &str| (name == "a").then(|| cyclic_mod.to_string());
    let project = Project { files: &files, entry: None };
    let use_cyclic = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn f(x: a.LoopA) {}\n\n\
        fn main() <Console> {\n  \
          print(\"x\")\n\
        }\n";
    let err = compile_project_timed(
        use_cyclic.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .expect_err("cyclic pub type in imported module must be refused");
    assert!(
        err.iter().any(|e| e.message.contains("LoopA -> LoopB -> LoopA")),
        "{err:?}"
    );
}

/// A built entry file may write `pub type` alongside `pub fn` and `fn main()`,
/// struct construction through a `pub type` alias works and enforces fixed type
/// arguments, and parameterized enum aliases enforce their type arguments in
/// constructors and match patterns.
fn pub_type_in_entry_file_and_alias_constructors_enforce_type_arguments() {
    // 1. Entry file with `pub type`, `pub fn`, and `fn main()` passes both
    // `check` and `compile`, and another file can import its `pub type`.
    let entry = "\
        use std.console (Console, print)\n\n\
        pub type Id = 0..2_000_000\n\n\
        pub fn solve(x: Id) -> Int { x + 1 }\n\n\
        fn main() <Console, Alloc> {\n  \
          id: Id = 41\n  \
          n = solve(id)\n  \
          print(\"{n}\")\n\
        }\n";
    let warnings = smith::check(entry.as_bytes())
        .unwrap_or_else(|e| panic!("entry file with pub type failed check: {e:?}"));
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    compile(entry.as_bytes(), any())
        .unwrap_or_else(|e| panic!("entry file with pub type failed compile: {e:?}"));

    let files = |name: &str| (name == "day1").then(|| entry.to_string());
    let project = Project { files: &files, entry: None };
    let consumer = "\
        use day1 (Id, solve)\n\
        use std.console (Console, print)\n\n\
        fn main() <Console, Alloc> {\n  \
          x: Id = 41\n  \
          n = solve(x)\n  \
          print(\"{n}\")\n\
        }\n";
    compile_project_timed(
        consumer.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .unwrap_or_else(|e| panic!("importing pub type from entry module failed: {e:?}"));

    // 2. Parameterized enum aliases and struct aliases enforce their type
    // arguments, while non-struct aliases remain uncallable.
    let mod_a = "\
        pub type Port = 0..65536\n\
        pub type IntOpt = Option[Int]\n\
        pub struct Point {\n  pub x: Int\n  pub y: Int\n}\n\
        pub type Pos = Point\n\
        pub struct Box[T] {\n  pub v: T\n}\n\
        pub type IntBox = Box[Int]\n";
    let files = |name: &str| (name == "a").then(|| mod_a.to_string());
    let project = Project { files: &files, entry: None };

    // Valid: Pos(x: 1, y: 2), IntBox(v: 42), IntOpt.some(42), IntOpt.none without annotations.
    let via_aliases = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn unwrap_int(o: Option[Int]) -> Int {\n  \
          match o {\n    \
            a.IntOpt.some(n) { n }\n    \
            a.IntOpt.none { 0 }\n  \
          }\n\
        }\n\n\
        fn main() <Console, Alloc> {\n  \
          p = a.Pos(x: 1, y: 2)\n  \
          b = a.IntBox(v: 42)\n  \
          o1 = a.IntOpt.some(b.v)\n  \
          o2 = a.IntOpt.none\n  \
          total = p.x + p.y + unwrap_int(o1) + unwrap_int(o2)\n  \
          print(\"{total}\")\n\
        }\n";
    let via_direct = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn unwrap_int(o: Option[Int]) -> Int {\n  \
          match o {\n    \
            Option.some(n) { n }\n    \
            Option.none { 0 }\n  \
          }\n\
        }\n\n\
        fn main() <Console, Alloc> {\n  \
          p = a.Point(x: 1, y: 2)\n  \
          b = a.Box(v: 42)\n  \
          o1 = Option.some(b.v)\n  \
          o2: Option[Int] = Option.none\n  \
          total = p.x + p.y + unwrap_int(o1) + unwrap_int(o2)\n  \
          print(\"{total}\")\n\
        }\n";
    let built_alias = compile_project_timed(
        via_aliases.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .unwrap_or_else(|e| panic!("valid alias constructors failed: {e:?}"));
    let built_direct = compile_project_timed(
        via_direct.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .unwrap_or_else(|e| panic!("direct constructors failed: {e:?}"));
    assert!(
        built_alias == built_direct,
        "struct/enum alias constructors produced different bytes than direct constructors"
    );

    // Invalid: wrong payload type for parameterized enum alias without annotation.
    let bad_enum_ctor = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn main() <Console> {\n  \
          _ = a.IntOpt.some(\"oops\")\n  \
          print(\"x\")\n\
        }\n";
    compile_project_timed(
        bad_enum_ctor.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .expect_err("a.IntOpt.some(\"oops\") must be refused");

    // Invalid: matching Option[str] against a.IntOpt.some.
    let bad_enum_match = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn main() <Console> {\n  \
          o: Option[str] = Option.some(\"hi\")\n  \
          _ = match o {\n    \
            a.IntOpt.some(_) { 1 }\n    \
            a.IntOpt.none { 0 }\n  \
          }\n  \
          print(\"x\")\n\
        }\n";
    compile_project_timed(
        bad_enum_match.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .expect_err("matching Option[str] against a.IntOpt must be refused");

    // Invalid: wrong field type for parameterized struct alias without annotation.
    let bad_struct_ctor = "\
        use a\n\
        use std.console (Console, print)\n\n\
        fn main() <Console> {\n  \
          _ = a.IntBox(v: \"oops\")\n  \
          print(\"x\")\n\
        }\n";
    compile_project_timed(
        bad_struct_ctor.as_bytes(),
        &project,
        any(),
        &mut smith::timings::Timings::new(),
    )
    .expect_err("a.IntBox(v: \"oops\") must be refused");
}
