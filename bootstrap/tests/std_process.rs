//! `std.process` (`Process` effect) and `Package.target` in `project.smith`.

use std::path::PathBuf;
use std::process::Command;

use smith::target::Target;

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "custom_process_handler_works_in_evaluator_and_native_and_non_os_targets",
        custom_process_handler_works_in_evaluator_and_native_and_non_os_targets,
    ),
    (
        "native_process_run_executes_commands_and_handles_errors",
        native_process_run_executes_commands_and_handles_errors,
    ),
    (
        "package_target_default_override_invalid_and_boot_task",
        package_target_default_override_invalid_and_boot_task,
    ),
];

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = folder(name);
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

fn run_compiled(source: &str) -> String {
    let target = Target::host().expect("host target");
    let built = smith::compile(source.as_bytes(), target).unwrap_or_else(|errors| {
        panic!(
            "compile failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &errors)
        )
    });
    let dir = folder("std_process_run");
    let exe = dir.join(target.executable_name("prog"));
    std::fs::write(&exe, &built).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = crate::clock::output_within(&mut Command::new(&exe), true).unwrap();
    assert!(
        out.status.success(),
        "executable failed with {:?}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn custom_process_handler_works_in_evaluator_and_native_and_non_os_targets() {
    let source = r#"
use std.console (Console, print)
use std.list (freeze)
use std.process (Process, ProcessError, run)

fn invoke() -> str <Process, Alloc> {
  a = match run("ok-cmd", freeze(["--flag"])) {
    .ok(code) { "ok:{code}" }
    .err(e) { "err:{Fmt.fmt(e)}" }
  }
  b = match run("missing-cmd", freeze([])) {
    .ok(code) { "ok:{code}" }
    .err(e) { "err:{Fmt.fmt(e)}" }
  }
  "{a}|{b}"
}

fn main() <Console, Alloc> {
  with Process(
    run: fn(program, args) {
      if program == "ok-cmd" and args.size == 1 and args[0] == "--flag" {
        .ok(42)
      } else {
        .err(.not_found(program))
      }
    }
  )
  print(invoke())
}
"#;

    // 1. Evaluator
    let scalar = smith::lower(source.as_bytes()).unwrap_or_else(|errors| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &errors)
        )
    });
    assert_eq!(smith::scalar::check(&scalar), Ok(()));
    let evaluated = smith::scalar::run(&scalar);
    let expected = "ok:42|err:missing-cmd: program not found\n";
    assert_eq!(evaluated.stdout, expected.as_bytes());

    // 2. Native execution on host
    if Target::host().is_some() {
        assert_eq!(run_compiled(source), expected);
    }

    // 3. Handled Process compiles cleanly on non-OS targets (WebAssembly and freestanding)
    let handled_bare = r#"
use std.list (freeze)
use std.process (Process, run)

fn main() <Alloc> {
  with Process(run: fn(p, a) { .ok(0) })
  _ = run("qemu", freeze([]))
}
"#;
    let handled_no_alloc = r#"
use std.hw (Hardware)
use std.hw
use std.list (freeze)
use std.process (Process, run)

fn main() <Hardware> {
  with Process(run: fn(p, a) { .ok(0) })
  match run("qemu", freeze([])) {
    .ok(c) { hw.mmio_write_u8(0x0900_0000, 65) }
    .err(e) { }
  }
}
"#;
    for &target in Target::ALL {
        if target.is_freestanding() {
            smith::compile(handled_no_alloc.as_bytes(), target)
                .expect("freestanding target with Process handler");
        } else if !target.is_machine_code() {
            smith::compile(handled_bare.as_bytes(), target)
                .expect("non-machine target with Process handler");
        }
    }

    // 4. Unhandled Process is refused on non-OS targets (WebAssembly and freestanding)
    let unhandled = r#"
use std.list (freeze)
use std.process (Process, run)

