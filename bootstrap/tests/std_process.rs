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
    (
        "boot_without_smith_on_path_convert_errors_and_report_errors",
        boot_without_smith_on_path_convert_errors_and_report_errors,
    ),
    (
        "process_rss_bytes_reports_nonzero_and_reflects_allocation",
        process_rss_bytes_reports_nonzero_and_reflects_allocation,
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
    let freestanding_case = freestanding.case_name();
    let boot_cmd = if cfg!(windows) {
        r#"run("cmd.exe", ["/C", "exit", "0"])"#
    } else {
        r#"run("true", [])"#
    };
    let project_smith = format!(
        r#"use std.console (Console, print)
use std.fs (Fs)
use std.process (Process, run)
use std.project (Package, build)

package = Package(name: "os", target: .{freestanding_case})

pub fn boot() -> Result[(), str] <Console, Fs, Process, Alloc> {{
  kernel = match build(package) {{
    .ok(k) {{ k }}
    .err(e) {{ return "{{e}}" }}
  }}
  print("built:{{kernel.target}}:{{kernel.path}}")
  code = match {boot_cmd} {{
    .ok(c) {{ c }}
    .err(e) {{ return "{{e}}" }}
  }}
  if code == 0 {{ () }} else {{ "nonzero" }}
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
        "plain smith build should target .{freestanding_case}: {}",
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
        // 3. `smith boot` builds the kernel via std.project.build(package) and runs the task cleanly.
        let boot = smith(&dir, &["boot"]);
        assert!(boot.status.success(), "smith boot failed: {}", stderr(&boot));
        let boot_out = String::from_utf8_lossy(&boot.stdout);
        assert!(
            boot_out.contains(&format!("built:{}:", freestanding.name())),
            "expected built target in stdout, got: {boot_out}"
        );
        assert!(
            !dir.join(".smith-build-report").exists(),
            "temporary build report should be cleaned up after smith boot"
        );

        // 3a. Running `smith boot` from a subdirectory resolves `main.smith` at the project root.
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).expect("create subdirectory");
        let sub_boot = smith(&sub, &["boot"]);
        assert!(
            sub_boot.status.success(),
            "smith boot from subdirectory failed: {}",
            stderr(&sub_boot)
        );
        let sub_boot_out = String::from_utf8_lossy(&sub_boot.stdout);
        assert!(
            sub_boot_out.contains(&format!("built:{}:", freestanding.name())),
            "expected built target in subdirectory stdout, got: {sub_boot_out}"
        );
        assert!(
            !sub.join(".smith-build-report").exists(),
            "temporary build report in subdirectory should be cleaned up"
        );

        // 3b. `build(package, target: ...)` overrides `package.target`.
        let host_case = host.case_name();
        let override_dir = project(
            "build-override",
            &[
                (
                    "project.smith",
                    &format!(
                        r#"use std.console (Console, print)
use std.fs (Fs)
use std.project (Package, build)

package = Package(name: "app", target: .{freestanding_case})

pub fn build_host() -> Result[(), str] <Console, Fs, Alloc> {{
  built = match build(package, target: .{host_case}) {{
    .ok(b) {{ b }}
    .err(e) {{ return "{{e}}" }}
  }}
  print("override:{{built.target}}:{{built.path}}")
  ()
}}
"#
                    ),
                ),
                ("main.smith", host_smith),
            ],
        );
        let override_run = smith(&override_dir, &["build_host"]);
        assert!(
            override_run.status.success(),
            "smith build_host failed: {}",
            stderr(&override_run)
        );
        let out = String::from_utf8_lossy(&override_run.stdout);
        assert!(
            out.contains(&format!("override:{}:", host.name())),
            "expected overridden target in stdout, got: {out}"
        );

        // 3c. `build(package)` returns `BuildError` with compiler diagnostics on build failure.
        let broken_dir = project(
            "build-broken",
            &[
                (
                    "project.smith",
                    r#"use std.console (Console, print)
use std.fs (Fs)
use std.project (Package, build)

package = Package(name: "broken")

pub fn try_build() -> Result[(), str] <Console, Fs, Alloc> {
  match build(package) {
    .ok(_b) { "unexpected success" }
    .err(e) {
      print("build-err:{e.errors.size}:{e}")
      ()
    }
  }
}
"#,
                ),
                ("main.smith", "fn main() {\n  x: Nat = \"wrong\"\n}\n"),
            ],
        );
        let broken_run = smith(&broken_dir, &["try_build"]);
        assert!(
            broken_run.status.success(),
            "smith try_build failed: {}",
            stderr(&broken_run)
        );
        let broken_out = String::from_utf8_lossy(&broken_run.stdout);
        assert!(
            broken_out.contains("build-err:")
                && !broken_out.contains("build-err:0:")
                && broken_out.contains("main.smith"),
            "expected BuildError diagnostic in stdout, got: {broken_out}"
        );
    }

    // 4. Unknown Target enum case in project.smith fails on both `smith build` and `smith build <task>`.
    let bad = project(
        "bad-target",
        &[
            (
                "project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"bad\", target: .not_a_target)\n\npub fn check_pkg() { }\n",
            ),
            ("main.smith", host_smith),
        ],
    );
    let bad_built = smith(&bad, &["build"]);
    assert!(!bad_built.status.success(), "unknown target must fail");
    let err = stderr(&bad_built);
    assert!(
        err.contains("not_a_target") && err.contains(freestanding_case),
        "expected unknown target error listing valid targets, got: {err}"
    );
    let bad_task = smith(&bad, &["build", "check_pkg"]);
    assert!(
        !bad_task.status.success(),
        "unknown Target enum case must be rejected at compile time"
    );

    // 5. Stringly-typed target in project.smith is rejected.
    let str_bad = project(
        "str-target",
        &[
            (
                "project.smith",
                format!(
                    "use std.project (Package)\n\npackage = Package(name: \"bad\", target: \"{}\")\n",
                    freestanding.name()
                )
                .as_str(),
            ),
            ("main.smith", host_smith),
        ],
    );
    let str_built = smith(&str_bad, &["build"]);
    assert!(!str_built.status.success(), "string target must be rejected");

    // 6. Module-qualified `project.Package` / `project.Target.<case>` and aliased `p.Package` / `p.Target.<case>`.
    for (dir_name, use_line, qual) in [
        ("qual-target", "use std.project", "project"),
        ("alias-target", "use std.project as p", "p"),
    ] {
        let qual_dir = project(
            dir_name,
            &[
                (
                    "project.smith",
                    &format!(
                        "{use_line}\n\npackage = {qual}.Package(name: \"{dir_name}\", target: {qual}.Target.{freestanding_case})\n"
                    ),
                ),
                ("main.smith", main_smith),
            ],
        );
        let qual_built = smith(&qual_dir, &["build"]);
        assert!(
            qual_built.status.success(),
            "qualified {qual}.Package / {qual}.Target.{freestanding_case} build failed: {}",
            stderr(&qual_built)
        );
        let elf = std::fs::read(qual_dir.join(dir_name)).expect("qualified ELF output");
        assert!(elf.len() >= 20 && &elf[0..4] == b"\x7fELF", "not an ELF");
        assert_eq!(u16::from_le_bytes([elf[18], elf[19]]), 183);
    }
}

fn boot_without_smith_on_path_convert_errors_and_report_errors() {
    // 1. Cross-compile std.project.build (including ProcessEnv SMITH_BIN lookup) to all OS targets.
    let project_build_src = r#"use std.fs (Fs)
use std.project (Package, build)

fn main() -> Result[(), str] <Fs, Alloc> {
  _ = try build(Package(name: "app"))
  ()
}
"#;
    for target in Target::ALL
        .iter()
        .copied()
        .filter(|t| t.is_machine_code() && !t.is_freestanding())
    {
        smith::compile(project_build_src.as_bytes(), target).unwrap_or_else(|errors| {
            panic!(
                "compile std.project.build failed for {}:\n{}",
                target.name(),
                smith::diag::render("test.smith", project_build_src.as_bytes(), &errors)
            )
        });
    }

    if Target::host().is_none() {
        return;
    }

    let smith_bin = env!("CARGO_BIN_EXE_smith");

    // 2. Freshly scaffolded `smith new --os` runs `smith boot` even when `smith` is not on PATH.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = folder("os-boot-no-path");
        let demo = root.join("demo");
        let created = smith(&root, &["new", "--os", "demo"]);
        assert!(
            created.status.success(),
            "smith new --os failed: {}",
            stderr(&created)
        );
        let stub_dir = root.join("stub-bin");
        std::fs::create_dir_all(&stub_dir).unwrap();
        let qemu_stub = stub_dir.join("qemu-system-aarch64");
        std::fs::write(&qemu_stub, "#!/bin/sh\necho \"stub-qemu:$*\"\n").unwrap();
        std::fs::set_permissions(&qemu_stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let boot = crate::clock::output_within(
            Command::new(smith_bin)
                .arg("boot")
                .current_dir(&demo)
                .env_remove("SMITH_BIN")
                .env("PATH", format!("{}:/usr/bin:/bin", stub_dir.display())),
            true,
        )
        .unwrap();
        assert!(
            boot.status.success(),
            "smith boot without smith on PATH failed: {}",
            stderr(&boot)
        );
        let out = String::from_utf8_lossy(&boot.stdout);
        assert!(
            out.contains("stub-qemu:") && out.contains("-kernel"),
            "expected stub qemu invocation in stdout, got: {out}"
        );
    }

    // 3. `project.smith` task returning `Result[(), str]` uses `try build(package)` and
    //    `try run(...)` with zero `match` boilerplate for success, nonzero exit, ProcessError,
    //    and BuildError.
    let (ok_cmd, nonzero_cmd) = if cfg!(windows) {
        (
            r#"run("cmd.exe", ["/C", "exit", "0"])"#,
            r#"run("cmd.exe", ["/C", "exit", "7"])"#,
        )
    } else {
        (r#"run("true", [])"#, r#"run("sh", ["-c", "exit 7"])"#)
    };
    let try_dir = project(
        "try-convert-task",
        &[
            (
                "project.smith",
                &format!(
                    r#"use std.console (Console, print)
use std.fs (Fs)
use std.process (Process, run)
use std.project (Package, build)

package = Package(name: "try-convert-task")

pub fn boot_ok() -> Result[(), str] <Console, Fs, Process, Alloc> {{
  kernel = try build(package)
  code = try {ok_cmd}
  if code != 0 {{ return "qemu exited with {{code}}" }}
  print("ok:{{kernel.path}}")
  ()
}}

pub fn boot_nonzero() -> Result[(), str] <Fs, Process, Alloc> {{
  _ = try build(package)
  code = try {nonzero_cmd}
  if code != 0 {{ return "qemu exited with {{code}}" }}
  ()
}}

pub fn boot_missing_prog() -> Result[(), str] <Fs, Process, Alloc> {{
  _ = try build(package)
  code = try run("__smith_no_such_qemu_1606__", [])
  if code != 0 {{ return "qemu exited with {{code}}" }}
  ()
}}
"#
                ),
            ),
            ("main.smith", "fn main() {}\n"),
        ],
    );

    let ok_out = smith(&try_dir, &["boot_ok"]);
    assert!(
        ok_out.status.success(),
        "boot_ok failed: {}",
        stderr(&ok_out)
    );
    assert!(
        String::from_utf8_lossy(&ok_out.stdout).contains("ok:"),
        "expected ok output, got: {}",
        String::from_utf8_lossy(&ok_out.stdout)
    );

    let nz_out = smith(&try_dir, &["boot_nonzero"]);
    assert!(!nz_out.status.success(), "boot_nonzero should fail");
    assert!(
        stderr(&nz_out).contains("qemu exited with 7"),
        "expected nonzero exit error, got: {}",
        stderr(&nz_out)
    );

    let miss_out = smith(&try_dir, &["boot_missing_prog"]);
    assert!(!miss_out.status.success(), "boot_missing_prog should fail");
    assert!(
        stderr(&miss_out).contains("__smith_no_such_qemu_1606__"),
        "expected missing program error via Convert[ProcessError, str], got: {}",
        stderr(&miss_out)
    );

    // Broken main.smith surfaces BuildError via Convert[BuildError, str] in `try build(package)`.
    std::fs::write(try_dir.join("main.smith"), "fn main() {\n  x: Nat = \"bad\"\n}\n").unwrap();
    let broken_out = smith(&try_dir, &["boot_ok"]);
    assert!(
        !broken_out.status.success(),
        "boot_ok on broken main.smith should fail"
    );
    assert!(
        stderr(&broken_out).contains("main.smith"),
        "expected BuildError via Convert[BuildError, str], got: {}",
        stderr(&broken_out)
    );

    // 4. Failure to write --report surfaces the OS error and exits non-zero.
    std::fs::write(try_dir.join("main.smith"), "fn main() {}\n").unwrap();
    let missing_report = try_dir.join("no-such-dir-1606").join("report");
    let bad_report = smith(
        &try_dir,
        &["build", "--report", missing_report.to_str().unwrap()],
    );
    assert!(
        !bad_report.status.success(),
        "smith build --report to nonexistent directory must fail"
    );
    assert!(
        stderr(&bad_report).contains("no-such-dir-1606"),
        "expected report path and OS error on stderr, got: {}",
        stderr(&bad_report)
    );
}

fn process_rss_bytes_reports_nonzero_and_reflects_allocation() {
    // 1. Small program: compiles across every target (native, non-machine, freestanding)
    //    and reports non-zero RSS that grows after allocation in the evaluator.
    let eval_source = r#"
use std.console (Console, print)
use std.list (push, with_capacity)
use std.process (rss_bytes)

fn main() <Console, Alloc> {
  before = rss_bytes()
  mut buf: List[u64] = with_capacity(2048)
  loop i in 0..2048 {
    push(mut buf, i)
  }
  after = rss_bytes()
  keep = if buf.size > 2047 { buf[0] + buf[2047] } else { 0 }
  print("{before}|{after}|{keep}")
}
"#;

    let scalar = smith::lower(eval_source.as_bytes()).unwrap_or_else(|errors| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", eval_source.as_bytes(), &errors)
        )
    });
    assert_eq!(smith::scalar::check(&scalar), Ok(()));
    let evaluated = smith::scalar::run(&scalar);
    let eval_out = String::from_utf8(evaluated.stdout).unwrap();
    let eval_parts: Vec<u64> = eval_out
        .trim()
        .split('|')
        .map(|s| s.parse::<u64>().unwrap_or_else(|e| panic!("bad int {s:?}: {e}")))
        .collect();
    assert_eq!(eval_parts.len(), 3, "unexpected eval output: {eval_out:?}");
    assert!(
        eval_parts[0] > 0,
        "evaluator rss_bytes() must be > 0, got {}",
        eval_parts[0]
    );
    assert!(
        eval_parts[1] > eval_parts[0],
        "evaluator rss_bytes() must grow after allocation: before={}, after={}",
        eval_parts[0],
        eval_parts[1]
    );

    // Every non-freestanding target compiles `rss_bytes()` cleanly, and freestanding
    // targets compile a no-alloc `rss_bytes()` call cleanly too.
    let bare_source = r#"
use std.process (rss_bytes)

fn main() {
  _ = rss_bytes()
}
"#;
    for &target in Target::ALL {
        let src = if target.is_freestanding() {
            bare_source
        } else {
            eval_source
        };
        smith::compile(src.as_bytes(), target)
            .unwrap_or_else(|e| panic!("target {} failed to compile rss_bytes: {e:?}", target.name()));
    }

    // 2. Native execution on host: verify real OS RSS > 0 and that allocating &
    //    touching a multi-megabyte buffer (8 MiB) measurably increases RSS.
    if Target::host().is_some() {
        let native_source = r#"
use std.console (Console, print)
use std.list (push, with_capacity)
use std.process (rss_bytes)

fn main() <Console, Alloc> {
  before = rss_bytes()
  mut buf: List[u64] = with_capacity(1048576)
  loop i in 0..1048576 {
    push(mut buf, i)
  }
  after = rss_bytes()
  keep = if buf.size > 1048575 { buf[0] + buf[1048575] } else { 0 }
  print("{before}|{after}|{keep}")
}
"#;
        let out = run_compiled(native_source);
        let parts: Vec<u64> = out
            .trim()
            .split('|')
            .map(|s| s.parse::<u64>().unwrap_or_else(|e| panic!("bad int {s:?}: {e}")))
            .collect();
        assert_eq!(parts.len(), 3, "unexpected native output: {out:?}");
        let (before, after) = (parts[0], parts[1]);
        assert!(before > 0, "native rss_bytes() must be > 0, got {before}");
        assert!(
            after >= before + 4_000_000,
            "native rss_bytes() must increase by >= 4 MiB after allocating 8 MiB: before={before}, after={after}"
        );
    }
}


