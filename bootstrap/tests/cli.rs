//! The `smith build` and `smith run` commands, and the cases in `cases/`.
//!
//! A case is a `.smith` file with either a `.out` file beside it, holding
//! what the program prints, or a `.err` file, holding the error that
//! building it reports.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use smith::target::Target;

use crate::Test;
use crate::targets::{self, any, case_files, updating};

pub const ONCE: &[Test] = &[
    (
        "the_cases_build_or_report_their_error_part_1_of_16",
        || cases_build_or_report_their_error(0),
    ),
    (
        "the_cases_build_or_report_their_error_part_2_of_16",
        || cases_build_or_report_their_error(1),
    ),
    (
        "the_cases_build_or_report_their_error_part_3_of_16",
        || cases_build_or_report_their_error(2),
    ),
    (
        "the_cases_build_or_report_their_error_part_4_of_16",
        || cases_build_or_report_their_error(3),
    ),
    (
        "the_cases_build_or_report_their_error_part_5_of_16",
        || cases_build_or_report_their_error(4),
    ),
    (
        "the_cases_build_or_report_their_error_part_6_of_16",
        || cases_build_or_report_their_error(5),
    ),
    (
        "the_cases_build_or_report_their_error_part_7_of_16",
        || cases_build_or_report_their_error(6),
    ),
    (
        "the_cases_build_or_report_their_error_part_8_of_16",
        || cases_build_or_report_their_error(7),
    ),
    (
        "the_cases_build_or_report_their_error_part_9_of_16",
        || cases_build_or_report_their_error(8),
    ),
    (
        "the_cases_build_or_report_their_error_part_10_of_16",
        || cases_build_or_report_their_error(9),
    ),
    (
        "the_cases_build_or_report_their_error_part_11_of_16",
        || cases_build_or_report_their_error(10),
    ),
    (
        "the_cases_build_or_report_their_error_part_12_of_16",
        || cases_build_or_report_their_error(11),
    ),
    (
        "the_cases_build_or_report_their_error_part_13_of_16",
        || cases_build_or_report_their_error(12),
    ),
    (
        "the_cases_build_or_report_their_error_part_14_of_16",
        || cases_build_or_report_their_error(13),
    ),
    (
        "the_cases_build_or_report_their_error_part_15_of_16",
        || cases_build_or_report_their_error(14),
    ),
    (
        "the_cases_build_or_report_their_error_part_16_of_16",
        || cases_build_or_report_their_error(15),
    ),
    (
        "build_writes_the_executable_to_the_folder_it_ran_in",
        build_writes_the_executable_to_the_folder_it_ran_in,
    ),
    (
        "smith_build_twice_writes_identical_bytes",
        smith_build_twice_writes_identical_bytes,
    ),
    (
        "main_smith_is_the_entry_and_takes_the_folder_name",
        main_smith_is_the_entry_and_takes_the_folder_name,
    ),
    (
        "an_unknown_target_is_an_error_that_names_the_targets",
        an_unknown_target_is_an_error_that_names_the_targets,
    ),
    (
        "run_rejects_a_target_other_than_this_machine",
        run_rejects_a_target_other_than_this_machine,
    ),
    ("a_file_must_be_named_smith", a_file_must_be_named_smith),
    (
        "timings_list_every_stage_in_order_and_change_nothing_else_part_1_of_2",
        || timings_list_every_stage_in_order_and_change_nothing_else(0),
    ),
    (
        "timings_list_every_stage_in_order_and_change_nothing_else_part_2_of_2",
        || timings_list_every_stage_in_order_and_change_nothing_else(1),
    ),
    (
        "a_failed_build_lists_the_stages_that_ran_after_its_errors",
        a_failed_build_lists_the_stages_that_ran_after_its_errors,
    ),
    (
        "timings_stages_sum_to_total_for_single_and_multi_file_programs",
        timings_stages_sum_to_total_for_single_and_multi_file_programs,
    ),
];

/// The tests whose result depends on the kind of machine they run on.
pub const MACHINE: &[Test] = &[
    (
        "the_cases_run_as_their_out_files_say",
        the_cases_run_as_their_out_files_say,
    ),
    (
        "without_a_flag_the_target_is_this_machine",
        without_a_flag_the_target_is_this_machine,
    ),
    (
        "run_prints_the_timings_before_the_program_runs",
        run_prints_the_timings_before_the_program_runs,
    ),
    (
        "run_leaves_no_executable_in_cwd_or_beside_source",
        run_leaves_no_executable_in_cwd_or_beside_source,
    ),
];

