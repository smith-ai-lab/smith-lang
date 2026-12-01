//! A test that takes a `Key` is a property: `smith test` runs it many times,
//! each with a key of its own, and shrinks a failure to the least choices
//! that still fail, as `knowledge/language/properties.md` says.
//!
//! The properties are generated, and each prints the choices it draws, so
//! that a test reads every input a run gave the property and what the
//! property made of it.

use std::path::PathBuf;

use crate::Test;
use crate::cli::{smith, stderr};
use crate::generate::{self, Gen};

pub const MACHINE: &[Test] = &[
    (
        "the_example_fails_on_10_and_its_seed_fails_on_10_again",
        the_example_fails_on_10_and_its_seed_fails_on_10_again,
    ),
    (
        "every_property_runs_100_times_with_a_key_each_and_one_seed_gives_one_run",
        every_property_runs_100_times_with_a_key_each_and_one_seed_gives_one_run,
    ),
    (
        "every_failure_is_shrunk_to_choices_that_no_smaller_try_fails_with",
        every_failure_is_shrunk_to_choices_that_no_smaller_try_fails_with,
    ),
    (
        "every_choice_is_shrunk_to_the_least_that_fails_in_a_bounded_number_of_replays",
        every_choice_is_shrunk_to_the_least_that_fails_in_a_bounded_number_of_replays,
    ),
    (
        "a_pair_of_choices_is_shrunk_to_the_least_sum_that_fails",
        a_pair_of_choices_is_shrunk_to_the_least_sum_that_fails,
    ),
    (
        "the_typed_example_passes_as_a_property",
        the_typed_example_passes_as_a_property,
    ),
    (
        "typed_parameters_match_a_split_key_in_inputs_results_seeds_and_shrinking",
        typed_parameters_match_a_split_key_in_inputs_results_seeds_and_shrinking,
    ),
    (
        "a_parameter_without_random_is_refused_naming_the_parameter_and_its_type",
        a_parameter_without_random_is_refused_naming_the_parameter_and_its_type,
    ),
    (
        "std_random_key_is_refused_as_a_typed_parameter",
        std_random_key_is_refused_as_a_typed_parameter,
    ),
    (
        "a_user_key_imported_from_another_module_is_drawn_as_a_typed_parameter",
        a_user_key_imported_from_another_module_is_drawn_as_a_typed_parameter,
    ),
    (
        "the_not_not_example_is_proved_and_not_run",
        the_not_not_example_is_proved_and_not_run,
    ),
    (
        "provable_properties_are_proved_and_unprovable_ones_run_as_before",
        provable_properties_are_proved_and_unprovable_ones_run_as_before,
    ),
    (
        "every_proved_generated_property_passes_1000_runs",
        every_proved_generated_property_passes_1000_runs,
    ),
    (
        "proved_property_is_not_lowered_into_the_mixed_test_program",
        proved_property_is_not_lowered_into_the_mixed_test_program,
    ),
];

/// A folder holding one file of tests, `x_test.smith`, with the text.
fn project(label: &str, text: &str) -> PathBuf {
    let dir = crate::cli::folder(label);
    std::fs::write(dir.join("x_test.smith"), text).unwrap();
    dir
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The seed a failure says it ran with.
fn seed_of(said: &str) -> u64 {
    let line = (said.lines())
        .find_map(|l| l.trim_start().strip_prefix("seed: "))
        .unwrap_or_else(|| panic!("no seed in {said}"));
    line.parse().unwrap_or_else(|_| panic!("{said}"))
}

/// The left side of the comparison a failure says.
fn left_of(said: &str) -> u64 {
    let line = (said.lines())
        .find_map(|l| l.trim_start().strip_prefix("left:"))
        .unwrap_or_else(|| panic!("no left side in {said}"));
    line.trim().parse().unwrap_or_else(|_| panic!("{said}"))
}

const EXAMPLE: &str = "use std.bits (u64)\nuse std.random (Key, bits)\nuse std.test (Failed, expect)\n\nfn test_small(key: take Key) -> Result[(), Failed] {\n  n: u64 = bits(take key) % 64\n  expect { n < 10 }\n}\n";

/// The example of the issue: `n` below 10 fails for most keys, and the least
/// choice that fails is 10, which the failure says with the seed of the run.
/// The run with that seed says the same failure.
fn the_example_fails_on_10_and_its_seed_fails_on_10_again() {
    let dir = project("example", EXAMPLE);
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(1), "{}", stderr(&ran));
    assert!(stdout(&ran).contains("failed x_test.smith test_small\n"), "{}", stdout(&ran));
    let failure = stderr(&ran);
    assert_eq!(left_of(&failure), 10, "{failure}");
    let seed = seed_of(&failure).to_string();
    let again = smith(&dir, &["test", "--seed", &seed]);
    assert_eq!(again.status.code(), Some(1), "{}", stderr(&again));
    assert_eq!(stderr(&again), failure);
}

/// A property that draws one choice, or two from the keys `split` gives,
/// prints them, and checks that what they are modulo `modulus` adds to less
/// than `below`, which every choice passes when `below` is past the most they
/// can add to. `below` is given by a function, so that a check that always
/// holds is not refused as one.
#[derive(Debug)]
struct Property {
    draws: usize,
    modulus: u64,
    below: u64,
    seed: u64,
}

