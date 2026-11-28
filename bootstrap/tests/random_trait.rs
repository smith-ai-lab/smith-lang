//! The `Random` trait of `std.random`, as `knowledge/language/random.md`
//! says: every number type, `bool`, and `str` has it, and a struct, an enum,
//! or a tuple is given it from its parts. A value is drawn from a key, so a
//! seed gives the same value each time, one value in eight is an edge of its
//! type, and a choice of 0 gives the simplest value.

use std::path::PathBuf;

use smith::{check, lower, scalar};

use crate::Test;
use crate::cli::{smith, stderr};
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "every_type_gives_the_same_value_of_its_type_from_the_same_key",
        every_type_gives_the_same_value_of_its_type_from_the_same_key,
    ),
    (
        "every_edge_of_a_number_is_drawn_within_a_stated_number_of_keys",
        every_edge_of_a_number_is_drawn_within_a_stated_number_of_keys,
    ),
    (
        "a_struct_a_tuple_and_an_enum_are_drawn_from_their_parts_each_from_its_own_key",
        a_struct_a_tuple_and_an_enum_are_drawn_from_their_parts_each_from_its_own_key,
    ),
    (
        "without_random_is_refused_where_a_value_is_drawn_and_an_own_impl_replaces_the_given_one",
        without_random_is_refused_where_a_value_is_drawn_and_an_own_impl_replaces_the_given_one,
    ),
    (
        "a_type_that_holds_itself_is_drawn_to_a_bounded_depth",
        a_type_that_holds_itself_is_drawn_to_a_bounded_depth,
    ),
];

pub const MACHINE: &[Test] = &[(
    "choices_of_zero_give_the_simplest_value_of_every_type",
    choices_of_zero_give_the_simplest_value_of_every_type,
)];

fn printed(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    String::from_utf8(scalar::run(&program).stdout).unwrap()
}

const HEAD: &str = "use std.bits (i8, i16, i32, i64, u8, u16, u32, u64)\nuse std.console (console, print)\nuse std.random (Key, Random, bits, random, seeded, split)\n\n";

