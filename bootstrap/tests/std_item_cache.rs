//! Embedded `std/` module items loaded lazily are lexed and parsed at most once
//! per process and shared across builds, with identical diagnostics and
//! executable bytes whether cold or warm, while project modules and overridden
//! `std/` modules bypass the embedded cache.

use smith::scalar;
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "embedded_std_items_parsed_once_across_builds",
        embedded_std_items_parsed_once_across_builds,
    ),
    (
        "cold_and_warm_cache_produce_identical_bytes_and_diagnostics",
        cold_and_warm_cache_produce_identical_bytes_and_diagnostics,
    ),
    (
        "project_modules_and_std_overrides_bypass_cache",
        project_modules_and_std_overrides_bypass_cache,
    ),
];

fn emit_scalar(program: scalar::Program, target: Target) -> Vec<u8> {
    let program = scalar::inline(scalar::tail(program));
    let program = scalar::trim(program);
    let program = scalar::thread(program);
    let program = scalar::fold(program);
    let program = scalar::common(program);
    let program = scalar::remove(program);
    target.emit_parts(&program).0
}

fn embedded_std_items_parsed_once_across_builds() {
    let prog_a = b"\
use std.console (Console, print)
use std.map (Map, update)
use std.text (words)

fn main() <Console, Alloc> {
  mut counts: Map[str, Nat] = []
  loop w in words(\"alpha beta alpha\") {
    update(mut counts, w, 1, fn(n) { if n < 1000 { n + 1 } else { n } })
  }
  print(\"{counts.size}\")
}
";
    let prog_b = b"\
use std.console (Console, print)
use std.text (words)
use std.map (Map, update)

fn main() <Console, Alloc> {
  mut counts: Map[str, Nat] = []
  loop w in words(\"one two three\") {
    update(mut counts, w, 1, fn(n) { if n < 1000 { n + 1 } else { n } })
  }
  print(\"{counts.size}\")
}
";

    smith::check(prog_a).expect("prog_a checks");
    smith::check(prog_b).expect("prog_b checks");

    assert_eq!(
        smith::std_item_parse_count("std.text", "words"),
        1,
        "std.text.words must be lexed and parsed only once across builds"
    );
    assert_eq!(
        smith::std_item_parse_count("std.map", "update"),
        1,
        "std.map.update must be lexed and parsed only once across builds"
    );
}

fn cold_and_warm_cache_produce_identical_bytes_and_diagnostics() {
    // Program A imports std.map then std.text; Program B imports std.text alone.
    let prog_a = b"\
use std.console (Console, print)
use std.map (Map, update)
use std.text (words)

fn main() <Console, Alloc> {
  mut counts: Map[str, Nat] = []
  loop w in words(\"alpha beta alpha\") {
    update(mut counts, w, 1, fn(n) { if n < 1000 { n + 1 } else { n } })
  }
  print(\"{counts.size}\")
}
";
    let prog_b = b"\
use std.console (Console, print)
use std.text (words)

fn main() <Console, Alloc> {
  mut n: u64 = 0
  loop _ in words(\"hello smith\") {
    if n < 1000 { n = n + 1 }
  }
  print(\"{n}\")
}
";
    let target = Target::ALL[0];

    // Warm the cache via Program A, then compile Program B (different import order).
    let cached_a = smith::compile(prog_a, target).expect("cached prog_a compiles");
    let cached_b = smith::compile(prog_b, target).expect("cached prog_b compiles");

    // Compile both bypassing the embedded cache via `lower_project` (`replace_module`).
    let uncached_a = emit_scalar(
        smith::lower_project(
            prog_a,
            &[
                ("std.map", smith::library_text("map")),
                ("std.text", smith::library_text("text")),
            ],
        )
        .expect("uncached prog_a lowers"),
        target,
    );
    let uncached_b = emit_scalar(
        smith::lower_project(prog_b, &[("std.text", smith::library_text("text"))])
            .expect("uncached prog_b lowers"),
        target,
    );

    assert_eq!(
        cached_a, uncached_a,
        "cached and uncached executable bytes must match for prog_a"
    );
    assert_eq!(
        cached_b, uncached_b,
        "cached and uncached executable bytes must match for prog_b regardless of import order"
    );

    // Diagnostics must also match identically between cached and uncached builds.
    let bad_prog = b"\
use std.text (words)

fn main() <Alloc> {
  _ = words(42)
}
";
    let cached_errs = smith::check(bad_prog).expect_err("bad_prog must fail");
    let uncached_errs =
        smith::check_with_module(bad_prog, "text", smith::library_text("text"))
            .expect_err("uncached bad_prog must fail");
    assert_eq!(
        cached_errs, uncached_errs,
        "diagnostics must be identical whether the embedded std cache is used or bypassed"
    );
}

fn project_modules_and_std_overrides_bypass_cache() {
    // 1. Project modules are never cached: edits take effect immediately.
    let entry = b"\
use std.console (Console, print)
use helper (answer)

fn main() <Console, Alloc> {
  print(\"{answer()}\")
}
";
    let v1 = smith::lower_project(entry, &[("helper", "pub fn answer() -> u64 { 1 }\n")])
        .expect("v1 lowers");
    let v2 = smith::lower_project(entry, &[("helper", "pub fn answer() -> u64 { 2 }\n")])
        .expect("v2 lowers");
    let out1 = scalar::run(&v1).stdout;
    let out2 = scalar::run(&v2).stdout;
    assert_eq!(out1, b"1\n");
    assert_eq!(out2, b"2\n");

    // 2. `with_module` overrides bypass the embedded std cache immediately.
    let uses_custom_decode = b"\
use std.base64 (decode)

fn main() {
  x: u64 = decode()
  _ = x
}
";
    // First warm embedded `std.base64`.
    let _ = smith::check(b"use std.base64 (decode)\nfn main() <Alloc> { _ = decode(\"AA==\") }\n");
    // Overriding `std.base64` via `with_module` must see the custom `decode() -> u64`.
    smith::check_with_module(
        uses_custom_decode,
        "base64",
        "pub fn decode() -> u64 { 7 }\n",
    )
    .expect("with_module override must bypass embedded std cache");

    // 3. `replace_module` overrides (via `lower_project`) bypass the embedded std cache.
    let uses_replaced = b"\
use std.console (Console, print)
use std.base64 (decode)

fn main() <Console, Alloc> {
  print(\"{decode()}\")
}
";
    let replaced = smith::lower_project(
        uses_replaced,
        &[("std.base64", "pub fn decode() -> u64 { 99 }\n")],
    )
    .expect("replace_module override lowers");
    assert_eq!(scalar::run(&replaced).stdout, b"99\n");

    // 4. `smith test` overrides `std.random` with `tested_random()` and must not
    //    be served from the embedded `std.random` cache.
    smith::check(b"use std.random (bits, seeded)\nfn main() {\n  _ = bits(seeded(1))\n}\n")
        .expect("embedded std.random checks");
    let before_random = smith::std_item_parse_count("std.random", "bits");
    assert_eq!(before_random, 1);
    let empty_project = smith::Project {
        files: &|_: &str| None,
        entry: None,
    };
    let tested_prog = b"\
use std.random (bits, seeded)
use std.console (Console, print)

fn main() <Console, Alloc> {
  print(\"{bits(seeded(1))}\")
}
";
    let (test_program, _) =
        smith::lower_tests(tested_prog, &empty_project).expect("smith test lowers");
    assert_eq!(
        smith::std_item_parse_count("std.random", "bits"),
        before_random,
        "smith test must bypass the embedded std.random cache"
    );
    assert!(
        !scalar::run(&test_program).stdout.is_empty(),
        "smith test program runs with overridden std.random"
    );
}