fn a_property(g: &mut Gen) -> Property {
    let draws = 1 + g.below(2);
    let modulus = 2 + g.below(150) as u64;
    let most = draws as u64 * (modulus - 1);
    // A property that never fails is drawn as often as one that may.
    let below = if g.one_in(2) {
        most + 1
    } else {
        1 + g.below(most as usize) as u64
    };
    Property {
        draws,
        modulus,
        below,
        seed: g.below(1 << 30) as u64,
    }
}

fn text_of(p: &Property) -> String {
    let (m, t) = (p.modulus, p.below);
    let body = if p.draws == 1 {
        format!("  a = bits(take key)\n  print(\"drawn {{a}}\")\n  expect {{ a % {m} < below() }}\n")
    } else {
        format!(
            "  (ka, kb) = split(take key)\n  a = bits(take ka)\n  b = bits(take kb)\n  print(\"drawn {{a}} {{b}}\")\n  expect {{ a % {m} + b % {m} < below() }}\n"
        )
    };
    format!(
        "use std.bits (u64)\nuse std.console (console, print)\nuse std.random (Key, bits, split)\nuse std.test (Failed, expect)\n\nfn below() -> u64 {{ {t} }}\n\nfn test_drawn(key: take Key) -> Result[(), Failed] <console, alloc> {{\n{body}}}\n"
    )
}

/// The choices of each run of the property, in the order the runs were made.
fn runs_of(said: &str) -> Vec<Vec<u64>> {
    (said.lines())
        .filter_map(|l| l.strip_prefix("drawn "))
        .map(|l| l.split(' ').map(|n| n.parse().unwrap()).collect())
        .collect()
}

/// Whether the property passes on the choices.
fn passes(p: &Property, choices: &[u64]) -> bool {
    choices.iter().map(|c| c % p.modulus).sum::<u64>() < p.below
}

/// For every property, a run of `smith test --seed` gives the property 100
/// keys while it passes, each giving other choices, and says it passed with
/// the number of its runs; a run with the same seed gives the same choices,
/// and the same result, and a run with another seed other choices.
fn every_property_runs_100_times_with_a_key_each_and_one_seed_gives_one_run() {
    generate::check(12491, 4, a_property, |p| {
        let dir = project("runs", &text_of(p));
        let seed = p.seed.to_string();
        let ran = smith(&dir, &["test", "--seed", &seed]);
        let said = stdout(&ran);
        let runs = runs_of(&said);
        let explored = (runs.iter())
            .position(|c| !passes(p, c))
            .map_or(runs.len(), |at| at + 1);
        if runs.iter().all(|c| passes(p, c)) {
            assert_eq!(runs.len(), 100, "{said}");
            assert!(said.contains("passed x_test.smith test_drawn (100 runs)\n"), "{said}");
            assert_eq!(ran.status.code(), Some(0), "{said}{}", stderr(&ran));
        } else {
            assert!(explored <= 100, "{said}");
            assert!(said.contains("failed x_test.smith test_drawn\n"), "{said}");
            assert_eq!(ran.status.code(), Some(1), "{said}{}", stderr(&ran));
        }
        let first = &runs[..explored];
        for (i, c) in first.iter().enumerate() {
            assert!(!first[..i].contains(c), "{said}");
        }
        let again = smith(&dir, &["test", "--seed", &seed]);
        assert_eq!(runs_of(&stdout(&again)), runs, "{said}");
        assert_eq!(stderr(&again), stderr(&ran));
        let other = (p.seed + 1).to_string();
        let elsewhere = smith(&dir, &["test", "--seed", &other]);
        assert_ne!(runs_of(&stdout(&elsewhere))[0], runs[0], "{said}");
    });
}

/// For every property that fails, the input the failure says is the one the
/// last run built from the choices it was given and fails on, every run
/// whose choices come before those, fewer of them or as many with the first
/// that differs less, passed, and the left side the failure says is the
/// least that fails, which a run of one choice reaches through the choice and
/// a run of two through the second.
fn every_failure_is_shrunk_to_choices_that_no_smaller_try_fails_with() {
    let failing = |g: &mut Gen| {
        let mut p = a_property(g);
        let most = p.draws as u64 * (p.modulus - 1);
        // One choice in four or more fails, so that a run finds one.
        p.below = 1 + g.below((most - most / 4) as usize) as u64;
        p
    };
    generate::check(12492, 4, failing, |p| {
        let dir = project("shrunk", &text_of(p));
        let ran = smith(&dir, &["test", "--seed", &p.seed.to_string()]);
        let said = stdout(&ran);
        let failure = stderr(&ran);
        assert_eq!(ran.status.code(), Some(1), "{said}{failure}");
        let runs = runs_of(&said);
        let reported = runs.last().unwrap_or_else(|| panic!("{said}"));
        assert!(!passes(p, reported), "{said}");
        let sum: u64 = reported.iter().map(|c| c % p.modulus).sum();
        assert_eq!(left_of(&failure), sum, "{said}{failure}");
        for c in &runs {
            let before = c.len() < reported.len() || (c.len() == reported.len() && c < reported);
            if before {
                assert!(passes(p, c), "{c:?} fails and comes before {reported:?}\n{said}");
            }
        }
        assert_eq!(sum, p.below, "{said}{failure}");
    });
}