/// A type that has `Random`, as it is written, with the least and the
/// greatest value a whole number of it may be.
#[derive(Debug, Clone)]
enum Kind {
    Whole(String, i128, i128),
    Float(&'static str),
    Bool,
    Text,
}

fn a_kind(g: &mut Gen) -> Kind {
    const SIZES: [(&str, i128, i128); 8] = [
        ("i8", -128, 127),
        ("i16", -32768, 32767),
        ("i32", -2147483648, 2147483647),
        ("i64", i64::MIN as i128, i64::MAX as i128),
        ("u8", 0, 255),
        ("u16", 0, 65535),
        ("u32", 0, 4294967295),
        ("u64", 0, u64::MAX as i128),
    ];
    match g.below(5) {
        0 => {
            let (name, least, greatest) = SIZES[g.below(SIZES.len())];
            Kind::Whole(name.to_string(), least, greatest)
        }
        1 => {
            // A range of some width, from below 0, about it, or above it.
            let bits = g.below(40);
            let width = 1 + g.below(1 << bits) as i128;
            let least = g.below(1 << 30) as i128 - (1 << 29);
            let greatest = least + width - 1;
            Kind::Whole(format!("{least}..{}", greatest + 1), least, greatest)
        }
        2 => Kind::Float(if g.one_in(2) { "f32" } else { "f64" }),
        3 => Kind::Bool,
        _ => Kind::Text,
    }
}

fn written(kind: &Kind) -> &str {
    match kind {
        Kind::Whole(name, ..) => name,
        Kind::Float(name) => name,
        Kind::Bool => "bool",
        Kind::Text => "str",
    }
}

/// A program that draws `count` values of the type from the keys split from
/// `seeded(seed)`, twice, and prints each, a text as its size and itself.
fn drawing(kind: &Kind, seed: u64, count: usize) -> String {
    let ty = written(kind);
    let show = match kind {
        Kind::Text => "{v.size} [{v}]",
        _ => "{v}",
    };
    format!(
        "{HEAD}fn draw(seed: u64) <console, alloc> {{\n  mut k = seeded(seed)\n  loop i in 0..{count} {{\n    (now, later) = split(take k)\n    v: {ty} = random(take now)\n    print(\"{show}\")\n    k = later\n  }}\n}}\n\nfn main() <console, alloc> {{\n  draw({seed})\n  draw({seed})\n}}\n"
    )
}

/// For every type with `Random`, the values drawn from the keys of a seed
/// are the same each time they are drawn, and each is a value of the type: a
/// whole number is in its range, a float is one, and a text is valid UTF-8 of
/// at most 64 characters.
fn every_type_gives_the_same_value_of_its_type_from_the_same_key() {
    let cases = |g: &mut Gen| (a_kind(g), g.below(1 << 30) as u64);
    generate::check(13341, 8, cases, |(kind, seed)| {
        const COUNT: usize = 24;
        let source = drawing(kind, *seed, COUNT);
        let said = printed(&source);
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines.len(), 2 * COUNT, "{said}");
        assert_eq!(lines[..COUNT], lines[COUNT..], "{said}");
        for line in &lines[..COUNT] {
            match kind {
                Kind::Whole(_, least, greatest) => {
                    let v: i128 = line.parse().unwrap_or_else(|_| panic!("{said}"));
                    assert!(least <= &v && &v <= greatest, "{v} is not in {least}..={greatest}");
                }
                Kind::Float(_) => {
                    let v: f64 = line.parse().unwrap_or_else(|_| panic!("{line}\n{said}"));
                    assert!(v.is_nan() || v.is_finite() || v.is_infinite(), "{line}");
                }
                Kind::Bool => assert!(*line == "true" || *line == "false", "{said}"),
                Kind::Text => {
                    let (size, rest) = line.split_once(' ').unwrap();
                    let size: usize = size.parse().unwrap();
                    let text = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap();
                    assert_eq!(text.len(), size, "{line}");
                    assert!(text.chars().count() <= 64, "{line}");
                    assert!(text.chars().all(|c| !(0xD800..0xE000).contains(&(c as u32))));
                }
            }
        }
    });
}

/// The edges of the types the test draws: what each prints as.
fn edges_of(kind: &Kind) -> Vec<String> {
    match kind {
        Kind::Whole(_, least, greatest) => {
            let mut out = vec![least.to_string(), greatest.to_string()];
            for v in [0, 1, -1] {
                if least <= &v && &v <= greatest {
                    out.push(v.to_string());
                }
            }
            out
        }
        Kind::Float("f64") => [
            "0.0",
            "-0.0",
            "1.0",
            "-1.0",
            "-1.7976931348623157e308",
            "1.7976931348623157e308",
            "5e-324",
            "inf",
            "-inf",
            "nan",
        ]
        .map(String::from)
        .to_vec(),
        Kind::Float(_) => [
            "0.0",
            "-0.0",
            "1.0",
            "-1.0",
            "-3.4028235e38",
            "3.4028235e38",
            "1e-45",
            "inf",
            "-inf",
            "nan",
        ]
        .map(String::from)
        .to_vec(),
        _ => Vec::new(),
    }
}

/// The number of keys within which every edge of a type is drawn: an edge is
/// one value in eight, and one of at most ten edges, so each is drawn with a
/// chance of one in 80, and is missed in 1,200 keys with a chance below 1 in
/// 10^6.
const KEYS: usize = 1200;