fn main() <Process, Alloc> {
  _ = run("true", freeze([]))
}
"#;
    for unsupported in Target::ALL
        .iter()
        .copied()
        .filter(|t| t.is_freestanding() || !t.is_machine_code())
    {
        let res = std::panic::catch_unwind(|| smith::compile(unhandled.as_bytes(), unsupported));
        assert!(
            res.is_err(),
            "{} should refuse unhandled Process",
            unsupported.name()
        );
    }
}

fn native_process_run_executes_commands_and_handles_errors() {
    let source = if cfg!(windows) {
        r#"
use std.console (Console, print)
use std.list (freeze)
use std.process (Process, ProcessError, run)
use std.text (from_utf8)

fn with_nul() -> str <Alloc> {
  match from_utf8(freeze([97, 0, 98])) {
    .ok(s) { s }
    .err(_) { "" }
  }
}

fn main() <Process, Console, Alloc> {
  bad = with_nul()
  c0 = match run("cmd.exe", freeze(["/C", "exit", "0"])) {
    .ok(code) { "c0:{code}" }
    .err(e) { "c0:err:{Fmt.fmt(e)}" }
  }
  c7 = match run("cmd.exe", freeze(["/C", "exit", "7"])) {
    .ok(code) { "c7:{code}" }
    .err(e) { "c7:err:{Fmt.fmt(e)}" }
  }
  nf = match run("__smith_no_such_program_1564__", freeze([])) {
    .ok(code) { "nf:{code}" }
    .err(.not_found(p)) { "nf:not_found:{p}" }
    .err(e) { "nf:other:{Fmt.fmt(e)}" }
  }
  nul_prog = match run(bad, freeze([])) {
    .ok(code) { "np:{code}" }
    .err(.invalid_arg(_)) { "np:invalid_arg" }
    .err(e) { "np:other:{Fmt.fmt(e)}" }
  }
  nul_arg = match run("cmd.exe", freeze(["/C", bad])) {
    .ok(code) { "na:{code}" }
    .err(.invalid_arg(_)) { "na:invalid_arg" }
    .err(e) { "na:other:{Fmt.fmt(e)}" }
  }
  print("{c0}|{c7}|{nf}|{nul_prog}|{nul_arg}")
}
"#
    } else {
        r#"
use std.console (Console, print)
use std.list (freeze)
use std.process (Process, ProcessError, run)
use std.text (from_utf8)

fn with_nul() -> str <Alloc> {
  match from_utf8(freeze([97, 0, 98])) {
    .ok(s) { s }
    .err(_) { "" }
  }
}

fn main() <Process, Console, Alloc> {
  bad = with_nul()
  c0 = match run("true", freeze([])) {
    .ok(code) { "c0:{code}" }
    .err(e) { "c0:err:{Fmt.fmt(e)}" }
  }
  c7 = match run("sh", freeze(["-c", "exit 7"])) {
    .ok(code) { "c7:{code}" }
    .err(e) { "c7:err:{Fmt.fmt(e)}" }
  }
  sp = match run("sh", freeze(["-c", "test \"$1\" = \"hello world\"", "--", "hello world"])) {
    .ok(code) { "sp:{code}" }
    .err(e) { "sp:err:{Fmt.fmt(e)}" }
  }
  nf = match run("__smith_no_such_program_1564__", freeze([])) {
    .ok(code) { "nf:{code}" }
    .err(.not_found(p)) { "nf:not_found:{p}" }
    .err(e) { "nf:other:{Fmt.fmt(e)}" }
  }
  nul_prog = match run(bad, freeze([])) {
    .ok(code) { "np:{code}" }
    .err(.invalid_arg(_)) { "np:invalid_arg" }
    .err(e) { "np:other:{Fmt.fmt(e)}" }
  }
  nul_arg = match run("true", freeze([bad])) {
    .ok(code) { "na:{code}" }
    .err(.invalid_arg(_)) { "na:invalid_arg" }
    .err(e) { "na:other:{Fmt.fmt(e)}" }
  }
  print("{c0}|{c7}|{sp}|{nf}|{nul_prog}|{nul_arg}")
}
"#
    };

    // Cross-compile to all OS targets to verify codegen everywhere.
    for target in Target::ALL
        .iter()
        .copied()
        .filter(|t| t.is_machine_code() && !t.is_freestanding())
    {
        smith::compile(source.as_bytes(), target).unwrap_or_else(|errors| {
            panic!(
                "compile failed for {}:\n{}",
                target.name(),
                smith::diag::render("test.smith", source.as_bytes(), &errors)
            )
        });
    }

    if Target::host().is_some() {
        let out = run_compiled(source);
        if cfg!(windows) {
            assert_eq!(
                out,
                "c0:0|c7:7|nf:not_found:__smith_no_such_program_1564__|np:invalid_arg|na:invalid_arg\n"
            );
        } else {
            assert_eq!(
                out,
                "c0:0|c7:7|sp:0|nf:not_found:__smith_no_such_program_1564__|np:invalid_arg|na:invalid_arg\n"
            );
        }
    }
}