/// The most replays a property of one choice is shrunk in: 64 passes of 64.
const REPLAYS: usize = 64 * 64;

/// A property of one choice that fails when the choice is no less than
/// `least`, or when what it is modulo `modulus` is no less, where at least a
/// tenth of every `modulus` choices fail.
#[derive(Debug)]
struct Least {
    least: u64,
    modulus: Option<u64>,
    seed: u64,
}

/// A number of up to 64 bits, of a width drawn first, so that numbers of
/// every size are drawn.
fn wide(g: &mut Gen) -> u64 {
    let width = g.below(65) as u32;
    let high = g.below(1 << 30) as u64;
    let low = g.below(1 << 30) as u64;
    let top = g.below(16) as u64;
    let n = (top << 60) | (high << 30) | low;
    if width == 64 { n } else { n & ((1u64 << width) - 1) }
}

fn a_least(g: &mut Gen) -> Least {
    let modulus = (!g.one_in(3)).then(|| wide(g).max(2));
    let least = match modulus {
        // Half of the time fewer than half of the choices fail.
        Some(m) if g.one_in(2) => m / 2 + wide(g) % (m / 2 - m.div_ceil(10) + 1),
        Some(m) => wide(g) % (m / 2 + 1),
        // Half of the choices or more fail, so that a run finds one.
        None => wide(g) >> 1,
    };
    Least { least, modulus, seed: g.below(1 << 30) as u64 }
}

fn least_text(p: &Least) -> String {
    let check = match p.modulus {
        Some(m) => format!("a % {m} < least()"),
        None => "a < least()".to_string(),
    };
    format!(
        "use std.bits (u64)\nuse std.console (console, print)\nuse std.random (Key, bits)\nuse std.test (Failed, expect)\n\nfn least() -> u64 {{ {} }}\n\nfn test_least(key: take Key) -> Result[(), Failed] <console, alloc> {{\n  a = bits(take key)\n  print(\"drawn {{a}}\")\n  expect {{ {check} }}\n}}\n",
        p.least
    )
}

/// For every property of one choice that fails from `least` on, spread over
/// every width of 64 bits, with `%` and without, the failure is shrunk in no
/// more than `REPLAYS` replays after the run that first failed, to a choice
/// that is `least` modulo the modulus, and to `least` itself when there is no
/// modulus or at least half of every `modulus` choices fail.
fn every_choice_is_shrunk_to_the_least_that_fails_in_a_bounded_number_of_replays() {
    generate::check(12493, 12, a_least, |p| {
        let dir = project("least", &least_text(p));
        let ran = smith(&dir, &["test", "--seed", &p.seed.to_string()]);
        let said = stdout(&ran);
        assert_eq!(ran.status.code(), Some(1), "{said}{}", stderr(&ran));
        let runs = runs_of(&said);
        let fails = |c: u64| match p.modulus {
            Some(m) => c % m >= p.least,
            None => c >= p.least,
        };
        let first = runs.iter().position(|c| fails(c[0])).unwrap_or_else(|| panic!("{said}"));
        let replays = runs.len() - first - 1;
        assert!(replays <= REPLAYS, "{replays} replays\n{said}");
        let reported = runs.last().unwrap()[0];
        match p.modulus {
            Some(m) if p.least > m / 2 => assert_eq!(reported % m, p.least, "{said}"),
            _ => assert_eq!(reported, p.least, "{said}"),
        }
    });
}

const PAIR: &str = "use std.bits (u64)\nuse std.random (Key, bits, split)\nuse std.test (Failed, expect)\n\nfn test_pair(key: take Key) -> Result[(), Failed] {\n  (ka, kb) = split(take key)\n  a: u64 = bits(take ka) % 1000\n  b: u64 = bits(take kb) % 1000\n  expect { a + b < 1500 }\n}\n";

/// Two choices from `split`, modulo 1000, that fail when they add to 1500 or
/// more, are shrunk to two that add to 1500 exactly, for every seed.
fn a_pair_of_choices_is_shrunk_to_the_least_sum_that_fails() {
    let dir = project("pair", PAIR);
    for seed in 1..=4 {
        let ran = smith(&dir, &["test", "--seed", &seed.to_string()]);
        let failure = stderr(&ran);
        assert_eq!(ran.status.code(), Some(1), "{failure}");
        assert_eq!(left_of(&failure), 1500, "{failure}");
    }
}

const TYPED_EXAMPLE: &str = "use std.bits (i32)\nuse std.test (Failed, expect)\n\nfn test_order(a: i32, b: i32) -> Result[(), Failed] {\n  expect { (a < b) == (b > a) }\n}\n";

/// The typed-parameter example of `properties.md` is proved by the checker
/// and not run, with neither `std.random` imported nor `<alloc>` listed.
fn the_typed_example_passes_as_a_property() {
    let dir = project("typed_example", TYPED_EXAMPLE);
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let out = stdout(&ran);
    assert!(
        out.contains("passed x_test.smith test_order (proved)\n"),
        "{out}"
    );
    assert!(!out.contains("slowest:"), "{out}");
}

