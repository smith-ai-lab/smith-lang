//! `std.fs` reads and writes files by the system's own calls on Linux, and over
//! files kept in memory under `memory`, with the same source and the same
//! answers.
//!
//! The programs that the tests run are one text that a test fills with lines: a
//! test of what must be true of files runs it under `memory`, in the
//! evaluator for the small sizes, and natively, on Linux, for every size, and
//! under `memory` natively for the large ones, and compares what it printed
//! with what the test works out in Rust from the numbers it chose.
//!
//! The tests that make pipes and read modes run where the system has them, which
//! is Unix. Windows has no mode that makes a file one to run, and builds no wait
//! for a descriptor, so a file of the kind that waits is made on Unix alone.

#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;

use smith::diag::{Error, Pos};
use smith::target::Target;
use smith::{check, lower, scalar};

use crate::Test;
use crate::arguments::output_of;
use crate::generate::{self, Gen};
use crate::programs::pos_after;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "a_copy_of_a_file_has_the_bytes_of_the_original_under_memory_fs",
        a_copy_of_a_file_has_the_bytes_of_the_original_under_memory_fs,
    ),
    (
        "a_header_and_a_read_past_the_end_give_the_bytes_there_are_under_memory_fs",
        a_header_and_a_read_past_the_end_give_the_bytes_there_are_under_memory_fs,
    ),
    (
        "a_file_that_is_not_there_is_missing_under_memory_fs",
        a_file_that_is_not_there_is_missing_under_memory_fs,
    ),
    (
        "a_handler_that_refuses_gives_denied_and_failed_as_values_and_no_operation_ends_the_program",
        a_handler_that_refuses_gives_denied_and_failed_as_values_and_no_operation_ends_the_program,
    ),
    (
        "each_case_of_an_fs_error_is_written_as_its_path_and_what_went_wrong",
        each_case_of_an_fs_error_is_written_as_its_path_and_what_went_wrong,
    ),
    (
        "a_file_that_is_not_closed_or_is_closed_twice_or_is_used_after_it_is_closed_does_not_compile",
        a_file_that_is_not_closed_or_is_closed_twice_or_is_used_after_it_is_closed_does_not_compile,
    ),
    (
        "a_file_opened_to_read_is_refused_a_write_and_one_made_to_write_a_read_where_it_is_written",
        a_file_opened_to_read_is_refused_a_write_and_one_made_to_write_a_read_where_it_is_written,
    ),
    (
        "a_function_that_holds_a_file_while_it_may_wait_and_does_not_carry_fs_is_refused",
        a_function_that_holds_a_file_while_it_may_wait_and_does_not_carry_fs_is_refused,
    ),
    (
        "every_target_but_one_builds_a_program_that_carries_fs_and_that_one_refuses_it_naming_itself",
        every_target_but_one_builds_a_program_that_carries_fs_and_that_one_refuses_it_naming_itself,
    ),
    (
        "a_program_that_carries_no_fs_asks_the_kernel_for_no_call_of_files",
        a_program_that_carries_no_fs_asks_the_kernel_for_no_call_of_files,
    ),
    (
        "read_text_reads_valid_utf8_and_refuses_missing_and_invalid_utf8_under_memory_fs",
        read_text_reads_valid_utf8_and_refuses_missing_and_invalid_utf8_under_memory_fs,
    ),
    (
        "read_text_roundtrips_generated_utf8_and_refuses_invalid_utf8_under_memory_fs",
        read_text_roundtrips_generated_utf8_and_refuses_invalid_utf8_under_memory_fs,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "a_copy_of_a_file_has_the_bytes_of_the_original_natively",
        a_copy_of_a_file_has_the_bytes_of_the_original_natively,
    ),
    (
        "a_header_and_a_read_past_the_end_give_the_bytes_there_are_natively",
        a_header_and_a_read_past_the_end_give_the_bytes_there_are_natively,
    ),
    (
        "a_file_that_is_not_there_a_directory_and_a_file_that_may_not_be_read_come_back_as_values_natively",
        a_file_that_is_not_there_a_directory_and_a_file_that_may_not_be_read_come_back_as_values_natively,
    ),
    (
        "a_main_that_returns_an_fs_error_with_try_says_what_failed_and_ends_with_status_1",
        a_main_that_returns_an_fs_error_with_try_says_what_failed_and_ends_with_status_1,
    ),
    (
        "an_error_of_an_operation_on_a_file_names_the_path_the_file_was_opened_with",
        an_error_of_an_operation_on_a_file_names_the_path_the_file_was_opened_with,
    ),
    (
        "a_file_written_as_executable_is_one_the_system_runs",
        a_file_written_as_executable_is_one_the_system_runs,
    ),
    (
        "a_task_that_waits_to_read_a_file_suspends_only_itself",
        a_task_that_waits_to_read_a_file_suspends_only_itself,
    ),
    (
        "read_text_reads_valid_utf8_and_refuses_missing_unreadable_and_invalid_utf8_natively",
        read_text_reads_valid_utf8_and_refuses_missing_unreadable_and_invalid_utf8_natively,
    ),
];