/// For every whole-number type, every range of one among them, and both
/// floats, each edge of the type is drawn within `KEYS` keys of a seed.
fn every_edge_of_a_number_is_drawn_within_a_stated_number_of_keys() {
    let numbers = |g: &mut Gen| loop {
        let kind = a_kind(g);
        if matches!(kind, Kind::Whole(..) | Kind::Float(_)) {
            return (kind, g.below(1 << 30) as u64);
        }
    };
    generate::check(13342, 4, numbers, |(kind, seed)| {
        let source = drawing(kind, *seed, KEYS);
        let said = printed(&source);
        let drawn: std::collections::HashSet<&str> = said.lines().collect();
        for edge in edges_of(kind) {
            assert!(drawn.contains(edge.as_str()), "{edge} is not drawn of {}", written(kind));
        }
    });
}

const PARTS: &str = "struct Point {\n  x: i32\n  y: u8\n}\n\nenum Shape {\n  dot\n  circle: i32\n  rect: (u8, str)\n}\n\n";

/// For every seed, a struct is its fields, each drawn from its own key of a
/// `split`, a tuple is its elements in the same way, and an enum is the case
/// a choice of the first key picks, holding what is drawn from the second.
fn a_struct_a_tuple_and_an_enum_are_drawn_from_their_parts_each_from_its_own_key() {
    let seeds = |g: &mut Gen| (0..6).map(|_| g.below(1 << 30) as u64).collect::<Vec<u64>>();
    generate::check(13343, 2, seeds, |seeds| {
        let mut items = String::new();
        let mut body = String::new();
        for (i, seed) in seeds.iter().enumerate() {
            body.push_str(&format!("  case_{i}()\n"));
            items.push_str(&format!(
                "fn case_{i}() <console, alloc> {{\n  p: Point = random(seeded({seed}))\n  (px, py) = split(seeded({seed}))\n  x: i32 = random(take px)\n  y: u8 = random(take py)\n  print(\"{{p}} {{Point(x: x, y: y)}}\")\n\
                 \x20 t: (i32, bool, str) = random(seeded({seed}))\n  (ta, tr) = split(seeded({seed}))\n  (tb, tc) = split(take tr)\n  a: i32 = random(take ta)\n  b: bool = random(take tb)\n  c: str = random(take tc)\n  print(\"{{t}} {{(a, b, c)}}\")\n\
                 \x20 s: Shape = random(seeded({seed}))\n  (kc, kp) = split(seeded({seed}))\n  case = bits(take kc) % 3\n  made: Shape = if case == 0 {{ .dot }} else if case == 1 {{ .circle(random(take kp)) }} else {{ .rect(random(take kp)) }}\n  print(\"{{s}} {{made}}\")\n}}\n\n"
            ));
        }
        let source = format!("{HEAD}{PARTS}{items}fn main() <console, alloc> {{\n{body}}}\n");
        let said = printed(&source);
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines.len(), 3 * seeds.len(), "{said}");
        for line in lines {
            // Each half is the value as `Repr` writes it, and the two halves
            // are the same text.
            let half = line.len() / 2;
            assert_eq!(&line[..half], &line[half + 1..], "{line}");
        }
    });
}

/// A struct that `without Random` takes it from is refused where a value of
/// it is drawn, by an error that names `Random` and the struct, and a struct
/// whose own `impl` gives two equal fields is drawn with them, for every seed.
fn without_random_is_refused_where_a_value_is_drawn_and_an_own_impl_replaces_the_given_one() {
    let taken = format!(
        "{HEAD}struct Point {{\n  x: i32\n}}\n\nwithout Random for Point\n\nfn main() <console, alloc> {{\n  p: Point = random(seeded(1))\n  print(\"{{p}}\")\n}}\n"
    );
    let Err(errors) = check(taken.as_bytes()) else {
        panic!("a value of a type without `Random` was drawn");
    };
    assert!(
        errors.iter().any(|e| e.message.contains("Random") && e.message.contains("Point")),
        "{errors:?}"
    );
    let seeds = |g: &mut Gen| (0..4).map(|_| g.below(1 << 30) as u64).collect::<Vec<u64>>();
    generate::check(13344, 2, seeds, |seeds| {
        let mut body = String::new();
        let mut items = String::new();
        for (i, seed) in seeds.iter().enumerate() {
            body.push_str(&format!("  case_{i}()\n"));
            items.push_str(&format!(
                "fn case_{i}() <console, alloc> {{\n  p: Pair = random(seeded({seed}))\n  n: i32 = random(seeded({seed}))\n  print(\"{{p.a}} {{p.b}} {{n}}\")\n}}\n\n"
            ));
        }
        let source = format!(
            "{HEAD}struct Pair {{\n  a: i32\n  b: i32\n}}\n\nimpl Random[Pair] {{\n  fn random(key: take Key) -> Pair <alloc> {{\n    n: i32 = random(take key)\n    Pair(a: n, b: n)\n  }}\n}}\n\n{items}fn main() <console, alloc> {{\n{body}}}\n"
        );
        for line in printed(&source).lines() {
            let parts: Vec<&str> = line.split(' ').collect();
            assert!(parts[0] == parts[1] && parts[1] == parts[2], "{line}");
        }
    });
}

