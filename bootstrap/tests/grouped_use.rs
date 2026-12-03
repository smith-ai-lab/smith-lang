//! Grouped module imports (`use std (a, b)` and `use parent (a, b)`) and
//! combining a module qualifier import with a name-list import of the same
//! module.

use smith::diag::Pos;
use smith::timings::Timings;
use smith::{
    Project, check, check_project_timed, compile, compile_project_timed, lower, lower_project,
};

use crate::Test;
use crate::generate::{self, Gen};
use crate::programs::pos_after;
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "grouped_std_use_imports_qualifiers_and_matches_separate_lines",
        grouped_std_use_imports_qualifiers_and_matches_separate_lines,
    ),
    (
        "grouped_project_use_compiles_to_same_bytes_as_separate_lines",
        grouped_project_use_compiles_to_same_bytes_as_separate_lines,
    ),
    (
        "grouped_std_pairs_compile_to_same_bytes_as_separate_lines",
        grouped_std_pairs_compile_to_same_bytes_as_separate_lines,
    ),
    (
        "module_qualifier_and_name_list_for_same_module_both_work",
        module_qualifier_and_name_list_for_same_module_both_work,
    ),
    (
        "grouped_use_mistakes_are_refused_at_their_place",
        grouped_use_mistakes_are_refused_at_their_place,
    ),
    (
        "grouped_use_warns_at_unused_module",
        grouped_use_warns_at_unused_module,
    ),
];

fn printed(program: &smith::scalar::Program) -> Vec<u8> {
    smith::scalar::run(program).stdout
}