fn package_target_default_override_invalid_and_boot_task() {
    let freestanding = Target::ALL
        .iter()
        .copied()
        .find(|t| t.is_freestanding())
        .expect("freestanding target");
    let freestanding_name = freestanding.name();
    let boot_cmd = if cfg!(windows) {
        r#"run("cmd.exe", freeze(["/C", "exit", "0"]))"#
    } else {
        r#"run("true", freeze([]))"#
    };
    let project_smith = format!(
        r#"use std.list (freeze)
use std.project (Package)
use std.process (Process, ProcessError, run)

package: Package = Package(name: "os", target: "{freestanding_name}")

pub fn boot() -> Result[(), ProcessError] <Process, Alloc> {{
  code = try {boot_cmd}
  if code == 0 {{ .ok(()) }} else {{ .err(.spawn_failed("nonzero")) }}
}}
"#
    );
    let main_smith = r#"use std.hw (Hardware)
use std.hw

fn main() <Hardware> {
  hw.mmio_write_u8(0x0900_0000, 65)
}
"#;
    let host_smith = r#"use std.console (Console, print)

fn main() <Console> {
  print("host-ok")
}
"#;

    let dir = project(
        "os-target",
        &[
            ("project.smith", &project_smith),
            ("main.smith", main_smith),
            ("host.smith", host_smith),
        ],
    );

    // 1. Plain `smith build` uses Package.target automatically.
    let built = smith(&dir, &["build"]);
    assert!(
        built.status.success(),
        "plain smith build should target {freestanding_name}: {}",
        stderr(&built)
    );
    let elf = std::fs::read(dir.join("os-target")).expect("freestanding ELF output");
    assert!(elf.len() >= 20 && &elf[0..4] == b"\x7fELF", "not an ELF");
    // e_machine at offset 18 (little-endian u16) == 183 (EM_AARCH64)
    assert_eq!(u16::from_le_bytes([elf[18], elf[19]]), 183);

    // 2. Explicit `--target` CLI flag overrides Package.target.
    if let Some(host) = Target::host() {
        let override_built = smith(&dir, &["build", "--target", host.name(), "host.smith"]);
        assert!(
            override_built.status.success(),
            "--target override failed: {}",
            stderr(&override_built)
        );
        // 3. `smith boot` builds and runs the host task cleanly.
        let boot = smith(&dir, &["boot"]);
        assert!(boot.status.success(), "smith boot failed: {}", stderr(&boot));
    }

    // 4. Unknown target in project.smith fails with a clear error listing valid targets.
    let bad = project(
        "bad-target",
        &[
            (
                "project.smith",
                "use std.project (Package)\n\npackage: Package = Package(name: \"bad\", target: \"not-a-target\")\n",
            ),
            ("main.smith", host_smith),
        ],
    );
    let bad_built = smith(&bad, &["build"]);
    assert!(!bad_built.status.success(), "unknown target must fail");
    let err = stderr(&bad_built);
    assert!(
        err.contains("not-a-target") && err.contains(freestanding_name),
        "expected unknown target error listing valid targets, got: {err}"
    );
}