/// A generated typed-parameter property: its parameter types (all with
/// `Random`, including user-defined structs, enums, tuples, and a custom
/// `impl Random`), whether it fails on its first `u8` parameter, and its seed.
#[derive(Debug)]
struct TypedProperty {
    params: Vec<&'static str>,
    fails: bool,
    seed: u64,
}

const TYPED_DEFS: &str = "\
struct Point {
  x: i32
  y: u8
}

enum Shape {
  dot
  circle: i32
}

struct Pair {
  a: i32
  b: i32
}

impl Random[Pair] {
  fn random(key: take Key) -> Pair <alloc> {
    n: i32 = random(take key)
    Pair(a: n, b: n)
  }
}
";

fn a_typed_property(g: &mut Gen) -> TypedProperty {
    const KINDS: [&str; 8] = [
        "i32",
        "u8",
        "bool",
        "str",
        "Point",
        "Shape",
        "(u8, bool)",
        "Pair",
    ];
    let count = 1 + g.below(3);
    let fails = g.one_in(2);
    let mut params: Vec<&'static str> = (0..count).map(|_| *g.pick(&KINDS)).collect();
    if fails {
        // Ensure a `u8` parameter so the check fails frequently and shrinks.
        params[0] = "u8";
    }
    TypedProperty {
        params,
        fails,
        seed: g.below(1 << 30) as u64,
    }
}

/// Builds one test file holding both `test_typed` (with typed parameters) and
/// `test_key` (with explicit `Key`, `split`, and `random`). Both print every
/// drawn input with their own prefix and run the same `expect`.
fn typed_and_key_source(p: &TypedProperty) -> String {
    let head = "use std.bits (i32, u8)\nuse std.console (console, print)\nuse std.random (Key, Random, random, split)\nuse std.test (Failed, expect)\n\n";
    let mut typed_prints = String::new();
    let mut key_prints = String::new();
    for i in 0..p.params.len() {
        typed_prints.push_str(&format!("  print(\"typed {i} {{Repr.repr(p{i})}}\")\n"));
        key_prints.push_str(&format!("  print(\"key {i} {{Repr.repr(p{i})}}\")\n"));
    }
    let check = if p.fails {
        "  expect { p0 < 120 }\n"
    } else {
        "  expect { p0 == p0 }\n"
    };

    let sig: Vec<String> = p
        .params
        .iter()
        .enumerate()
        .map(|(i, ty)| format!("p{i}: {ty}"))
        .collect();
    let typed = format!(
        "fn test_typed({}) -> Result[(), Failed] <console, alloc> {{\n{typed_prints}{check}}}\n",
        sig.join(", ")
    );

    let mut draws = String::new();
    let n = p.params.len();
    if n == 1 {
        draws.push_str(&format!("  p0: {} = random(take key)\n", p.params[0]));
    } else {
        for i in 0..n - 1 {
            let from = if i == 0 {
                "key".to_string()
            } else {
                format!("rest_{i}")
            };
            let own = format!("k_{i}");
            let next = if i + 2 == n {
                format!("k_{}", n - 1)
            } else {
                format!("rest_{}", i + 1)
            };
            draws.push_str(&format!("  ({own}, {next}) = split(take {from})\n"));
        }
        for (i, ty) in p.params.iter().enumerate() {
            draws.push_str(&format!("  p{i}: {ty} = random(take k_{i})\n"));
        }
    }
    let keyed = format!(
        "fn test_key(key: take Key) -> Result[(), Failed] <console, alloc> {{\n{draws}{key_prints}{check}}}\n"
    );
    format!("{head}{TYPED_DEFS}\n{typed}\n{keyed}")
}

fn prefixed_lines<'a>(said: &'a str, prefix: &str) -> Vec<&'a str> {
    said.lines()
        .filter_map(|l| l.strip_prefix(prefix))
        .collect()
}

/// Splits `stderr` of a run with two failing tests into each failure's body
/// (with the `x_test.smith:<line>:<col>: ` prefix stripped).
fn failure_bodies(said: &str) -> Vec<String> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    for line in said.lines() {
        if let Some(rest) = line.strip_prefix("x_test.smith:")
            && let Some((_, after)) = rest.split_once(": ")
        {
            out.push(vec![after]);
        } else if let Some(last) = out.last_mut()
            && !line.is_empty()
        {
            last.push(line);
        }
    }
    out.into_iter().map(|ls| ls.join("\n")).collect()
}

/// For every property with typed parameters, it gives the same inputs,
/// results, seeds, and shrinking as the same test written with a `Key`,
/// `split`, and `random`.
fn typed_parameters_match_a_split_key_in_inputs_results_seeds_and_shrinking() {
    generate::check(12501, 2, a_typed_property, |p| {
        let dir = project("typed_vs_key", &typed_and_key_source(p));
        let seed = p.seed.to_string();
        let ran = smith(&dir, &["test", "--seed", &seed]);
        let out = stdout(&ran);
        let err = stderr(&ran);
        assert_eq!(
            prefixed_lines(&out, "typed "),
            prefixed_lines(&out, "key "),
            "{out}{err}"
        );
        if ran.status.code() == Some(0) {
            assert!(out.contains("passed x_test.smith test_typed (100 runs)\n"), "{out}");
            assert!(out.contains("passed x_test.smith test_key (100 runs)\n"), "{out}");
        } else {
            assert_eq!(ran.status.code(), Some(1), "{out}{err}");
            assert!(out.contains("failed x_test.smith test_typed\n"), "{out}");
            assert!(out.contains("failed x_test.smith test_key\n"), "{out}");
            let bodies = failure_bodies(&err);
            assert_eq!(bodies.len(), 2, "{err}");
            assert_eq!(bodies[0], bodies[1], "{err}");
        }
    });
}