/// The sizes the evaluator runs, which cross the 64 bytes of a header.
const SMALL: &[usize] = &[0, 1, 2, 3, 63, 64, 65, 70];

/// The sizes a native program runs, which cross a page, and a million bytes.
const LARGE: &[usize] = &[0, 1, 63, 64, 65, 4095, 4096, 4097, 100000, 1000000];

/// The program, with the lines of `body` as what `run` does. Where the files
/// are is `dir`, the first part of every path the body writes as `DIR`.
fn program(body: &str, dir: &str, memory: bool) -> String {
    // Windows reads a path written with `/` as it reads one written with `\\`.
    let body = body.replace("DIR", &dir.replace('\\', "/"));
    let main = if memory {
        "fn main() <Console, Alloc> {\n  with memory([])\n  run()\n}\n"
    } else {
        "fn main() <Console, Alloc, Fs> {\n  run()\n}\n"
    };
    format!(
        "use std.bits (bit_and)
use std.console (Console, print)
use std.fs (Fs, Error, MemoryFile, create, create_file, memory, open, read, read_all, read_text, size, write, write_all)
use std.list (push)

fn byte_at(i: Nat) -> Byte {{
  low = bit_and(i, 255)
  bit_and(low * 7 + 3, 255)
}}

fn content(n: Nat) -> List[Byte] <Alloc> {{
  mut made: List[Byte] = []
  loop i in 0..n {{ push(mut made, byte_at(i)) }}
  made
}}

fn head(path: str) -> Result[List[Byte], Error] <Fs, Alloc> {{
  with f = open(path)
  read(f, 0..64)
}}

fn window(path: str, from: Nat, to: Nat) -> Result[List[Byte], Error] <Fs, Alloc>
  requires from <= to
{{
  with f = open(path)
  read(f, from..to)
}}

fn copy(from: str, to: str) -> Result[(), Error] <Fs, Alloc> {{
  bytes = try read_all(from)
  write_all(to, bytes)
}}

fn kind(e: Error) -> str {{
  match e {{
    .missing(path) {{ \"missing\" }}
    .denied(path) {{ \"denied\" }}
    .failed(why) {{ \"failed\" }}
  }}
}}

fn run() <Console, Alloc, Fs> {{
{body}}}

{main}"
    )
}

fn lowered(source: &str) -> scalar::Program {
    lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"))
}

/// What the program prints in the evaluator.
fn evaluated(source: &str) -> String {
    let out = scalar::run(&lowered(source));
    String::from_utf8(out.stdout).unwrap()
}

/// Whether the target builds a program that carries `fs`.
fn builds_files(target: Target) -> bool {
    let source = program("  print(\"a\")\n  match read_all(\"a\") {\n    .ok(_) { }\n    .err(_) { }\n  }\n", "d", false);
    let lowered = lowered(&source);
    std::panic::catch_unwind(|| target.emit(&lowered)).is_ok()
}

/// The targets that build files and that this machine can run.
fn native_targets() -> Vec<Target> {
    targets::runnable().into_iter().filter(|t| builds_files(*t)).collect()
}

/// What the program prints as an executable, for each target that builds files.
fn native(source: &str) -> Vec<String> {
    let mut all = Vec::new();
    for target in native_targets() {
        let bytes = targets::build(source.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?} for {source}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        all.push(String::from_utf8(out.stdout).unwrap());
    }
    all
}

/// A folder that nothing is in, for a program that writes files.
fn folder() -> std::path::PathBuf {
    let dir = crate::scratch::path("fs");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sizes_list(sizes: &[usize]) -> String {
    let each: Vec<String> = sizes.iter().map(|n| n.to_string()).collect();
    format!("[{}]", each.join(", "))
}

/// Writes a file of `n` bytes, copies it, and says whether the copy reads the
/// same bytes as the original, for each size.
fn copy_lines(sizes: &[usize]) -> String {
    format!(
        "  sizes: List[Nat] = {}
  loop n in sizes {{
    data = content(n)
    match write_all(\"DIR/a\", data) {{
      .ok(_) {{ }}
      .err(e) {{ print(\"write {{kind(e)}}\") }}
    }}
    match copy(\"DIR/a\", \"DIR/b\") {{
      .ok(_) {{ }}
      .err(e) {{ print(\"copy {{kind(e)}}\") }}
    }}
    match read_all(\"DIR/b\") {{
      .ok(got) {{ print(\"{{n}} {{got.size}} {{got == data}}\") }}
      .err(e) {{ print(\"read {{kind(e)}}\") }}
    }}
  }}
",
        sizes_list(sizes)
    )
}

fn copy_expected(sizes: &[usize]) -> String {
    sizes.iter().map(|n| format!("{n} {n} true\n")).collect()
}

fn a_copy_of_a_file_has_the_bytes_of_the_original_under_memory_fs() {
    let source = program(&copy_lines(SMALL), "m", true);
    assert_eq!(evaluated(&source), copy_expected(SMALL), "for {source}");
}

fn a_copy_of_a_file_has_the_bytes_of_the_original_natively() {
    let dir = folder();
    let natively = program(&copy_lines(LARGE), dir.to_str().unwrap(), false);
    for said in native(&natively) {
        assert_eq!(said, copy_expected(LARGE));
    }
    // The same source under `memory`, built as an executable.
    let kept = program(&copy_lines(LARGE), "m", true);
    for said in native(&kept) {
        assert_eq!(said, copy_expected(LARGE));
    }
    std::fs::remove_dir_all(dir).ok();
}

/// The ranges a read is asked for, of a file of `n` bytes.
fn windows(n: usize) -> Vec<(usize, usize)> {
    vec![
        (0, 64),
        (0, 0),
        (3, 10),
        (n / 2, n + 10),
        (n, n + 5),
        (n + 100, n + 200),
        (n.saturating_sub(1), n + 1),
    ]
}

/// A line for each file size and range: what `head` and `window` gave.
fn window_lines(sizes: &[usize]) -> String {
    let mut lines = format!("  sizes: List[Nat] = {}\n  loop n in sizes {{\n    data = content(n)\n    match write_all(\"DIR/a\", data) {{\n      .ok(_) {{ }}\n      .err(e) {{ print(\"write {{kind(e)}}\") }}\n    }}\n", sizes_list(sizes));
    lines.push_str("    match head(\"DIR/a\") {\n      .ok(h) { print(\"head {n} {h.size}\") }\n      .err(e) { print(\"head {kind(e)}\") }\n    }\n  }\n");
    for n in sizes {
        for (from, to) in windows(*n) {
            // Nothing of an empty file is checked, and the comparison would be
            // one that no number can change.
            let check = if *n == 0 {
                String::new()
            } else {
                format!("        if {from} + k < {n} {{\n          if w[k] != byte_at({from} + k) {{ same = false }}\n        }}\n")
            };
            lines.push_str(&format!(
                "  match write_all(\"DIR/w{n}\", content({n})) {{\n    .ok(_) {{ }}\n    .err(e) {{ print(\"write {{kind(e)}}\") }}\n  }}\n  match window(\"DIR/w{n}\", {from}, {to}) {{\n    .ok(w) {{\n      mut same = true\n      loop k in 0..w.size {{\n{check}      }}\n      print(\"window {n} {from} {to} {{w.size}} {{same}}\")\n    }}\n    .err(e) {{ print(\"window {{kind(e)}}\") }}\n  }}\n"
            ));
        }
    }
    lines
}

fn window_expected(sizes: &[usize]) -> String {
    let mut said = String::new();
    for &n in sizes {
        said.push_str(&format!("head {n} {}\n", n.min(64)));
    }
    for &n in sizes {
        for (from, to) in windows(n) {
            let given = to.min(n).saturating_sub(from.min(n));
            said.push_str(&format!("window {n} {from} {to} {given} true\n"));
        }
    }
    said
}

fn a_header_and_a_read_past_the_end_give_the_bytes_there_are_under_memory_fs() {
    let source = program(&window_lines(SMALL), "m", true);
    assert_eq!(evaluated(&source), window_expected(SMALL), "for {source}");
}

fn a_header_and_a_read_past_the_end_give_the_bytes_there_are_natively() {
    let sizes = [0, 1, 63, 64, 65, 4096, 100000];
    let dir = folder();
    let natively = program(&window_lines(&sizes), dir.to_str().unwrap(), false);
    for said in native(&natively) {
        assert_eq!(said, window_expected(&sizes));
    }
    std::fs::remove_dir_all(dir).ok();
}

fn a_file_that_is_not_there_is_missing_under_memory_fs() {
    let body = "  match read_all(\"m/nothing\") {\n    .ok(_) { print(\"read\") }\n    .err(e) { print(kind(e)) }\n  }\n  match open_it(\"m/nothing\") {\n    .ok(_) { print(\"opened\") }\n    .err(e) { print(kind(e)) }\n  }\n";
    let source = program(body, "m", true).replace(
        "fn kind(",
        "fn open_it(path: str) -> Result[(), Error] <Fs> {\n  with f = open(path)\n  .ok(())\n}\n\nfn kind(",
    );
    assert_eq!(evaluated(&source), "missing\nmissing\n", "for {source}");
}

/// A handler that refuses every operation, one of the ways each time, and a
/// program that goes on after each refusal.
fn a_handler_that_refuses_gives_denied_and_failed_as_values_and_no_operation_ends_the_program() {
    let source = "use std.console (Console, print)
use std.fs (Fs, Error, read_all, release, write_all)

fn kind(e: Error) -> str {
  match e {
    .missing(path) { \"missing\" }
    .denied(path) { \"denied\" }
    .failed((path, why)) { why }
  }
}

fn tell(r: Result[List[Byte], Error]) <Console, Alloc> {
  match r {
    .ok(_) { print(\"ok\") }
    .err(e) { print(kind(e)) }
  }
}

fn refusing[T](body: fn() -> T <Fs>) -> T {
  Fs(
    open_file: fn(path) { .err(.denied(path)) },
    create_file: fn(path, mode) { .err(.failed((path, \"disk\"))) },
    close_read: fn(f) { n = release(take f) },
    close_write: fn(f) { n = release(take f) },
    size: fn(f) { .err(.missing(f.path)) },
    read: fn(f, range) { .err(.missing(f.path)) },
    write: fn(f, at, bytes) { .err(.denied(f.path)) },
    body: body,
  )
}

fn main() <Console, Alloc> {
  with refusing()
  tell(read_all(\"a\"))
  match write_all(\"a\", [1]) {
    .ok(_) { print(\"ok\") }
    .err(e) { print(kind(e)) }
  }
  print(\"after\")
}
";
    assert_eq!(evaluated(source), "denied\ndisk\nafter\n");
}

/// Each case written by its `Fmt`: the path, and then what went wrong.
fn each_case_of_an_fs_error_is_written_as_its_path_and_what_went_wrong() {
    let source = "use std.console (Console, print)
use std.fs (Error)

fn main() <Console, Alloc> {
  errors: List[Error] = [
    .missing(\"missing.txt\"),
    .denied(\"secret.key\"),
    .failed((\"data.bin\", \"read: error 5\")),
  ]
  loop i in 0..errors.size { print(\"{errors[i]}\") }
}
";
    assert_eq!(
        evaluated(source),
        "missing.txt: no such file\nsecret.key: permission denied\ndata.bin: read: error 5\n"
    );
}

/// A `main` that returns the error of `read_all` with `try` writes what failed
/// to standard error, and ends with status 1.
fn a_main_that_returns_an_fs_error_with_try_says_what_failed_and_ends_with_status_1() {
    let dir = folder();
    let d = dir.to_str().unwrap().replace('\\', "/");
    let source = format!(
        "use std.console (Console, print)
use std.fs (Fs, Error, read_all, write_all)

fn main() -> Result[(), Error] <Console, Fs, Alloc> {{
  bytes = try read_all(\"{d}/photo.jpg\")
  try write_all(\"{d}/photo-copy.jpg\", bytes)
  print(\"copied {{bytes.size}} bytes\")
  .ok(())
}}
"
    );
    for target in native_targets() {
        let bytes = targets::build(source.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?} for {source}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert_eq!(out.status.code(), Some(1), "{}", target.name());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "", "{}", target.name());
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            format!("{d}/photo.jpg: no such file"),
            "{}",
            target.name()
        );
    }
    std::fs::remove_dir_all(dir).ok();
}

/// A call on a `ReadFile` is not given the path, so the path that its error names
/// is the one the `ReadFile` keeps from `open`.
fn an_error_of_an_operation_on_a_file_names_the_path_the_file_was_opened_with() {
    let dir = folder();
    let d = dir.to_str().unwrap().replace('\\', "/");
    std::fs::create_dir(dir.join("data.bin")).unwrap();
    // A directory is opened, and the system refuses to read it.
    let source = format!(
        "use std.console (Console, print)
use std.fs (Fs, Error, open, read)

fn main() -> Result[(), Error] <Console, Fs, Alloc> {{
  with f = open(\"{d}/data.bin\")
  match read(f, 0..1) {{
    .ok(_) {{ print(\"read\") }}
    .err(e) {{ print(\"{{e}}\") }}
  }}
  .ok(())
}}
"
    );
    for target in native_targets() {
        let bytes = targets::build(source.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?} for {source}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        let said = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
        assert!(said.starts_with(&format!("{d}/data.bin: ")), "{}: {said}", target.name());
        assert_ne!(said, format!("{d}/data.bin: "), "{}", target.name());
    }
    std::fs::remove_dir_all(dir).ok();
}

/// What a program that opens a path and says what happened prints natively.
fn a_file_that_is_not_there_a_directory_and_a_file_that_may_not_be_read_come_back_as_values_natively() {
    let dir = folder();
    let d = dir.to_str().unwrap();
    std::fs::create_dir(dir.join("nodir")).unwrap();
    // A file with no mode to read it is made where the system has modes, and a
    // user that may read every file is refused nothing, so there is no denial to see.
    let locked = make_locked(&dir);
    let mut body = "  match read_all(\"DIR/nothing\") {
    .ok(_) { print(\"read\") }
    .err(e) { print(kind(e)) }
  }
  match write_all(\"DIR/nowhere/file\", [1]) {
    .ok(_) { print(\"written\") }
    .err(e) { print(kind(e)) }
  }
  match read_all(\"DIR/nodir\") {
    .ok(_) { print(\"read\") }
    .err(e) { print(kind(e)) }
  }
"
    .to_string();
    let mut expected = "missing\nmissing\nfailed\n".to_string();
    if let Some(reads_everything) = locked {
        body.push_str(
            "  match read_all(\"DIR/locked\") {
    .ok(_) { print(\"read\") }
    .err(e) { print(kind(e)) }
  }
",
        );
        expected.push_str(if reads_everything { "read\n" } else { "denied\n" });
    }
    body.push_str("  print(\"after\")\n");
    expected.push_str("after\n");
    let source = program(&body, d, false);
    for said in native(&source) {
        assert_eq!(said, expected);
    }
    unlock(&dir);
    std::fs::remove_dir_all(dir).ok();
}

/// Makes a file nobody may read, and says whether this user reads it all the
/// same, on a system that has modes, and gives nothing on one that has none.
#[cfg(unix)]
fn make_locked(dir: &std::path::Path) -> Option<bool> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(dir.join("locked"), b"secret").unwrap();
    std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
    Some(std::fs::File::open(dir.join("locked")).is_ok())
}

#[cfg(not(unix))]
fn make_locked(_: &std::path::Path) -> Option<bool> {
    None
}

#[cfg(unix)]
fn unlock(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(not(unix))]
fn unlock(_: &std::path::Path) {}

fn a_file_written_as_executable_is_one_the_system_runs() {
    let dir = folder();
    let d = dir.to_str().unwrap();
    // A script the system runs: a shell script on Unix, which needs its mode, and a
    // batch file on Windows, which is run by its name.
    let (script, name) = if cfg!(windows) {
        ("@echo ran\\n", "run.cmd")
    } else {
        ("#!/bin/sh\\necho ran\\n", "run")
    };
    let body = format!(
        "  match write_all(\"DIR/plain\", \"{script}\".bytes) {{
    .ok(_) {{ print(\"plain\") }}
    .err(e) {{ print(kind(e)) }}
  }}
  match write_all(\"DIR/{name}\", \"{script}\".bytes, mode: .executable) {{
    .ok(_) {{ print(\"run\") }}
    .err(e) {{ print(kind(e)) }}
  }}
  match write_all(\"DIR/plain\", \"{script}\".bytes, mode: .executable) {{
    .ok(_) {{ print(\"again\") }}
    .err(e) {{ print(kind(e)) }}
  }}
"
    );
    let source = program(&body, d, false);
    for said in native(&source) {
        assert_eq!(said, "plain\nrun\nagain\n");
        let ran = Command::new(dir.join(name)).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout).trim_end(), "ran");
        // A file that exists and is written again as one to run becomes one.
        assert_runs_as_a_program(&dir.join("plain"));
        std::fs::remove_file(dir.join(name)).ok();
        std::fs::remove_file(dir.join("plain")).ok();
    }
    std::fs::remove_dir_all(dir).ok();
}

#[cfg(unix)]
fn assert_runs_as_a_program(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path).unwrap().permissions().mode();
    assert_ne!(mode & 0o111, 0, "{mode:o}");
}

/// A file of Windows has no mode, and is run by its name.
#[cfg(not(unix))]
fn assert_runs_as_a_program(path: &std::path::Path) {
    assert!(path.exists());
}

/// A file that has no places, as a pipe has none, is read from where it is, and
/// a task that waits for it lets the others run: the other task sleeps and
/// says so while the first waits, and the program ends only when the first has
/// its bytes, so it would never end if the wait held the thread.
#[cfg(not(unix))]
fn a_task_that_waits_to_read_a_file_suspends_only_itself() {
    // A task that waits for a descriptor is not built for Windows, and it has no
    // pipe made by name that a file is opened from.
}

#[cfg(unix)]
fn a_task_that_waits_to_read_a_file_suspends_only_itself() {
    use std::os::unix::fs::OpenOptionsExt;
    let source = "use std.console (Console, print)
use std.fs (Fs, Error, open, read)
use std.task (Tasks, join, spawn, tasks)
use std.time (Time, ms, sleep)

fn pull(path: str) -> Result[Nat, Error] <Fs, Alloc, Console> {
  with f = open(path)
  print(\"waiting\")
  bytes = try read(f, 0..5)
  .ok(bytes.size)
}

fn main() <Console, Alloc, Fs, Time> {
  with tasks()
  a = spawn { pull(\"PIPE\") }
  b = spawn {
    sleep(ms(50))
    print(\"other ran\")
    7
  }
  match join(take a) {
    .ok(n) { print(\"got {n}\") }
    .err(_) { print(\"failed\") }
  }
  print(\"{join(take b)}\")
}
";
    let dir = folder();
    let pipe = dir.join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status();
    if !matches!(made, Ok(s) if s.success()) {
        eprintln!("skipped: no mkfifo");
        return;
    }
    let source = source.replace("PIPE", pipe.to_str().unwrap());
    for target in native_targets() {
        let bytes = targets::build(source.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let program = dir.join(format!("program-{}", target.name()));
        crate::executable::write(&program, &bytes);
        // Held open for reading and writing, so that the program's read finds a
        // writer and has to wait, and nothing blocks the test.
        let mut held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(0)
            .open(&pipe)
            .unwrap();
        let mut child = Command::new(&program).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap());
        let mut first = String::new();
        let mut second = String::new();
        lines.read_line(&mut first).unwrap();
        lines.read_line(&mut second).unwrap();
        assert_eq!(first.trim_end(), "waiting");
        assert_eq!(second.trim_end(), "other ran");
        held.write_all(b"hello").unwrap();
        let mut rest = String::new();
        while lines.read_line(&mut rest).unwrap() > 0 {}
        let status = child.wait().unwrap();
        assert!(status.success(), "{} ended with {status}", target.name());
        assert_eq!(rest, "got 5\n7\n", "{}", target.name());
    }
    std::fs::remove_dir_all(dir).ok();
}

fn errors(source: &str) -> Vec<Error> {
    match check(source.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors,
    }
}

/// A function that opens a file and then runs the lines.
fn opened(lines: &str) -> String {
    format!(
        "use std.fs (Fs, Error, close_read, open_file, read, size)

fn use_it(path: str) -> Result[(), Error] <Fs, Alloc> {{
  value = try open_file(path)
{lines}  .ok(())
}}

fn main() <Fs, Alloc> {{
  match use_it(\"a\") {{
    .ok(_) {{ }}
    .err(_) {{ }}
  }}
}}
"
    )
}

fn a_file_that_is_not_closed_or_is_closed_twice_or_is_used_after_it_is_closed_does_not_compile() {
    let uses = "  match size(value) {\n    .ok(_) { }\n    .err(_) { }\n  }\n";
    let ended = "  close_read(take value)\n";
    let once = errors(&opened(&format!("{uses}{ended}")));
    assert!(once.is_empty(), "closed once: {once:?}");
    let not_ended = errors(&opened(uses));
    assert!(not_ended.iter().any(|e| e.message.contains("ReadFile")), "not closed: {not_ended:?}");
    assert!(!errors(&opened(&format!("{ended}{ended}"))).is_empty(), "closed twice");
    assert!(!errors(&opened(&format!("{ended}{uses}"))).is_empty(), "used after it is closed");
}

/// `open` lends a `ReadFile` and `create` a `WriteFile`, so each operation that the
/// other has is refused at the file it is given, naming the type it needs, and
/// the operation that the file has is accepted in the same place.
fn a_file_opened_to_read_is_refused_a_write_and_one_made_to_write_a_read_where_it_is_written() {
    // The way the file is lent, the type it has, and each call, with the type
    // the call needs.
    let ways = [("open", "ReadFile"), ("create", "WriteFile")];
    let calls = [("write(f, 0, [1])", "WriteFile"), ("read(f, 0..1)", "ReadFile"), ("size(f)", "ReadFile")];
    for (lend, has) in ways {
        for (call, needs) in calls {
            let before = format!(
                "use std.fs (Fs, Error, create, open, read, size, write)

fn main() <Fs, Alloc> {{
  match go() {{
    .ok(_) {{ }}
    .err(_) {{ }}
  }}
}}

fn go() -> Result[(), Error] <Fs, Alloc> {{
  with f = {lend}(\"a\")
  _ = "
            );
            let (name, _) = call.split_once('(').unwrap();
            let source = format!("{before}{call}\n  .ok(())\n}}\n");
            let found = errors(&source);
            if has == needs {
                assert!(found.is_empty(), "{source}: {found:?}");
                continue;
            }
            let at: Pos = pos_after(&format!("{before}{name}("));
            assert_eq!(found.len(), 1, "{source}: {found:?}");
            assert_eq!(found[0].pos, at, "{source}: {found:?}");
            assert!(found[0].message.contains(&format!("`{needs}` is needed")), "{source}: {found:?}");
            assert!(found[0].message.contains(&format!("`{has}`")), "{source}: {found:?}");
        }
    }
}

fn a_function_that_holds_a_file_while_it_may_wait_and_does_not_carry_fs_is_refused() {
    let waiting = |effects: &str| {
        format!(
            "use std.fs (Fs, WriteFile, close_write, file_to_write)
use std.time (Time, ms, sleep)

fn pause(f: take WriteFile) -> WriteFile <{effects}> {{
  sleep(ms(10))
  f
}}

fn main() <Fs, Time> {{
  close_write(pause(file_to_write(3)))
}}
"
        )
    };
    let refused = match lower(waiting("Time").as_bytes()) {
        Ok(_) => panic!("a program that is refused was built"),
        Err(errors) => format!("{errors:?}"),
    };
    assert!(
        refused.contains("`pause` holds a `WriteFile` while it may wait, so it must carry `Fs`"),
        "{refused}"
    );
    assert!(refused.contains("add `Fs` to its effects"), "{refused}");
    // It carries `fs` and is accepted.
    lowered(&waiting("Fs, Time"));
}

fn every_target_but_one_builds_a_program_that_carries_fs_and_that_one_refuses_it_naming_itself() {
    let source = program("  match read_all(\"a\") {\n    .ok(_) { print(\"ok\") }\n    .err(e) { print(kind(e)) }\n  }\n", "d", false);
    let lowered = lowered(&source);
    assert!(lowered.asks_the_files());
    let mut refused = Vec::new();
    for &target in Target::ALL.iter() {
        if let Err(why) = std::panic::catch_unwind(|| target.emit(&lowered)) {
            let message = why.downcast_ref::<String>().cloned().unwrap_or_default();
            assert!(message.contains(target.name()), "{message}");
            assert!(message.contains("fs"), "{message}");
            refused.push(target);
        }
    }
    let expected = Target::ALL
        .iter()
        .filter(|t| !t.is_machine_code() || t.is_freestanding())
        .count();
    assert_eq!(refused.len(), expected, "{refused:?}");
}

fn a_program_that_carries_no_fs_asks_the_kernel_for_no_call_of_files() {
    generate::check(
        8821,
        20,
        |g: &mut Gen| g.below(50),
        |&n| {
            let source = format!("use std.console (Console, print)\n\nfn main() <Console, Alloc> {{\n  print(\"{{{n} + 1}}\")\n}}\n");
            assert!(!lowered(&source).asks_the_files(), "{source}");
        },
    );
    assert!(!lowered(include_str!("net_program.smith")).asks_the_files());
    assert!(!lowered(include_str!("time_program.smith")).asks_the_files());
}

fn read_text_reads_valid_utf8_and_refuses_missing_and_invalid_utf8_under_memory_fs() {
    let body = r#"  _ = write_all("DIR/hello.txt", "hello\n".bytes)
  _ = write_all("DIR/empty.txt", [])
  _ = write_all("DIR/utf8.txt", "café € 中 😀".bytes)
  _ = write_all("DIR/bad.bin", [104, 105, 255])
  match read_text("DIR/hello.txt") {
    .ok(s) { print("hello:{s == "hello\n"}") }
    .err(e) { print("err:{kind(e)}") }
  }
  match read_text("DIR/empty.txt") {
    .ok(s) { print("empty:{s == ""}") }
    .err(e) { print("err:{kind(e)}") }
  }
  match read_text("DIR/utf8.txt") {
    .ok(s) { print("utf8:{s == "café € 中 😀"}") }
    .err(e) { print("err:{kind(e)}") }
  }
  match read_text("DIR/missing.txt") {
    .ok(_) { print("missing:ok") }
    .err(e) { print("missing:{kind(e)}") }
  }
  match read_text("DIR/bad.bin") {
    .ok(_) { print("bad:ok") }
    .err(e) { print("bad:{kind(e)}:{e}") }
  }
"#;
    let source = program(body, "m", true);
    assert_eq!(
        evaluated(&source),
        "hello:true\nempty:true\nutf8:true\nmissing:missing\nbad:failed:m/bad.bin: invalid UTF-8 at byte 2\n",
        "for {source}"
    );
}

fn read_text_reads_valid_utf8_and_refuses_missing_unreadable_and_invalid_utf8_natively() {
    let dir = folder();
    let d = dir.to_str().unwrap();
    std::fs::create_dir(dir.join("nodir")).unwrap();
    let locked = make_locked(&dir);
    let mut body = r#"  _ = write_all("DIR/hello.txt", "hello\n".bytes)
  _ = write_all("DIR/empty.txt", [])
  _ = write_all("DIR/utf8.txt", "café € 中 😀".bytes)
  _ = write_all("DIR/bad.bin", [104, 255])
  match read_text("DIR/hello.txt") {
    .ok(s) { print("hello:{s == "hello\n"}") }
    .err(e) { print("err:{kind(e)}") }
  }
  match read_text("DIR/empty.txt") {
    .ok(s) { print("empty:{s == ""}") }
    .err(e) { print("err:{kind(e)}") }
  }
  match read_text("DIR/utf8.txt") {
    .ok(s) { print("utf8:{s == "café € 中 😀"}") }
    .err(e) { print("err:{kind(e)}") }
  }
  match read_text("DIR/missing.txt") {
    .ok(_) { print("missing:ok") }
    .err(e) { print("missing:{kind(e)}") }
  }
  match read_text("DIR/nodir") {
    .ok(_) { print("nodir:ok") }
    .err(e) { print("nodir:{kind(e)}") }
  }
  match read_text("DIR/bad.bin") {
    .ok(_) { print("bad:ok") }
    .err(e) { print("bad:{kind(e)}") }
  }
"#
    .to_string();
    let mut expected = "hello:true\nempty:true\nutf8:true\nmissing:missing\nnodir:failed\nbad:failed\n".to_string();
    if let Some(reads_everything) = locked {
        body.push_str(
            "  match read_text(\"DIR/locked\") {
    .ok(_) { print(\"locked:ok\") }
    .err(e) { print(\"locked:{kind(e)}\") }
  }
",
        );
        expected.push_str(if reads_everything { "locked:ok\n" } else { "locked:denied\n" });
    }
    let source = program(&body, d, false);
    for said in native(&source) {
        assert_eq!(said, expected);
    }
    unlock(&dir);
    std::fs::remove_dir_all(dir).ok();
}

/// Generated byte sequences: either valid UTF-8 from 1- to 4-byte characters,
/// or valid UTF-8 with an invalid UTF-8 defect inserted.
#[derive(Debug)]
struct Utf8Bytes {
    bytes: Vec<u8>,
    broken_at: Option<usize>,
}

fn utf8_bytes(g: &mut Gen) -> Utf8Bytes {
    const CHARS: &[char] = &['a', 'Z', '0', ' ', '\n', 'é', 'ß', '€', '中', '\u{1F600}'];
    let mut bytes = Vec::new();
    let count = g.below(6);
    let defect_pos = if g.one_in(2) { Some(g.below(count + 1)) } else { None };
    let defect_kind = g.below(7);
    let mut broken_at = None;
    for k in 0..=count {
        if defect_pos == Some(k) {
            let defect: &[u8] = match defect_kind {
                0 => &[0xff],
                1 => &[0x80],
                2 => &[0xc0, 0x80],
                3 => &[0xe0, 0x80, 0x80],
                4 => &[0xed, 0xa0, 0x80],
                5 => &[0xf4, 0x90, 0x80, 0x80],
                _ => &[0xe2, 0x82],
            };
            broken_at = Some(bytes.len());
            bytes.extend_from_slice(defect);
        }
        if k < count {
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(g.pick(CHARS).encode_utf8(&mut buf).as_bytes());
        }
    }
    Utf8Bytes { bytes, broken_at }
}

fn read_text_roundtrips_generated_utf8_and_refuses_invalid_utf8_under_memory_fs() {
    generate::check(8822, 16, utf8_bytes, |case| {
        let items: Vec<String> = case.bytes.iter().map(u8::to_string).collect();
        let body = format!(
            "  data: List[Byte] = [{}]
  _ = write_all(\"DIR/f\", data)
  match read_text(\"DIR/f\") {{
    .ok(t) {{
      mut same = t.size == data.size
      if t.size == data.size {{
        loop i in 0..t.size {{
          if t[i] != data[i] {{ same = false }}
        }}
      }}
      print(\"ok {{t.size}} {{same}}\")
    }}
    .err(e) {{ print(\"err {{kind(e)}} {{e}}\") }}
  }}
",
            items.join(", ")
        );
        let source = program(&body, "m", true);
        let expected = match case.broken_at {
            None => format!("ok {} true\n", case.bytes.len()),
            Some(at) => format!("err failed m/f: invalid UTF-8 at byte {at}\n"),
        };
        assert_eq!(evaluated(&source), expected, "for {case:?}\n{source}");
    });
}