const HELLO: &str = "use std.console (Console, print)\n\nfn main() <Console> { print(\"hello world\") }\n";

/// A new, empty folder for one test.
pub fn folder(name: &str) -> PathBuf {
    let dir = crate::scratch::path("cli").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn smith(dir: &Path, args: &[&str]) -> Output {
    crate::clock::output_within(
        Command::new(env!("CARGO_BIN_EXE_smith"))
            .args(args)
            .current_dir(dir),
        true,
    )
    .unwrap()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// `smith build` for a target, of a file in the folder.
fn build(dir: &Path, target: Target, file: &str) -> Output {
    smith(dir, &["build", "--target", target.name(), file])
}

/// Every case builds for every target and starts the compiler each time, which
/// costs the test the time of starting a program, so the cases are shared by
/// sixteen tests, and none computes for near the limit.
/// The cases whose place in the order is `part` more than a multiple of sixteen.
fn cases_build_or_report_their_error(part: usize) {
    for source in case_files().into_iter().skip(part).step_by(16) {
        let name = source.file_stem().unwrap().to_str().unwrap();
        let file = format!("{name}.smith");
        let out = source.with_extension("out");
        let err = source.with_extension("err");
        for target in targets::buildable() {
            let dir = folder(name);
            std::fs::copy(&source, dir.join(&file)).unwrap();
            let built = build(&dir, target, &file);
            let shown = format!("{file} for {}", target.name());
            let executable = target.executable_name(name);
            if updating() {
                update(&source, &built);
                break;
            }
            if out.exists() {
                assert!(built.status.success(), "{shown}: {}", stderr(&built));
                assert!(
                    dir.join(&executable).is_file(),
                    "{shown} writes {executable}"
                );
            } else {
                assert!(!built.status.success(), "{shown} is rejected");
                let expected = std::fs::read_to_string(&err)
                    .unwrap_or_else(|_| panic!("{file} has a .out or .err file beside it"));
                assert_eq!(stderr(&built), expected, "{shown}");
                assert!(
                    !dir.join(&executable).exists(),
                    "{shown} writes no executable"
                );
            }
        }
    }
}

fn the_cases_run_as_their_out_files_say() {
    if updating() {
        return;
    }
    for target in targets::runnable() {
        for source in cases("out") {
            // The executable is built here only to be noted for a fingerprint: a
            // run is made by `smith run`, which builds the case itself.
            if targets::fingerprinting() {
                let built = targets::build(&std::fs::read(&source).unwrap(), target);
                let expected = std::fs::read(source.with_extension("out")).unwrap();
                targets::record(target, &[&built.unwrap(), &expected]);
                continue;
            }
            let name = source.file_stem().unwrap().to_str().unwrap();
            let file = format!("{name}.smith");
            let dir = folder(name);
            std::fs::copy(&source, dir.join(&file)).unwrap();
            let ran = smith(&dir, &["run", "--target", target.name(), &file]);
            assert_eq!(ran.status.code(), Some(0), "{file}: {}", stderr(&ran));
            let expected = std::fs::read(source.with_extension("out")).unwrap();
            assert_eq!(ran.stdout, expected, "{file} for {}", target.name());
        }
    }
}

/// Rewrites a case's expected output from what building it gave: the
/// errors in its `.err` file, or what the evaluator says the program prints
/// in its `.out` file.
fn update(source: &Path, built: &Output) {
    let out = source.with_extension("out");
    let err = source.with_extension("err");
    let (write, remove, bytes) = if built.status.success() {
        let program = smith::lower(&std::fs::read(source).unwrap()).unwrap();
        let program = smith::scalar::passes(&program);
        (out, err, smith::scalar::run(&program).stdout)
    } else {
        (err, out, built.stderr.clone())
    };
    std::fs::write(write, bytes).unwrap();
    if remove.exists() {
        std::fs::remove_file(remove).unwrap();
    }
}

fn build_writes_the_executable_to_the_folder_it_ran_in() {
    let dir = folder("work");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/hello.smith"), HELLO).unwrap();
    std::fs::write(dir.join("hello"), "an old file").unwrap();
    let built = build(&dir, any(), "src/hello.smith");
    assert!(built.status.success(), "{}", stderr(&built));
    assert!(!dir.join("src/hello").exists());
    assert_ne!(std::fs::read(dir.join("hello")).unwrap(), b"an old file");
}

fn smith_build_twice_writes_identical_bytes() {
    let first = folder("first");
    let second = folder("second");
    for dir in [&first, &second] {
        std::fs::write(dir.join("hello.smith"), HELLO).unwrap();
        let built = build(dir, any(), "hello.smith");
        assert!(built.status.success(), "{}", stderr(&built));
    }
    let bytes = std::fs::read(first.join("hello")).unwrap();
    assert_eq!(bytes, std::fs::read(second.join("hello")).unwrap());
    let again = build(&first, any(), "hello.smith");
    assert!(again.status.success());
    assert_eq!(bytes, std::fs::read(first.join("hello")).unwrap());
}

fn main_smith_is_the_entry_and_takes_the_folder_name() {
    let dir = folder("greeter");
    std::fs::write(dir.join("main.smith"), HELLO).unwrap();
    let built = smith(&dir, &["build", "--target", any().name()]);
    assert!(built.status.success(), "{}", stderr(&built));
    assert!(dir.join("greeter").is_file());
}

fn without_a_flag_the_target_is_this_machine() {
    if targets::fingerprinting() {
        return targets::record_for_every_target(HELLO.as_bytes());
    }
    let dir = folder("host");
    std::fs::write(dir.join("hello.smith"), HELLO).unwrap();
    let built = smith(&dir, &["build", "hello.smith"]);
    match Target::host() {
        Some(host) if targets::runnable().contains(&host) => {
            assert!(built.status.success(), "{}", stderr(&built));
            let ran = smith(&dir, &["run", "hello.smith"]);
            assert_eq!(ran.status.code(), Some(0));
            assert_eq!(ran.stdout, b"hello world\n");
        }
        Some(host) => {
            assert!(!built.status.success());
            assert!(stderr(&built).contains(host.name()), "{}", stderr(&built));
        }
        None => assert!(stderr(&built).contains("is not a target")),
    }
}

fn an_unknown_target_is_an_error_that_names_the_targets() {
    let dir = folder("unknown");
    std::fs::write(dir.join("hello.smith"), HELLO).unwrap();
    let built = smith(&dir, &["build", "--target", "vax", "hello.smith"]);
    assert!(!built.status.success());
    for target in Target::ALL {
        assert!(stderr(&built).contains(target.name()), "{}", stderr(&built));
    }
}

fn run_rejects_a_target_other_than_this_machine() {
    let dir = folder("other");
    std::fs::write(dir.join("hello.smith"), HELLO).unwrap();
    let other = Target::ALL
        .iter()
        .find(|t| Target::host() != Some(**t))
        .unwrap()
        .name();
    let ran = smith(&dir, &["run", "--target", other, "hello.smith"]);
    assert!(!ran.status.success());
    assert!(stderr(&ran).contains(other), "{}", stderr(&ran));
    assert!(!dir.join("hello").exists());
}

fn a_file_must_be_named_smith() {
    let dir = folder("named");
    std::fs::write(dir.join("hello.txt"), HELLO).unwrap();
    let built = build(&dir, any(), "hello.txt");
    assert!(!built.status.success());
    assert_eq!(
        std::fs::read_to_string(dir.join("hello.txt")).unwrap(),
        HELLO
    );
}

/// The stage lines of a `--timings` report: each stage's name and its time
/// in milliseconds, with `total` last.
pub fn timing_lines(text: &str) -> Vec<(String, f64)> {
    let lines: Vec<&str> = text.lines().collect();
    let first = lines
        .iter()
        .position(|l| l.starts_with("read "))
        .unwrap_or_else(|| panic!("no timings in {text:?}"));
    lines[first..]
        .iter()
        .map(|l| {
            let mut words = l.split_whitespace();
            let name = words.next().unwrap().to_string();
            let time = words.next().unwrap().parse().unwrap();
            assert_eq!(words.next(), Some("ms"), "{l}");
            assert_eq!(words.next(), None, "{l}");
            (name, time)
        })
        .collect()
}

const STAGES: [&str; 14] = [
    "read", "lex", "prepare", "parse", "check", "inline", "trim", "thread", "fold", "common",
    "hoist", "remove", "emit", "write",
];

/// The cases with a file of this extension beside them.
pub fn cases(extension: &str) -> Vec<PathBuf> {
    let found: Vec<_> = case_files()
        .into_iter()
        .filter(|p| p.with_extension(extension).exists())
        .collect();
    assert!(!found.is_empty());
    found
}

fn timings_list_every_stage_in_order_and_change_nothing_else(part: usize) {
    // The cases are shared by the two parts, each taking every other one.
    for source in cases("out").into_iter().skip(part).step_by(2) {
        let name = source.file_stem().unwrap().to_str().unwrap();
        let file = format!("{name}.smith");
        let plain = folder("plain");
        let timed = folder("timed");
        for dir in [&plain, &timed] {
            std::fs::copy(&source, dir.join(&file)).unwrap();
        }
        let target = any().name();
        let without = smith(&plain, &["build", "--target", target, &file]);
        let with = smith(&timed, &["--timings", "build", "--target", target, &file]);
        assert!(without.status.success() && with.status.success(), "{file}");
        assert!(without.stderr.is_empty(), "{file}: {}", stderr(&without));
        assert!(with.stdout.is_empty(), "{file}");
        assert_eq!(
            std::fs::read(plain.join(name)).unwrap(),
            std::fs::read(timed.join(name)).unwrap(),
            "{file}"
        );
        let lines = timing_lines(&stderr(&with));
        let names: Vec<&str> = lines.iter().map(|(n, _)| n.as_str()).collect();
        let mut expected = STAGES.to_vec();
        expected.push("total");
        assert_eq!(names, expected, "{file}");
        let (_, total) = lines.last().unwrap();
        assert!(lines.iter().all(|(_, t)| t <= total), "{file}: {lines:?}");
    }
}

fn a_failed_build_lists_the_stages_that_ran_after_its_errors() {
    for source in cases("err") {
        let name = source.file_stem().unwrap().to_str().unwrap();
        let file = format!("{name}.smith");
        let dir = folder(name);
        std::fs::copy(&source, dir.join(&file)).unwrap();
        let built = smith(
            &dir,
            &["--timings", "build", "--target", any().name(), &file],
        );
        assert!(!built.status.success(), "{file}");
        let text = stderr(&built);
        let errors = std::fs::read_to_string(source.with_extension("err")).unwrap();
        assert!(text.starts_with(&errors), "{file}: {text}");
        let lines = timing_lines(&text[errors.len()..]);
        let names: Vec<&str> = lines.iter().map(|(n, _)| n.as_str()).collect();
        let (last, ran) = names.split_last().unwrap();
        assert_eq!(*last, "total", "{file}");
        assert!(!ran.is_empty() && ran.len() < STAGES.len(), "{file}");
        assert_eq!(ran, &STAGES[..ran.len()], "{file}");
        assert!(!dir.join(name).exists(), "{file}");
    }
}

fn run_prints_the_timings_before_the_program_runs() {
    if targets::fingerprinting() {
        return targets::record_for_every_target(HELLO.as_bytes());
    }
    if !Target::host().is_some_and(|host| targets::runnable().contains(&host)) {
        return;
    }
    let dir = folder("run_timings");
    std::fs::write(dir.join("hello.smith"), HELLO).unwrap();
    let ran = crate::clock::output_within(
        Command::new("sh")
            .args(["-c", "\"$0\" --timings run hello.smith 2>&1"])
            .arg(env!("CARGO_BIN_EXE_smith"))
            .current_dir(&dir),
        true,
    )
    .unwrap();
    assert_eq!(ran.status.code(), Some(0));
    let text = String::from_utf8(ran.stdout).unwrap();
    let output = text
        .strip_suffix("hello world\n")
        .expect("the program ran last");
    let names: Vec<_> = timing_lines(output).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names.last().map(String::as_str), Some("total"));
}

fn timings_stages_sum_to_total_for_single_and_multi_file_programs() {
    let run_cached = |dir: &Path, cache: &Path, args: &[&str]| -> Output {
        crate::clock::output_within(
            Command::new(env!("CARGO_BIN_EXE_smith"))
                .args(args)
                .env("SMITH_CACHE_DIR", cache)
                .current_dir(dir),
            true,
        )
        .unwrap()
    };
    let assert_sum = |label: &str, out: &Output, expected_stages: &[&str]| {
        assert!(out.status.success(), "{label}: {}", stderr(out));
        let lines = timing_lines(&stderr(out));
        let names: Vec<&str> = lines.iter().map(|(n, _)| n.as_str()).collect();
        let mut expected = expected_stages.to_vec();
        expected.push("total");
        assert_eq!(names, expected, "{label}");
        assert!(!names.contains(&"other"), "{label}: unexpected `other`");
        let ((_, total), stages) = lines.split_last().unwrap();
        let sum: f64 = stages.iter().map(|(_, t)| *t).sum();
        let tolerance = (0.5_f64).max(*total * 0.05);
        assert!(
            (*total - sum).abs() <= tolerance,
            "{label}: stages sum to {sum:.2} ms vs total {total:.2} ms (diff {:.2} ms, tol {tolerance:.2} ms): {lines:?}",
            *total - sum
        );
    };

    let target = any().name();
    let check_stages = ["read", "lex", "prepare", "parse", "check"];

    // Single-file program: cold build, warm build, warm check.
    let single = folder("timings_sum_single");
    let cache = folder("timings_sum_cache");
    std::fs::write(single.join("hello.smith"), HELLO).unwrap();
    assert_sum(
        "single cold build",
        &run_cached(&single, &cache, &["--timings", "build", "--target", target, "hello.smith"]),
        &STAGES,
    );
    assert_sum(
        "single warm build",
        &run_cached(&single, &cache, &["--timings", "build", "--target", target, "hello.smith"]),
        &STAGES,
    );
    assert_sum(
        "single warm check",
        &run_cached(&single, &cache, &["--timings", "check", "hello.smith"]),
        &check_stages,
    );

    // Multi-file program (with an imported module and an unreached module):
    // cold build, warm build, whole-project check.
    let multi = folder("timings_sum_multi");
    std::fs::write(
        multi.join("helper.smith"),
        "pub fn add(a: u8, b: u8) -> u16 { a + b }\n",
    )
    .unwrap();
    std::fs::write(
        multi.join("unused_mod.smith"),
        "pub fn keep(a: u8) -> u8 { a }\n",
    )
    .unwrap();
    std::fs::write(
        multi.join("main.smith"),
        "use std.console (Console, print)\nuse helper (add)\nfn main() <Console> { print(\"{add(1, 2)}\") }\n",
    )
    .unwrap();
    assert_sum(
        "multi cold build",
        &run_cached(&multi, &cache, &["--timings", "build", "--target", target, "main.smith"]),
        &STAGES,
    );
    assert_sum(
        "multi warm build",
        &run_cached(&multi, &cache, &["--timings", "build", "--target", target, "main.smith"]),
        &STAGES,
    );
    assert_sum(
        "multi warm check",
        &run_cached(&multi, &cache, &["--timings", "check"]),
        &check_stages,
    );
}

fn run_leaves_no_executable_in_cwd_or_beside_source() {
    if targets::fingerprinting() {
        return targets::record_for_every_target(HELLO.as_bytes());
    }
    if !Target::host().is_some_and(|host| targets::runnable().contains(&host)) {
        return;
    }

    let src_dir = folder("run_abs_src");
    let cwd = folder("run_abs_cwd");
    let abs_hello = src_dir.join("emit_runtime.smith");
    let abs_fail = src_dir.join("fail_exit.smith");
    std::fs::write(&abs_hello, HELLO).unwrap();
    std::fs::write(
        &abs_fail,
        "use std.console (Console, print)\n\nfn main() -> Result[(), str] <Console, Alloc> {\n  print(\"before fail\")\n  .err(\"boom\")\n}\n",
    )
    .unwrap();

    let entries_of = |dir: &Path| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };

    // Running an absolute path from a clean empty cwd must leave zero files in
    // cwd and nothing beside the source file.
    let ran = smith(&cwd, &["run", abs_hello.to_str().unwrap()]);
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    assert_eq!(ran.stdout, b"hello world\n");
    assert!(
        entries_of(&cwd).is_empty(),
        "smith run polluted cwd: {:?}",
        entries_of(&cwd)
    );
    assert_eq!(
        entries_of(&src_dir),
        vec!["emit_runtime.smith", "fail_exit.smith"]
    );

    // Non-zero exit must still propagate exit code and leave zero files behind.
    let failed = smith(&cwd, &["run", abs_fail.to_str().unwrap()]);
    assert_eq!(failed.status.code(), Some(1), "{}", stderr(&failed));
    assert_eq!(failed.stdout, b"before fail\n");
    assert!(
        entries_of(&cwd).is_empty(),
        "smith run (non-zero exit) polluted cwd: {:?}",
        entries_of(&cwd)
    );
    assert_eq!(
        entries_of(&src_dir),
        vec!["emit_runtime.smith", "fail_exit.smith"]
    );

    // Running a relative path in-place also leaves no compiled binary behind.
    let rel = smith(&src_dir, &["run", "emit_runtime.smith"]);
    assert_eq!(rel.status.code(), Some(0), "{}", stderr(&rel));
    assert_eq!(rel.stdout, b"hello world\n");
    assert_eq!(
        entries_of(&src_dir),
        vec!["emit_runtime.smith", "fail_exit.smith"]
    );
}