/// A property parameter whose type lacks `Random` is refused at the parameter,
/// naming the parameter and its type.
fn a_parameter_without_random_is_refused_naming_the_parameter_and_its_type() {
    let cases = |g: &mut Gen| {
        let param = *g.pick(&["p", "item", "value"]);
        let kind = g.below(4);
        (param, kind)
    };
    generate::check(12502, 2, cases, |&(param, kind)| {
        let (defs, sig, expected_ty) = match kind {
            0 => (
                "struct Point {\n  x: i32\n  y: i32\n}\n\nwithout Random for Point\n",
                format!("{param}: Point"),
                "Point",
            ),
            1 => (
                "struct Point {\n  x: i32\n}\n\nwithout Random for Point\n\nstruct Door {\n  p: Point\n}\n",
                format!("{param}: Door"),
                "Door",
            ),
            2 => ("", format!("{param}: List[i32]"), "List[i32]"),
            _ => (
                "struct Point {\n  x: i32\n}\n\nwithout Random for Point\n",
                format!("a: i32, {param}: Point"),
                "Point",
            ),
        };
        let src = format!(
            "use std.bits (i32)\nuse std.random (Random)\nuse std.test (Failed, expect)\n\n{defs}\nfn test_bad({sig}) -> Result[(), Failed] {{\n  expect {{ true }}\n}}\n"
        );
        let dir = project("no_random", &src);
        let ran = smith(&dir, &["test"]);
        assert_eq!(ran.status.code(), Some(1), "{}", stderr(&ran));
        let said = stderr(&ran);
        let line = src.lines().position(|l| l.starts_with("fn test_bad(")).unwrap() + 1;
        let col = src
            .lines()
            .nth(line - 1)
            .unwrap()
            .find(&format!("{param}: "))
            .unwrap()
            + 1;
        let errors: Vec<&str> = said
            .lines()
            .filter(|l| l.starts_with("x_test.smith:"))
            .collect();
        assert_eq!(errors.len(), 1, "{said}");
        assert!(
            errors[0].starts_with(&format!("x_test.smith:{line}:{col}: ")),
            "{said}"
        );
        assert!(errors[0].contains(&format!("`{param}`")), "{said}");
        assert!(errors[0].contains(&format!("`{expected_ty}`")), "{said}");
        assert!(errors[0].contains("Random"), "{said}");
    });
}

/// `std.random.Key` has no `Random`, so neither `fn test_mix(k: take Key, a: i32)`
/// nor `fn test_key_lent(k: Key)` can fabricate a `Key` as a typed parameter.
fn std_random_key_is_refused_as_a_typed_parameter() {
    let src = "\
use std.bits (i32)
use std.random (Key, bits)
use std.test (Failed, expect)

fn test_mix(k: take Key, a: i32) -> Result[(), Failed] {
  expect { bits(take k) == 0 and a == a }
}

fn test_key_lent(k: Key) -> Result[(), Failed] {
  expect { true }
}
";
    let dir = project("key_not_random", src);
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(1), "{}", stderr(&ran));
    let said = stderr(&ran);
    for (name, param) in [("test_mix", "k"), ("test_key_lent", "k")] {
        let line = src
            .lines()
            .position(|l| l.starts_with(&format!("fn {name}(")))
            .unwrap()
            + 1;
        let col = src
            .lines()
            .nth(line - 1)
            .unwrap()
            .find(&format!("{param}: "))
            .unwrap()
            + 1;
        assert!(
            said.lines().any(|l| {
                l.starts_with(&format!("x_test.smith:{line}:{col}: "))
                    && l.contains(&format!("`{param}`"))
                    && l.contains("`Key`")
                    && l.contains("Random")
            }),
            "missing refusal for {name} in:\n{said}"
        );
    }
}

/// A user-defined `Key` imported from another module (`use other (Key)`) is
/// not misclassified as `std.random.Key`, and is drawn via `Random` as a typed
/// parameter.
fn a_user_key_imported_from_another_module_is_drawn_as_a_typed_parameter() {
    let dir = crate::cli::folder("imported_user_key");
    std::fs::write(
        dir.join("other.smith"),
        "use std.bits (i32)\n\npub struct Key {\n  pub x: i32\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("x_test.smith"),
        "use other (Key)\nuse std.bits (i32)\nuse std.test (Failed, expect)\n\nfn id(n: i32) -> i32 { n }\n\nfn test_other_key(k: take Key) -> Result[(), Failed] {\n  expect { id(k.x) == k.x }\n}\n",
    )
    .unwrap();
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    assert!(
        stdout(&ran).contains("passed x_test.smith test_other_key (100 runs)\n"),
        "{}",
        stdout(&ran)
    );
}

const NOT_NOT_EXAMPLE: &str = "\
use std.test (Failed, expect)

