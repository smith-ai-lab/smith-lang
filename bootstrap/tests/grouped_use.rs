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
    (
        "use_from_already_imported_std_qualifier_matches_full_path",
        use_from_already_imported_std_qualifier_matches_full_path,
    ),
    (
        "use_from_already_imported_project_qualifier_matches_full_path",
        use_from_already_imported_project_qualifier_matches_full_path,
    ),
    (
        "use_from_qualifier_refuses_ambiguity_and_mistakes",
        use_from_qualifier_refuses_ambiguity_and_mistakes,
    ),
    (
        "combined_use_alias_and_names_matches_separate_lines",
        combined_use_alias_and_names_matches_separate_lines,
    ),
    (
        "combined_use_mistakes_are_refused_at_their_place",
        combined_use_mistakes_are_refused_at_their_place,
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

/// Importing names from an already-imported stdlib module qualifier
/// (`use std (console)` + `use console (Console)`, `use std.console` +
/// `use console (Console)`, or `use std.console as c` + `use c (Console, print)`)
/// produces the exact same executable bytes and output as repeating the full
/// module path, with no spurious warnings.
fn use_from_already_imported_std_qualifier_matches_full_path() {
    let target = any();

    // 1. `use std (console)` + `use console (Console)` + `console.print(...)`.
    let grouped_short = "\
use std (console)
use console (Console)

fn main() <Console> {
  console.print(\"hello\")
}
";
    let grouped_full = "\
use std (console)
use std.console (Console)

fn main() <Console> {
  console.print(\"hello\")
}
";
    assert_eq!(
        check(grouped_short.as_bytes()).unwrap_or_else(|e| panic!("{e:?}")),
        Vec::new(),
        "expected no warnings for `use std (console)` + `use console (Console)`"
    );
    let p = lower(grouped_short.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"hello\n");
    assert_eq!(
        compile(grouped_short.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}")),
        compile(grouped_full.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}")),
        "`use std (console)` + `use console (Console)` changed executable bytes"
    );

    // 2. `use std.console` + `use console (Console)` + `console.print(...)`.
    let direct_short = "\
use std.console
use console (Console)

fn main() <Console> {
  console.print(\"direct\")
}
";
    let direct_full = "\
use std.console
use std.console (Console)

fn main() <Console> {
  console.print(\"direct\")
}
";
    assert_eq!(
        check(direct_short.as_bytes()).unwrap_or_else(|e| panic!("{e:?}")),
        Vec::new(),
        "expected no warnings for `use std.console` + `use console (Console)`"
    );
    let p = lower(direct_short.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"direct\n");
    assert_eq!(
        compile(direct_short.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}")),
        compile(direct_full.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}")),
        "`use std.console` + `use console (Console)` changed executable bytes"
    );

    // 3. `use std.console as c` + `use c (Console, print)` matches
    //    `use std.console (Console, print)` with no unused-qualifier warning.
    let aliased_short = "\
use std.console as c
use c (Console, print)

fn main() <Console> {
  print(\"aliased\")
}
";
    let aliased_full = "\
use std.console (Console, print)

fn main() <Console> {
  print(\"aliased\")
}
";
    assert_eq!(
        check(aliased_short.as_bytes()).unwrap_or_else(|e| panic!("{e:?}")),
        Vec::new(),
        "expected no warnings for `use std.console as c` + `use c (Console, print)`"
    );
    let p = lower(aliased_short.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"aliased\n");
    assert_eq!(
        compile(aliased_short.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}")),
        compile(aliased_full.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}")),
        "`use std.console as c` + `use c (Console, print)` changed executable bytes"
    );

    // 4. Multiple qualifiers in a group + name-list from each qualifier.
    let multi = "\
use std (console as con, map)
use con (Console)
use map (Map)

fn main() <Console, Alloc> {
  mut m: Map[str, i32] = []
  map.insert(mut m, \"k\", 9)
  con.print(\"{m.size}\")
}
";
    assert_eq!(
        check(multi.as_bytes()).unwrap_or_else(|e| panic!("{e:?}")),
        Vec::new()
    );
    let p = lower(multi.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"1\n");
}

/// Importing names from an already-imported project module qualifier
/// (`use db.transaction` + `use transaction (Transaction)`, grouped
/// `use db (transaction)`, aliased `use db.transaction as tx`, and inside
/// another project module) works identically to writing the full path.
fn use_from_already_imported_project_qualifier_matches_full_path() {
    let target = any();
    let tx_src = "\
pub struct Transaction {
  pub id: i32
}

pub fn begin(id: i32) -> Transaction {
  Transaction(id: id)
}
";
    let helper_src = "\
use db.transaction
use transaction (Transaction)

pub fn start(id: i32) -> Transaction {
  transaction.begin(id)
}
";
    let top_src = "pub fn value() -> i32 { 7 }\n";
    let lookup = |name: &str| match name {
        "db.transaction" => Some(tx_src.to_string()),
        "helper" => Some(helper_src.to_string()),
        "top" => Some(top_src.to_string()),
        _ => None,
    };
    let files = Project {
        files: &lookup,
        entry: None,
    };

    // 1. `use db.transaction` + `use transaction (Transaction)`.
    let proj_short = "\
use std (console)
use console (Console)
use db.transaction
use transaction (Transaction)
use helper (start)

fn main() <Console, Alloc> {
  t: Transaction = transaction.begin(4)
  u: Transaction = start(5)
  console.print(\"{t.id}:{u.id}\")
}
";
    let proj_full = "\
use std (console)
use std.console (Console)
use db.transaction
use db.transaction (Transaction)
use helper (start)

fn main() <Console, Alloc> {
  t: Transaction = transaction.begin(4)
  u: Transaction = start(5)
  console.print(\"{t.id}:{u.id}\")
}
";
    assert_eq!(
        check_project_timed(proj_short.as_bytes(), &files, &mut Timings::new())
            .unwrap_or_else(|e| panic!("{e:?}")),
        Vec::new()
    );
    let b_short = compile_project_timed(proj_short.as_bytes(), &files, target, &mut Timings::new())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let b_full = compile_project_timed(proj_full.as_bytes(), &files, target, &mut Timings::new())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(b_short, b_full);
    let p = lower_project(
        proj_short.as_bytes(),
        &[("db.transaction", tx_src), ("helper", helper_src)],
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"4:5\n");

    // 2. Aliased project qualifier + top-level module `use top` + `use top (value)`
    //    (not ambiguous because both name the same module `top`).
    let proj_aliased = "\
use std.console as c
use c (Console, print)
use db.transaction as tx
use tx (Transaction, begin)
use top
use top (value)

fn main() <Console, Alloc> {
  t: Transaction = begin(value())
  print(\"{t.id}:{top.value()}\")
}
";
    assert_eq!(
        check_project_timed(proj_aliased.as_bytes(), &files, &mut Timings::new())
            .unwrap_or_else(|e| panic!("{e:?}")),
        Vec::new()
    );
    let p = lower_project(
        proj_aliased.as_bytes(),
        &[("db.transaction", tx_src), ("top", top_src)],
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&p), b"7:7\n");
}

/// Ambiguity with a local project file or folder, duplicate name-list imports,
/// missing or private names, duplicate names across modules, and unused-import
/// / unused-qualifier warnings are all enforced identically when importing from
/// an already-imported qualifier.
fn use_from_qualifier_refuses_ambiguity_and_mistakes() {
    // 1. Ambiguity: local `console.smith` alongside `use std (console)` + `use console (Console)`.
    let local_console = |name: &str| match name {
        "console" => Some("pub fn greet() -> i32 { 1 }\n".to_string()),
        _ => None,
    };
    let proj_console = Project {
        files: &local_console,
        entry: None,
    };
    let ambig_file = "\
use std (console)
use console (Console)

fn main() <Console> {
  console.print(\"hi\")
}
";
    let at = pos_after(&ambig_file[..ambig_file.find("use console").unwrap() + 4]);
    let errors = check_project_timed(ambig_file.as_bytes(), &proj_console, &mut Timings::new())
        .expect_err("ambiguity between imported qualifier `console` and local `console.smith` must be refused");
    assert!(
        errors.iter().any(|e| e.pos == at
            && e.message.contains("console")
            && e.message.contains("std.console")),
        "expected ambiguity error at {at:?} naming `console` and `std.console`, got {errors:?}"
    );

    // 2. Ambiguity: local folder `console/sub.smith` alongside `use std (console)` + `use console (sub)`.
    let local_folder = |name: &str| match name {
        "console.sub" => Some("pub fn id() -> i32 { 1 }\n".to_string()),
        _ => None,
    };
    let proj_folder = Project {
        files: &local_folder,
        entry: None,
    };
    let ambig_folder = "\
use std (console)
use console (sub)

fn main() {
  _ = sub.id()
}
";
    let at = pos_after(&ambig_folder[..ambig_folder.find("use console").unwrap() + 4]);
    let errors = check_project_timed(ambig_folder.as_bytes(), &proj_folder, &mut Timings::new())
        .expect_err("ambiguity between imported qualifier `console` and folder `console/` must be refused");
    assert!(
        errors.iter().any(|e| e.pos == at
            && e.message.contains("console")
            && e.message.contains("std.console")),
        "expected folder ambiguity error at {at:?} naming `console` and `std.console`, got {errors:?}"
    );

    // 3. Duplicate name-list refusal: `use std.console (Console)` + `use std.console` + `use console (print)`.
    let dup_list_1 = "\
use std.console (Console)
use std.console
use console (print)

fn main() <Console> {
  print(\"hi\")
}
";
    let at = pos_after(&dup_list_1[..dup_list_1.find("use console").unwrap() + 4]);
    let errors = check(dup_list_1.as_bytes()).expect_err("duplicate name-list must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("std.console")),
        "expected duplicate name-list error at {at:?} naming `std.console`, got {errors:?}"
    );

    // 4. Duplicate name-list refusal: `use std (console)` + `use console (Console)` + `use console (print)`.
    let dup_list_2 = "\
use std (console)
use console (Console)
use console (print)

fn main() <Console> {
  print(\"hi\")
}
";
    let at = pos_after(&dup_list_2[..dup_list_2.rfind("use console").unwrap() + 4]);
    let errors = check(dup_list_2.as_bytes()).expect_err("second `use console (...)` must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("std.console")),
        "expected duplicate name-list error at {at:?} naming `std.console`, got {errors:?}"
    );

    // 5. Missing name refusal from qualifier.
    let missing_name = "\
use std (console)
use console (does_not_exist)

fn main() {}
";
    let at = pos_after(&missing_name[..missing_name.find("does_not_exist").unwrap()]);
    let errors = check(missing_name.as_bytes()).expect_err("missing name must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("std.console")),
        "expected missing name error at {at:?} naming `std.console`, got {errors:?}"
    );

    // 6. Private name refusal from project qualifier.
    let priv_lookup = |name: &str| match name {
        "db.transaction" => Some("fn secret() -> i32 { 1 }\npub fn begin() -> i32 { 2 }\n".to_string()),
        _ => None,
    };
    let priv_files = Project {
        files: &priv_lookup,
        entry: None,
    };
    let priv_src = "\
use db.transaction
use transaction (secret)

fn main() {
  _ = secret()
}
";
    let at = pos_after(&priv_src[..priv_src.find("secret").unwrap()]);
    let errors = check_project_timed(priv_src.as_bytes(), &priv_files, &mut Timings::new())
        .expect_err("private name must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("secret")),
        "expected private name error at {at:?} naming `secret`, got {errors:?}"
    );

    // 7. Unused-import warning on a listed name, and no warning on the qualifier itself.
    let unused_name = "\
use std.console as c
use c (Console, print)

fn main() <Console> {}
";
    let warnings = check(unused_name.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let c_at = pos_after(&unused_name[..unused_name.find("as c").unwrap() + 3]);
    let print_at = pos_after(&unused_name[..unused_name.find("print").unwrap()]);
    assert!(
        warnings
            .iter()
            .any(|w| w.pos == print_at && w.message.contains("print")),
        "expected unused-import warning at `print`, got {warnings:?}"
    );
    assert!(
        !warnings.iter().any(|w| w.pos == c_at),
        "did not expect an unused-qualifier warning at `c`, got {warnings:?}"
    );

    // 8. Unused-qualifier warning for another module in the same group.
    let unused_qual = "\
use std (console, map)
use console (Console)

fn main() <Console> {
  console.print(\"ok\")
}
";
    let warnings = check(unused_qual.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let map_at = pos_after(&unused_qual[..unused_qual.find("map").unwrap()]);
    assert!(
        warnings
            .iter()
            .any(|w| w.pos == map_at && w.message.contains("std.map")),
        "expected unused-qualifier warning at `map` mentioning `std.map`, got {warnings:?}"
    );
    assert_eq!(warnings.len(), 1, "expected only `std.map` warning, got {warnings:?}");
}

/// `use m as alias (a, b as c)` binds both the module qualifier `alias` and
/// the selected unqualified names in one `use` statement, compiling to the
/// exact same executable bytes as writing separate qualifier and name-list
/// `use` lines for both standard-library and project modules, and preserving
/// lazy module loading and unused-import warnings.
fn combined_use_alias_and_names_matches_separate_lines() {
    let target = any();

    // 1. Standard library module with effect + qualified calls (`use std.sql as sql (Sql)`).
    let sql_body = "\
struct Item {
  id: Int
  name: str
}

fn items_table() -> sql.Table[Item] {
  sql.table(\"items\")
}

fn count_items() -> Int <Sql, Alloc> {
  _ = sql.insert(items_table(), Item(id: 1, name: \"a\"))
  rows = sql.from(items_table()) |> sql.all() ?? []
  rows.size
}

fn main() <Console, Alloc> {
  with sql.memory()
  n = count_items()
  console.print(\"{n}\")
}
";
    let sql_combined = format!(
        "use std.console as console (Console)\nuse std.sql as sql (Sql)\n\n{sql_body}"
    );
    let sql_separate = format!(
        "use std.console\nuse std.console (Console)\nuse std.sql\nuse std.sql (Sql)\n\n{sql_body}"
    );
    let warnings = check(sql_combined.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        warnings.is_empty(),
        "expected no warnings for combined std.sql/std.console use, got {warnings:?}"
    );
    let prog = lower(sql_combined.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&prog), b"1\n");
    let bytes_combined =
        compile(sql_combined.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
    let bytes_separate =
        compile(sql_separate.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        bytes_combined, bytes_separate,
        "combined `use std.sql as sql (Sql)` changed executable bytes"
    );

    // 2. Item aliases inside a combined `use` (`use std.text as txt (contains as has)`).
    let aliased_combined = "\
use std.console as con (Console as Con)
use std.text as txt (contains as has)

fn main() <Con, Alloc> {
  s = txt.trim(\"  hello  \")
  ok = has(s, \"ell\")
  con.print(\"{s}:{ok}\")
}
";
    let aliased_separate = "\
use std.console as con
use std.console (Console as Con)
use std.text as txt
use std.text (contains as has)

fn main() <Con, Alloc> {
  s = txt.trim(\"  hello  \")
  ok = has(s, \"ell\")
  con.print(\"{s}:{ok}\")
}
";
    let prog = lower(aliased_combined.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&prog), b"hello:true\n");
    let a = compile(aliased_combined.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
    let b = compile(aliased_separate.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(a, b, "combined use with item aliases changed executable bytes");

    // 3. Project module combined use (both in entry file and in a helper module) + lazy loading.
    let tx_src = "use std.int (wrapping_add)\n\n\
         pub struct Tx {\n  pub n: i32\n}\n\n\
         pub fn begin(x: i32) -> Tx { Tx(n: wrapping_add(x, 10)) }\n\
         pub fn finish(t: Tx) -> i32 { wrapping_add(t.n, 5) }\n";
    let helper_src = "use db.transaction as tx (Tx, begin as start)\n\n\
         pub fn run(x: i32) -> i32 {\n  \
           t: Tx = start(x)\n  \
           tx.finish(t)\n\
         }\n";
    let read_unused = std::cell::Cell::new(false);
    let lookup = |name: &str| match name {
        "db.transaction" => Some(tx_src.to_string()),
        "helper" => Some(helper_src.to_string()),
        "db.unused" => {
            read_unused.set(true);
            Some("this is not valid smith\n".to_string())
        }
        _ => None,
    };
    let project = Project {
        files: &lookup,
        entry: None,
    };
    let entry_combined = "\
use std.console as c (Console)
use db.transaction as tx (Tx)
use helper (run)

fn main() <Console, Alloc> {
  t: Tx = tx.begin(1)
  r = run(tx.finish(t))
  c.print(\"{r}\")
}
";
    let entry_separate = "\
use std.console as c
use std.console (Console)
use db.transaction as tx
use db.transaction (Tx)
use helper (run)

fn main() <Console, Alloc> {
  t: Tx = tx.begin(1)
  r = run(tx.finish(t))
  c.print(\"{r}\")
}
";
    let prog = lower_project(
        entry_combined.as_bytes(),
        &[("db.transaction", tx_src), ("helper", helper_src)],
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&prog), b"31\n");
    let bc = compile_project_timed(
        entry_combined.as_bytes(),
        &project,
        target,
        &mut Timings::new(),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!read_unused.get(), "unused sibling module must not be read");
    let bs = compile_project_timed(
        entry_separate.as_bytes(),
        &project,
        target,
        &mut Timings::new(),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(bc, bs, "project combined use changed executable bytes");

    // 4. Unused qualifier warning vs unused item warning in a combined `use`.
    let unused_qual = "\
use std.console as con (Console, print)

fn main() <Console> {
  print(\"hi\")
}
";
    let warnings = check(unused_qual.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let con_at = pos_after(&unused_qual[..unused_qual.find("as con").unwrap() + 3]);
    assert!(
        warnings
            .iter()
            .any(|w| w.pos == con_at && w.message.contains("std.console")),
        "expected unused qualifier warning at `con`, got {warnings:?}"
    );
    assert_eq!(warnings.len(), 1, "expected only qualifier warning, got {warnings:?}");

    let unused_item = "\
use std.text as txt (contains)

fn main() {
  _ = txt.trim(\"hi\")
}
";
    let warnings = check(unused_item.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let contains_at = pos_after(&unused_item[..unused_item.find("contains").unwrap()]);
    assert!(
        warnings
            .iter()
            .any(|w| w.pos == contains_at && w.message.contains("contains")),
        "expected unused item warning at `contains`, got {warnings:?}"
    );
    assert_eq!(warnings.len(), 1, "expected only item warning, got {warnings:?}");
}

/// Invalid combined `use` statements (duplicate qualifier, alias colliding with
/// an imported item, empty list, missing item, `as` on a module prefix) are
/// refused with clear diagnostics at their places.
fn combined_use_mistakes_are_refused_at_their_place() {
    // 1. Duplicate qualifier name: `use std.sql as s (Sql)` + `use std.http as s`.
    let dup_qual = "\
use std.sql as s (Sql)
use std.http as s

fn main() {}
";
    let at = pos_after(&dup_qual[..dup_qual.rfind("as s").unwrap() + 3]);
    let errors = check(dup_qual.as_bytes()).expect_err("duplicate qualifier must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("std.http") && e.message.contains("std.sql")),
        "expected duplicate qualifier error at {at:?}, got {errors:?}"
    );

    // 2. Duplicate qualifier name in reverse order: `use std.http as s` + `use std.sql as s (Sql)`.
    let dup_qual_rev = "\
use std.http as s
use std.sql as s (Sql)

fn main() {}
";
    let at = pos_after(&dup_qual_rev[..dup_qual_rev.rfind("as s").unwrap() + 3]);
    let errors = check(dup_qual_rev.as_bytes()).expect_err("duplicate qualifier must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("std.sql") && e.message.contains("std.http")),
        "expected duplicate qualifier error at {at:?}, got {errors:?}"
    );

    // 3. Alias colliding with an imported item in the same `use`: `use std.sql as Sql (Sql)`.
    let self_clash = "\
use std.sql as Sql (Sql)

fn main() {}
";
    let at = pos_after(&self_clash[..self_clash.rfind("Sql").unwrap()]);
    let errors = check(self_clash.as_bytes()).expect_err("alias/item collision must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("Sql") && e.message.contains("std.sql")),
        "expected alias/item collision error at {at:?}, got {errors:?}"
    );

    // 4. Empty list: `use std.sql as sql ()` and `use std.sql ()`.
    for src in [
        "use std.sql as sql ()\n\nfn main() {}\n",
        "use std.sql ()\n\nfn main() {}\n",
    ] {
        let errors = check(src.as_bytes()).expect_err("empty use list must be refused");
        assert!(
            errors.iter().any(|e| e.message.contains("std.sql")),
            "expected empty list error mentioning `std.sql` on {src:?}, got {errors:?}"
        );
    }

    // 5. Non-existent item in list: `use std.sql as sql (Nope)`.
    let missing = "\
use std.sql as sql (Nope)

fn main() {}
";
    let at = pos_after(&missing[..missing.find("Nope").unwrap()]);
    let errors = check(missing.as_bytes()).expect_err("missing item must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("Nope")),
        "expected missing item error at {at:?}, got {errors:?}"
    );

    // 6. Submodule prefix list with `as`: `use std as s (sql, http)` and project folder prefix.
    let std_prefix = "\
use std as s (sql, http)

fn main() {}
";
    let at = pos_after(&std_prefix[..std_prefix.find("as s").unwrap() + 3]);
    let errors = check(std_prefix.as_bytes()).expect_err("`as` on `std` prefix must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("std") && e.message.contains("prefix")),
        "expected prefix error at {at:?}, got {errors:?}"
    );

    let folder_lookup = |name: &str| match name {
        "db.rows" | "db.tx" => Some("pub fn ok() -> i32 { 1 }\n".to_string()),
        _ => None,
    };
    let folder_project = Project {
        files: &folder_lookup,
        entry: None,
    };
    let folder_prefix = "\
use db as d (rows, tx)

fn main() {}
";
    let at = pos_after(&folder_prefix[..folder_prefix.find("as d").unwrap() + 3]);
    let errors =
        check_project_timed(folder_prefix.as_bytes(), &folder_project, &mut Timings::new())
            .expect_err("`as` on folder prefix must be refused");
    assert!(
        errors
            .iter()
            .any(|e| e.pos == at && e.message.contains("db") && e.message.contains("prefix")),
        "expected folder prefix error at {at:?}, got {errors:?}"
    );
}