/// A tree whose first case holds two trees is drawn to at most 8 cases of
/// enums deep and a leaf, for every seed, as past that only the case that
/// holds no tree is chosen.
fn a_type_that_holds_itself_is_drawn_to_a_bounded_depth() {
    let seed = |g: &mut Gen| g.below(1 << 30) as u64;
    generate::check(13345, 2, seed, |seed| {
        let source = format!(
            "{HEAD}use std.int (wrapping_add)\n\nenum Tree {{\n  node: (Tree, Tree)\n  leaf\n}}\n\nfn depth(t: Tree) -> u64 <alloc> {{\n  match t {{\n    .leaf {{ 1 }}\n    .node((l, r)) {{\n      a = depth(l)\n      b = depth(r)\n      wrapping_add(if a > b {{ a }} else {{ b }}, 1)\n    }}\n  }}\n}}\n\nfn main() <console, alloc> {{\n  mut k = seeded({seed})\n  loop i in 0..40 {{\n    (now, later) = split(take k)\n    t: Tree = random(take now)\n    print(\"{{depth(t)}}\")\n    k = later\n  }}\n}}\n"
        );
        let said = printed(&source);
        let depths: Vec<u64> = said.lines().map(|l| l.parse().unwrap()).collect();
        assert!(depths.iter().all(|&d| d <= 9), "{said}");
        assert!(depths.iter().any(|&d| d >= 3), "{said}");
    });
}

/// A folder holding one file of tests, `x_test.smith`, with the text.
fn project(label: &str, text: &str) -> PathBuf {
    let dir = crate::cli::folder(label);
    std::fs::write(dir.join("x_test.smith"), text).unwrap();
    dir
}

/// A property that fails whatever it draws is shrunk until every choice is
/// 0, and the value the last run draws is then the simplest of each type: 0,
/// or the end of a range nearest 0, the empty text, `false`, the first case
/// of an enum, and 0.0, in a struct and a tuple of them.
fn choices_of_zero_give_the_simplest_value_of_every_type() {
    let text = format!(
        "use std.bits (i32, u8)\nuse std.console (console, print)\nuse std.random (Key, random)\nuse std.test (Failed, expect)\n\n{PARTS}fn never() -> bool {{ false }}\n\nfn test_simplest(key: take Key) -> Result[(), Failed] <console, alloc> {{\n  v: (i32, u8, str, bool, f64, f32, Point, Shape, 3..9, -9..-3) = random(take key)\n  print(\"drawn {{v}}\")\n  expect {{ never() }}\n}}\n"
    );
    let dir = project("simplest", &text);
    let ran = smith(&dir, &["test", "--seed", "7"]);
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert_eq!(ran.status.code(), Some(1), "{said}{}", stderr(&ran));
    let last = said
        .lines()
        .filter_map(|l| l.strip_prefix("drawn "))
        .next_back()
        .unwrap_or_else(|| panic!("{said}"));
    assert_eq!(last, "(0, 0, \"\", false, 0.0, 0.0, Point(x: 0, y: 0), .dot, 3, -4)");
}