fn test_not_not(b: bool) -> Result[(), Failed] {
  expect { not not b == b }
}
";

/// The example of `properties.md` and issue #1251: `test_not_not` is reported
/// as proved and is not run, both alone and alongside a property that runs.
fn the_not_not_example_is_proved_and_not_run() {
    let dir = project("not_not", NOT_NOT_EXAMPLE);
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let out = stdout(&ran);
    assert!(
        out.contains("passed x_test.smith test_not_not (proved)\n"),
        "{out}"
    );
    assert!(!out.contains("100 runs"), "{out}");
    assert!(!out.contains("slowest:"), "{out}");

    // Alongside an unprovable property, `test_not_not` is still proved and
    // absent from `slowest:`, while the unprovable property runs 100 times.
    let mixed = "\
use std.test (Failed, expect)

fn id(b: bool) -> bool { b }

fn test_not_not(b: bool) -> Result[(), Failed] {
  expect { not not b == b }
}

fn test_runs(b: bool) -> Result[(), Failed] {
  expect { id(b) == b }
}
";
    let dir = project("not_not_mixed", mixed);
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let out = stdout(&ran);
    assert!(
        out.contains("passed x_test.smith test_not_not (proved)\n"),
        "{out}"
    );
    assert!(
        out.contains("passed x_test.smith test_runs (100 runs)\n"),
        "{out}"
    );
    let slowest = out.split("slowest:").nth(1).unwrap_or("");
    assert!(!slowest.contains("test_not_not"), "{out}");
    assert!(slowest.contains("test_runs"), "{out}");
}

/// Provable properties across boolean logic, integer arithmetic, struct
/// fields, predicates, `try expect`, `if`/`match`, and local bindings are
/// reported as `(proved)` and not run; unprovable properties (including those
/// with opaque calls, `mut`, custom `Eq`, or failing `try expect` / `return`)
/// run as properties with the same results as before.
fn provable_properties_are_proved_and_unprovable_ones_run_as_before() {
    let passing = "\
use std.bits (i32, u8)
use std.test (Failed, expect)

struct Boxed {
  n: i32
  flag: bool
}

fn inside(i: u8, n: u8) -> bool { i < n }
fn id(x: u8) -> u8 { x }
fn opaque_true(x: u8) -> bool { id(x) == x }

fn test_demorgan(a: bool, b: bool) -> Result[(), Failed] {
  expect { not (a and b) == (not a or not b) }
}

fn test_trichotomy(a: i32, b: i32) -> Result[(), Failed] {
  expect { a < b or a == b or a > b }
}

fn test_if_binding(x: u8) -> Result[(), Failed] {
  if x < 100 {
    y = x + 10
    expect { y > x }
  } else {
    expect { x >= 100 }
  }
}

fn test_match_bool(b: bool) -> Result[(), Failed] {
  match b {
    true { expect { b } }
    false { expect { not b } }
  }
}

fn test_chained_try(x: u8, y: u8) -> Result[(), Failed] {
  try expect { (x < y) == (y > x) }
  expect { (x <= y) == (y >= x) }
}

fn test_fields(p: Boxed) -> Result[(), Failed] {
  try expect { p.n == p.n }
  expect { not not p.flag == p.flag }
}

fn test_predicate(a: u8, b: u8) -> Result[(), Failed] {
  expect { inside(a, b) == (a < b) }
}

fn test_unproved_opaque(x: u8) -> Result[(), Failed] {
  expect { id(x) == x }
}

fn test_unproved_and_opaque(x: u8) -> Result[(), Failed] {
  expect { true and opaque_true(x) }
}

fn test_unproved_mut(x: u8) -> Result[(), Failed] {
  mut y: u8 = 0
  y = x
  expect { y == x }
}
";
    let dir = project("provable_and_unprovable", passing);
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let out = stdout(&ran);
    for name in [
        "test_demorgan",
        "test_trichotomy",
        "test_if_binding",
        "test_match_bool",
        "test_chained_try",
        "test_fields",
        "test_predicate",
    ] {
        assert!(
            out.contains(&format!("passed x_test.smith {name} (proved)\n")),
            "expected {name} to be proved:\n{out}"
        );
    }
    for name in [
        "test_unproved_opaque",
        "test_unproved_and_opaque",
        "test_unproved_mut",
    ] {
        assert!(
            out.contains(&format!("passed x_test.smith {name} (100 runs)\n")),
            "expected {name} to run 100 times:\n{out}"
        );
    }

    // Failing properties that try to trick the prover (failing `try expect`
    // before `expect { true }`, `true and opaque_false`, early `return` of a
    // failing `expect`, and mutations of `mut` struct fields including nested
    // mutations) must NOT be proved and must fail when run.
    let failing = "\
use std.bits (u8)
use std.test (Failed, expect)

struct Boxed {
  n: u8
  flag: bool
}

struct Outer {
  inner: Boxed
}

fn opaque_false(x: u8) -> bool {
  y = x
  y != x
}

fn test_failing_try(x: u8) -> Result[(), Failed] {
  try expect { x < 10 }
  expect { true }
}

fn test_and_opaque_false(x: u8) -> Result[(), Failed] {
  expect { true and opaque_false(x) }
}

fn test_early_return_err(x: u8) -> Result[(), Failed] {
  if x >= 10 { return expect { false } }
  expect { true }
}

fn test_mut_flag_field(b: bool) -> Result[(), Failed] {
  mut s = Boxed(n: 0, flag: b)
  if s.flag {
    s.flag = false
    expect { s.flag }
  } else {
    expect { true }
  }
}

fn test_mut_int_field(x: u8) -> Result[(), Failed] {
  mut s = Boxed(n: x, flag: true)
  if s.n < 10 {
    s.n = 20
    expect { s.n < 10 }
  } else {
    expect { true }
  }
}

fn test_mut_flag_aliased(b: bool) -> Result[(), Failed] {
  mut s = Boxed(n: 0, flag: b)
  c = s.flag
  s.flag = false
  expect { c == s.flag }
}

fn test_mut_nested_loop_and_struct(x: u8) -> Result[(), Failed] {
  mut o = Outer(inner: Boxed(n: x, flag: true))
  if o.inner.n < 10 {
    loop i in 0..1 {
      o.inner.n = 20
    }
    expect { o.inner.n < 10 }
  } else {
    expect { true }
  }
}
";
    let dir = project("failing_tricky", failing);
    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(1), "{}{}", stdout(&ran), stderr(&ran));
    let out = stdout(&ran);
    for name in [
        "test_failing_try",
        "test_and_opaque_false",
        "test_early_return_err",
        "test_mut_flag_field",
        "test_mut_int_field",
        "test_mut_flag_aliased",
        "test_mut_nested_loop_and_struct",
    ] {
        assert!(
            out.contains(&format!("failed x_test.smith {name}\n")),
            "expected {name} to fail:\n{out}"
        );
        assert!(!out.contains("(proved)"), "{out}");
    }
}