/// `use std (console, map, text)` brings in `console`, `map`, and `text` as
/// qualifiers, behaving identically to separate `use std.*` lines, including
/// `as` aliases inside the group.
fn grouped_std_use_imports_qualifiers_and_matches_separate_lines() {
    let body = "\
fn main() <Console, Alloc> {
  mut m: map.Map[str, i32] = []
  map.insert(mut m, \"k\", 42)
  parts = text.split_whitespace(\"a b\")
  match m[\"k\"] {
    .some(v) { console.print(\"{v}:{parts.size}\") }
    .none { console.print(\"none\") }
  }
}
";
    let grouped = format!("use std (console, map, text)\nuse std.console (Console)\n\n{body}");
    let separate = format!("use std.console\nuse std.console (Console)\nuse std.map\nuse std.text\n\n{body}");

    let prog_grouped = lower(grouped.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{grouped}"));
    let prog_separate = lower(separate.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{separate}"));
    assert_eq!(printed(&prog_grouped), b"42:2\n");
    assert_eq!(printed(&prog_grouped), printed(&prog_separate));

    let target = any();
    let bytes_grouped =
        compile(grouped.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}\n{grouped}"));
    let bytes_separate =
        compile(separate.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}\n{separate}"));
    assert_eq!(
        bytes_grouped, bytes_separate,
        "grouped `use std (console, map, text)` changed executable bytes"
    );

    // `as` inside a grouped module import works identically to `use std.map as m`.
    let aliased_grouped = "\
use std (console as con, map as m, text)
use std.console (Console)

fn main() <Console, Alloc> {
  mut d: m.Map[str, i32] = []
  m.insert(mut d, \"k\", 7)
  parts = text.split_whitespace(\"x y\")
  match d[\"k\"] {
    .some(v) { con.print(\"{v}:{parts.size}\") }
    .none { con.print(\"none\") }
  }
}
";
    let aliased_separate = "\
use std.console as con
use std.map as m
use std.text
use std.console (Console)

fn main() <Console, Alloc> {
  mut d: m.Map[str, i32] = []
  m.insert(mut d, \"k\", 7)
  parts = text.split_whitespace(\"x y\")
  match d[\"k\"] {
    .some(v) { con.print(\"{v}:{parts.size}\") }
    .none { con.print(\"none\") }
  }
}
";
    let a = compile(aliased_grouped.as_bytes(), target)
        .unwrap_or_else(|e| panic!("{e:?}\n{aliased_grouped}"));
    let b = compile(aliased_separate.as_bytes(), target)
        .unwrap_or_else(|e| panic!("{e:?}\n{aliased_separate}"));
    assert_eq!(a, b, "aliased grouped std use changed executable bytes");
}

/// For generated pairs of existing stdlib modules, `use std (a, b)` compiles
/// to the exact same executable bytes as separate `use std.a` and `use std.b`
/// lines.
fn grouped_std_pairs_compile_to_same_bytes_as_separate_lines() {
    struct StdMod {
        name: &'static str,
        effect: &'static str,
        expr: &'static str,
    }
    const MODS: &[StdMod] = &[
        StdMod {
            name: "console",
            effect: "Console",
            expr: "console.print(\"ok\")",
        },
        StdMod {
            name: "map",
            effect: "Alloc",
            expr: "mut m: map.Map[str, i32] = []\n  map.insert(mut m, \"k\", 1)",
        },
        StdMod {
            name: "text",
            effect: "Alloc",
            expr: "_ = text.split_whitespace(\"a b\")",
        },
        StdMod {
            name: "base64",
            effect: "Alloc",
            expr: "_ = base64.decode(\"aGk=\")",
        },
    ];
    let target = any();
    generate::check(
        6,
        6,
        |g: &mut Gen| {
            let i = g.below(MODS.len());
            let j = (i + 1 + g.below(MODS.len() - 1)) % MODS.len();
            (i, j)
        },
        |(i, j)| {
            let a = &MODS[*i];
            let b = &MODS[*j];
            let mut effects = Vec::new();
            for e in [a.effect, b.effect] {
                if !effects.contains(&e) {
                    effects.push(e);
                }
            }
            let body = format!(
                "\nfn main() <{}> {{\n  {}\n  {}\n}}\n",
                effects.join(", "),
                a.expr,
                b.expr
            );
            let console_eff = if effects.contains(&"Console") {
                "use std.console (Console)\n"
            } else {
                ""
            };
            let grouped = format!("use std ({}, {})\n{console_eff}{body}", a.name, b.name);
            let separate = format!("use std.{}\nuse std.{}\n{console_eff}{body}", a.name, b.name);

            let bytes_grouped =
                compile(grouped.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}\n{grouped}"));
            let bytes_separate = compile(separate.as_bytes(), target)
                .unwrap_or_else(|e| panic!("{e:?}\n{separate}"));
            assert_eq!(
                bytes_grouped, bytes_separate,
                "grouped vs separate std bytes differ for ({}, {})",
                a.name, b.name
            );
        },
    );
}

/// For generated pairs of project modules under a shared folder prefix,
/// `use parent (a, b)` compiles to the exact same executable bytes as separate
/// `use parent.a` and `use parent.b` lines, both in the entry file and inside
/// another project module.
fn grouped_project_use_compiles_to_same_bytes_as_separate_lines() {
    const PREFIXES: &[&str] = &["db", "app.sub"];
    const SUBS: &[&str] = &["users", "orders", "audit"];
    let target = any();

    generate::check(
        6,
        6,
        |g: &mut Gen| {
            let prefix = PREFIXES[g.below(PREFIXES.len())];
            let i = g.below(SUBS.len());
            let j = (i + 1 + g.below(SUBS.len() - 1)) % SUBS.len();
            let k1 = g.below(50) as i32 + 1;
            let k2 = g.below(50) as i32 + 1;
            (prefix, SUBS[i], SUBS[j], k1, k2)
        },
        |(prefix, a, b, k1, k2)| {
            let mod_a_name = format!("{prefix}.{a}");
            let mod_b_name = format!("{prefix}.{b}");
            let mod_a_src = format!(
                "use std.int (wrapping_add)\n\n\
                 pub struct Item {{\n  pub n: i32\n}}\n\n\
                 pub fn make(x: i32) -> Item {{ Item(n: wrapping_add(x, {k1})) }}\n"
            );
            let mod_b_src = format!(
                "use std.int (wrapping_add)\n\n\
                 pub fn bump(x: i32) -> i32 {{ wrapping_add(x, {k2}) }}\n"
            );
            let helper_src = format!(
                "use {prefix} ({a}, {b})\n\n\
                 pub fn both(x: i32) -> i32 {{\n  \
                   v: {a}.Item = {a}.make(x)\n  \
                   {b}.bump(v.n)\n\
                 }}\n"
            );
            let entries = [
                (mod_a_name.as_str(), mod_a_src.as_str()),
                (mod_b_name.as_str(), mod_b_src.as_str()),
                ("helper", helper_src.as_str()),
            ];
            let lookup = |name: &str| {
                entries
                    .iter()
                    .find(|(m, _)| *m == name)
                    .map(|(_, s)| (*s).to_string())
            };
            let files = Project {
                files: &lookup,
                entry: None,
            };

            let body = format!(
                "use std.console (Console, print)\n\
                 use helper (both)\n\n\
                 fn main() <Console, Alloc> {{\n  \
                   u: {a}.Item = {a}.make(1)\n  \
                   print(\"{{u.n}}:{{{b}.bump(u.n)}}:{{both(2)}}\")\n\
                 }}\n"
            );
            let grouped = format!("use {prefix} ({a}, {b})\n{body}");
            let separate = format!("use {prefix}.{a}\nuse {prefix}.{b}\n{body}");

            let bytes_grouped =
                compile_project_timed(grouped.as_bytes(), &files, target, &mut Timings::new())
                    .unwrap_or_else(|e| panic!("{e:?}\n{grouped}"));
            let bytes_separate =
                compile_project_timed(separate.as_bytes(), &files, target, &mut Timings::new())
                    .unwrap_or_else(|e| panic!("{e:?}\n{separate}"));
            assert_eq!(
                bytes_grouped, bytes_separate,
                "grouped vs separate project bytes differ for {prefix} ({a}, {b})"
            );
        },
    );
}

/// Writing both a module qualifier import (`use std (console, map)` or
/// `use std.console`) and a name-list import (`use std.console (print)`) for
/// the same module compiles in either order and allows both qualified and
/// unqualified calls/types.
fn module_qualifier_and_name_list_for_same_module_both_work() {
    // 1. Grouped qualifier + name-list for std.console.
    let grouped_and_list = "\
use std (console, map)
use std.console (Console, print)

fn main() <Console, Alloc> {
  m: map.Map[str, i32] = []
  console.print(\"a:{m.size}\")
  print(\"b\")
}
";
    let p = lower(grouped_and_list.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"a:0\nb\n");

    // 2. Single qualifier + name-list for std.console.
    let single_and_list = "\
use std.console
use std.console (Console, print)

fn main() <Console> {
  console.print(\"one\")
  print(\"two\")
}
";
    let p = lower(single_and_list.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"one\ntwo\n");

    // 3. Reverse order: name-list first, then grouped qualifier.
    let list_then_grouped = "\
use std.console (Console, print)
use std (console, map)

fn main() <Console, Alloc> {
  m: map.Map[str, i32] = []
  print(\"first:{m.size}\")
  console.print(\"second\")
}
";
    let p = lower(list_then_grouped.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"first:0\nsecond\n");

    // 4. Module qualifier + type name from std.map (`Map` + `map.insert`).
    let map_combo = "\
use std.console (Console, print)
use std.map
use std.map (Map)

fn main() <Console, Alloc> {
  mut m: Map[str, i32] = []
  map.insert(mut m, \"x\", 9)
  print(\"{m.size}\")
}
";
    let p = lower(map_combo.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"1\n");

    // 5. Aliased module qualifier + name-list (`use std.console as c` + `use std.console (print)`).
    let aliased_combo = "\
use std.console as c
use std.console (Console, print)

fn main() <Console> {
  c.print(\"via-c\")
  print(\"bare\")
}
";
    let p = lower(aliased_combo.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"via-c\nbare\n");

    // 6. Project module: grouped qualifier + name-list for same module.
    let files = [
        (
            "db.users",
            "pub struct User { pub id: i32 }\npub fn make(id: i32) -> User { User(id: id) }\n",
        ),
        ("db.orders", "pub fn count() -> i32 { 3 }\n"),
    ];
    let proj_combo = "\
use std.console (Console, print)
use db (users, orders)
use db.users (User)

fn main() <Console, Alloc> {
  u: User = users.make(5)
  print(\"{u.id}:{orders.count()}\")
}
";
    let p = lower_project(proj_combo.as_bytes(), &files).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"5:3\n");
}

/// Duplicate qualifier imports, duplicate name-list imports, duplicate modules
/// inside a group, and missing submodules in a group are each refused at their
/// place with a clear error naming the module.
fn grouped_use_mistakes_are_refused_at_their_place() {
    let check_refused = |source: &str, expected_pos: Pos, mentions: &str| {
        let errors = check(source.as_bytes())
            .expect_err(&format!("expected error mentioning `{mentions}` for:\n{source}"));
        assert!(
            errors
                .iter()
                .any(|e| e.pos == expected_pos && e.message.contains(mentions)),
            "expected error at {expected_pos:?} mentioning `{mentions}`, got {errors:?}\nfor:\n{source}"
        );
    };

    // Duplicate module inside `use std (map, map)`.
    let dup_in_group =
        "use std (map, map)\n\nfn main() <Alloc> {\n  _ = map.Map[str, i32]\n}\n";
    let comma = dup_in_group.find(", map").unwrap() + 2;
    check_refused(dup_in_group, pos_after(&dup_in_group[..comma]), "std.map");

    // Duplicate module inside group even with different `as` aliases.
    let dup_aliased_group = "\
use std (map as a, map as b)

fn main() <Alloc> {
  m: a.Map[str, i32] = []
  _ = m.size
}
";
    let second = dup_aliased_group.find(", map").unwrap() + 2;
    check_refused(
        dup_aliased_group,
        pos_after(&dup_aliased_group[..second]),
        "std.map",
    );

    // Two qualifier imports: `use std.console` then `use std (console)`.
    let two_qual_1 = "\
use std.console
use std (console)

fn main() <Console> {
  console.print(\"hi\")
}
";
    let second = two_qual_1.find("(console)").unwrap() + 1;
    check_refused(two_qual_1, pos_after(&two_qual_1[..second]), "std.console");

    // Two qualifier imports: `use std (console)` then `use std.console`.
    let two_qual_2 = "\
use std (console)
use std.console

fn main() <Console> {
  console.print(\"hi\")
}
";
    let second = two_qual_2.find("std.console").unwrap();
    check_refused(two_qual_2, pos_after(&two_qual_2[..second]), "std.console");

    // Two qualifier imports: `use std.map` twice.
    let two_qual_3 = "\
use std.map
use std.map as m

fn main() <Alloc> {
  d: map.Map[str, i32] = []
  _ = d.size
}
";
    let second = two_qual_3.rfind("std.map").unwrap();
    check_refused(two_qual_3, pos_after(&two_qual_3[..second]), "std.map");

    // Two name-list imports of the same module.
    let two_lists = "\
use std.console (print)
use std.console (Console)

fn main() <Console> {
  print(\"hi\")
}
";
    let second = two_lists.rfind("std.console").unwrap();
    check_refused(two_lists, pos_after(&two_lists[..second]), "std.console");

    // Non-existent submodule in `use std (bogus)`.
    let missing_std = "use std (bogus)\n\nfn main() {}\n";
    let at = missing_std.find("bogus").unwrap();
    check_refused(missing_std, pos_after(&missing_std[..at]), "std.bogus");

    // Non-existent submodule and duplicate submodule in project grouped `use`.
    let lookup = |name: &str| {
        (name == "db.users").then(|| "pub fn id() -> i32 { 1 }\n".to_string())
    };
    let files = Project {
        files: &lookup,
        entry: None,
    };
    let missing_proj = "use db (users, bogus)\n\nfn main() {\n  _ = users.id()\n}\n";
    let at = missing_proj.find("bogus").unwrap();
    let errors = check_project_timed(missing_proj.as_bytes(), &files, &mut Timings::new())
        .expect_err("missing project submodule must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == pos_after(&missing_proj[..at]) && e.message.contains("db.bogus")),
        "expected error for `db.bogus`, got {errors:?}"
    );

    let dup_proj = "use db (users, users)\n\nfn main() {\n  _ = users.id()\n}\n";
    let at = dup_proj.find(", users").unwrap() + 2;
    let errors = check_project_timed(dup_proj.as_bytes(), &files, &mut Timings::new())
        .expect_err("duplicate project submodule must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == pos_after(&dup_proj[..at]) && e.message.contains("db.users")),
        "expected error for duplicate `db.users`, got {errors:?}"
    );
}

/// An unused module in a grouped `use` produces a warning at that module's
/// name in `smith check`.
fn grouped_use_warns_at_unused_module() {
    let source = "\
use std (console, map)
use std.console (Console)

fn main() <Console> {
  console.print(\"hi\")
}
";
    let warnings = check(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let at = pos_after(&source[..source.find("map").unwrap()]);
    assert!(
        warnings
            .iter()
            .any(|w| w.pos == at && w.message.contains("std.map")),
        "expected unused warning at `map` mentioning `std.map`, got {warnings:?}"
    );

    let lookup = |name: &str| match name {
        "db.users" => Some("pub fn id() -> i32 { 1 }\n".to_string()),
        "db.orders" => Some("pub fn count() -> i32 { 2 }\n".to_string()),
        _ => None,
    };
    let files = Project {
        files: &lookup,
        entry: None,
    };
    let proj_src = "\
use db (users, orders)

fn main() {
  _ = users.id()
}
";
    let warnings = check_project_timed(proj_src.as_bytes(), &files, &mut Timings::new())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let at = pos_after(&proj_src[..proj_src.find("orders").unwrap()]);
    assert!(
        warnings
            .iter()
            .any(|w| w.pos == at && w.message.contains("db.orders")),
        "expected unused warning at `orders` mentioning `db.orders`, got {warnings:?}"
    );
}