/// Generates a random boolean expression over parameters `b0, b1: bool` and
/// `x, y: u8` (guaranteed to typecheck without overflow or redundant range
/// comparisons).
fn gen_bool_expr(g: &mut Gen, depth: usize) -> String {
    if depth == 0 || g.one_in(3) {
        match g.below(10) {
            0 => "b0".to_string(),
            1 => "b1".to_string(),
            2 => "true".to_string(),
            3 => "false".to_string(),
            4 => {
                let op = *g.pick(&["<", "<=", "==", "!=", ">", ">="]);
                format!("(x {op} y)")
            }
            5 => {
                let op = *g.pick(&["<", "<=", "==", "!=", ">", ">="]);
                let k = 1 + g.below(254);
                format!("(x {op} {k})")
            }
            6 => {
                let op = *g.pick(&["<", "<=", "==", "!=", ">", ">="]);
                let k = 1 + g.below(254);
                format!("(y {op} {k})")
            }
            7 => "(not not b0 == b0)".to_string(),
            8 => "((x < y) == (y > x))".to_string(),
            _ => "(x < y or x == y or x > y)".to_string(),
        }
    } else {
        match g.below(5) {
            0 => format!("(not {})", gen_bool_expr(g, depth - 1)),
            1 => format!(
                "({} and {})",
                gen_bool_expr(g, depth - 1),
                gen_bool_expr(g, depth - 1)
            ),
            2 => format!(
                "({} or {})",
                gen_bool_expr(g, depth - 1),
                gen_bool_expr(g, depth - 1)
            ),
            3 => format!(
                "({} == {})",
                gen_bool_expr(g, depth - 1),
                gen_bool_expr(g, depth - 1)
            ),
            _ => format!(
                "({} != {})",
                gen_bool_expr(g, depth - 1),
                gen_bool_expr(g, depth - 1)
            ),
        }
    }
}

/// Generates a random property body over `(b0: bool, b1: bool, x: u8, y: u8)`.
fn gen_property_body(g: &mut Gen) -> String {
    match g.below(4) {
        0 => format!("  expect {{ {} }}", gen_bool_expr(g, 2)),
        1 => {
            let cond = gen_bool_expr(g, 1);
            let a = gen_bool_expr(g, 1);
            let b = gen_bool_expr(g, 1);
            format!(
                "  if {cond} {{\n    expect {{ {a} }}\n  }} else {{\n    expect {{ {b} }}\n  }}"
            )
        }
        2 => {
            let a = gen_bool_expr(g, 1);
            let b = gen_bool_expr(g, 1);
            format!("  try expect {{ {a} }}\n  expect {{ {b} }}")
        }
        _ => {
            let k = 1 + g.below(100);
            let delta = 1 + g.below(50);
            let op = *g.pick(&["<", "<=", ">", ">="]);
            format!(
                "  if x < {k} {{\n    z = x + {delta}\n    expect {{ z {op} x }}\n  }} else {{\n    expect {{ x >= {k} }}\n  }}"
            )
        }
    }
}

/// Soundness property: no property is reported proved that a run would fail.
/// For every generated property that `smith test` reports as `(proved)`,
/// running its body 1,000 times on random inputs passes every single run.
fn every_proved_generated_property_passes_1000_runs() {
    const BATCH: usize = 20;
    let gen_batch = |g: &mut Gen| -> (Vec<String>, u64) {
        let bodies = (0..BATCH).map(|_| gen_property_body(g)).collect();
        (bodies, g.below(1 << 30) as u64)
    };
    let total_proved = std::cell::Cell::new(0usize);
    generate::check(12511, 2, gen_batch, |(bodies, seed)| {
        let mut test_src = String::from("use std.bits (u8)\nuse std.test (Failed, expect)\n\n");
        for (i, body) in bodies.iter().enumerate() {
            test_src.push_str(&format!(
                "fn test_g_{i}(b0: bool, b1: bool, x: u8, y: u8) -> Result[(), Failed] {{\n{body}\n}}\n\n"
            ));
        }
        let dir = project("soundness_check", &test_src);
        let ran = smith(&dir, &["test", "--seed", &seed.to_string()]);
        let out = stdout(&ran);
        assert!(
            out.contains("test_g_0"),
            "generated batch failed to compile:\n{}\n{test_src}",
            stderr(&ran)
        );
        let proved_indices: Vec<usize> = (0..BATCH)
            .filter(|i| out.contains(&format!("passed x_test.smith test_g_{i} (proved)\n")))
            .collect();
        total_proved.set(total_proved.get() + proved_indices.len());
        if proved_indices.is_empty() {
            return;
        }
        // Run every proved property 1,000 times on random inputs via `smith run`.
        let mut runner = String::from(
            "use std.bits (u8)\nuse std.console (console, print)\nuse std.random (Key, random, seeded, split)\nuse std.test (Failed, expect)\n\n",
        );
        for &i in &proved_indices {
            runner.push_str(&format!(
                "fn check_{i}(b0: bool, b1: bool, x: u8, y: u8) -> Result[(), Failed] {{\n{}\n}}\n\n",
                bodies[i]
            ));
        }
        runner.push_str(&format!(
            "fn run_all() -> Result[(), Failed] <alloc> {{\n  mut k = seeded({seed})\n  loop round in 0..1000 {{\n    (k0, k1) = split(take k)\n    k = k1\n    (kb0, kr1) = split(take k0)\n    (kb1, kr2) = split(take kr1)\n    (kx, ky) = split(take kr2)\n    b0: bool = random(take kb0)\n    b1: bool = random(take kb1)\n    x: u8 = random(take kx)\n    y: u8 = random(take ky)\n"
        ));
        for &i in &proved_indices {
            runner.push_str(&format!("    try check_{i}(b0, b1, x, y)\n"));
        }
        runner.push_str(
            "  }\n  .ok(())\n}\n\nfn main() <console, alloc> {\n  match run_all() {\n    .ok(_) { print(\"ok\") }\n    .err(_) { print(\"failed\") }\n  }\n}\n",
        );
        let run_dir = crate::cli::folder("soundness_1000");
        std::fs::write(run_dir.join("main.smith"), &runner).unwrap();
        let exec = smith(&run_dir, &["run", "main.smith"]);
        assert_eq!(
            exec.status.code(),
            Some(0),
            "runner failed to compile/run:\nstdout: {}\nstderr: {}\nrunner:\n{runner}",
            stdout(&exec),
            stderr(&exec)
        );
        assert_eq!(
            stdout(&exec).trim(),
            "ok",
            "a proved property failed within 1,000 runs!\nrunner:\n{runner}"
        );
    });
    assert!(
        total_proved.get() > 0,
        "expected at least one generated property to be proved"
    );
}

/// In a mixed test suite containing both a proved property and an unprovable
/// property, the proved property is not lowered into the compiled test
/// program at all (neither its wrapper nor its property runner appears in the
/// scalar functions), while the unprovable property is lowered and run.
fn proved_property_is_not_lowered_into_the_mixed_test_program() {
    let source = "\
use std.test (Failed, expect)

fn id(b: bool) -> bool {
  c = b
  c
}

fn test_not_not(b: bool) -> Result[(), Failed] {
  expect { not not b == b }
}

fn test_runs(b: bool) -> Result[(), Failed] {
  expect { id(b) == b }
}
";
    let tests = smith::testing::read(source).unwrap();
    let chosen: Vec<(usize, &str)> = tests
        .tests
        .iter()
        .enumerate()
        .map(|(k, t)| (k, t.name.as_str()))
        .collect();
    let wrapped = tests.module(source, &chosen);
    let file = smith::testing::File {
        module: "x_test",
        tests: &tests,
        chosen: &chosen,
    };
    let program_src = smith::testing::program(&[file], 2, 1);
    let files = |name: &str| (name == "x_test").then(|| wrapped.clone());
    let project = smith::Project {
        files: &files,
        entry: None,
    };
    let (program, proved) = smith::lower_tests(program_src.as_bytes(), &project).unwrap();
    assert!(proved.contains(&0), "expected test 0 to be proved: {proved:?}");
    assert!(
        !proved.contains(&1),
        "expected test 1 not to be proved: {proved:?}"
    );
    let names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
    for absent in ["smith_property_0", "smith_test_0", "test_not_not"] {
        assert!(
            !names.iter().any(|n| n.contains(absent)),
            "proved property `{absent}` should not be lowered into the test program: {names:?}"
        );
    }
    for present in ["smith_property_1", "smith_test_1", "test_runs"] {
        assert!(
            names.iter().any(|n| n.contains(present)),
            "unproved property `{present}` should be lowered into the test program: {names:?}"
        );
    }
}


