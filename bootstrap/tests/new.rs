//! `smith new`: project scaffolding for default, `--web`, `--mcp`, `--native`,
//! `--cli`, `--ml`, and `--os` templates.

use std::path::Path;

use smith::target::Target;

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "smith_new_default_scaffolds_and_passes_check_build_run_test",
        smith_new_default_scaffolds_and_passes_check_build_run_test,
    ),
    (
        "smith_new_web_scaffolds_and_passes_check_build_serve_test",
        smith_new_web_scaffolds_and_passes_check_build_serve_test,
    ),
    (
        "smith_new_mcp_scaffolds_and_passes_check_build_local_test",
        smith_new_mcp_scaffolds_and_passes_check_build_local_test,
    ),
    (
        "smith_new_native_cli_ml_scaffold_and_pass_check_build_test",
        smith_new_native_cli_ml_scaffold_and_pass_check_build_test,
    ),
    (
        "smith_new_os_scaffolds_and_passes_check_build_boot_test",
        smith_new_os_scaffolds_and_passes_check_build_boot_test,
    ),
    (
        "smith_new_derives_package_name_and_handles_errors",
        smith_new_derives_package_name_and_handles_errors,
    ),
];

fn assert_ok(out: &std::process::Output, what: &str) {
    assert!(
        out.status.success(),
        "{what} failed (status {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        stderr(out),
    );
}

fn assert_three_files(dir: &Path) {
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(
        files,
        vec!["main.smith", "main_test.smith", "project.smith"],
        "expected exact 3-file layout in {}",
        dir.display()
    );
}

fn smith_new_default_scaffolds_and_passes_check_build_run_test() {
    let base = folder("new_default");
    let out = smith(&base, &["new", "myapp"]);
    assert_ok(&out, "smith new myapp");

    let app = base.join("myapp");
    assert_three_files(&app);
    let project = std::fs::read_to_string(app.join("project.smith")).unwrap();
    assert!(
        project.contains(r#"package = Package(name: "myapp")"#),
        "{project}"
    );

    assert_ok(&smith(&app, &["check"]), "smith check (default)");
    assert_ok(&smith(&app, &["build"]), "smith build (default)");
    let ran = smith(&app, &["run"]);
    assert_ok(&ran, "smith run (default)");
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "hello world\n");
    assert_ok(&smith(&app, &["test"]), "smith test (default)");
}

fn smith_new_web_scaffolds_and_passes_check_build_serve_test() {
    let base = folder("new_web");
    let out = smith(&base, &["new", "myapp", "--web"]);
    assert_ok(&out, "smith new myapp --web");

    let app = base.join("myapp");
    assert_three_files(&app);
    let project = std::fs::read_to_string(app.join("project.smith")).unwrap();
    assert!(
        project.contains(r#"package = Package(name: "myapp")"#),
        "{project}"
    );
    assert!(
        project.contains("pub fn serve(port: 1..65536 = 8080)"),
        "{project}"
    );

    assert_ok(&smith(&app, &["check"]), "smith check (--web)");
    assert_ok(&smith(&app, &["build"]), "smith build (--web)");
    assert_ok(&smith(&app, &["build", "serve"]), "smith build serve");
    assert_ok(&smith(&app, &["test"]), "smith test (--web)");
}

fn smith_new_mcp_scaffolds_and_passes_check_build_local_test() {
    let base = folder("new_mcp");
    let out = smith(&base, &["new", "--mcp", "myapp"]);
    assert_ok(&out, "smith new --mcp myapp");

    let app = base.join("myapp");
    assert_three_files(&app);
    let project = std::fs::read_to_string(app.join("project.smith")).unwrap();
    assert!(
        project.contains(r#"package = Package(name: "myapp")"#),
        "{project}"
    );
    assert!(project.contains("pub fn local()"), "{project}");

    assert_ok(&smith(&app, &["check"]), "smith check (--mcp)");
    assert_ok(&smith(&app, &["build"]), "smith build (--mcp)");
    assert_ok(&smith(&app, &["build", "local"]), "smith build local");
    assert_ok(&smith(&app, &["test"]), "smith test (--mcp)");
}

fn smith_new_native_cli_ml_scaffold_and_pass_check_build_test() {
    let base = folder("new_templates");

    // --native
    assert_ok(
        &smith(&base, &["new", "triapp", "--native"]),
        "smith new triapp --native",
    );
    let native_dir = base.join("triapp");
    assert_three_files(&native_dir);
    assert_ok(&smith(&native_dir, &["check"]), "smith check (--native)");
    assert_ok(&smith(&native_dir, &["build"]), "smith build (--native)");
    assert_ok(&smith(&native_dir, &["test"]), "smith test (--native)");

    // --cli (flag before dir)
    assert_ok(
        &smith(&base, &["new", "--cli", "cliapp"]),
        "smith new --cli cliapp",
    );
    let cli_dir = base.join("cliapp");
    assert_three_files(&cli_dir);
    assert_ok(&smith(&cli_dir, &["check"]), "smith check (--cli)");
    assert_ok(&smith(&cli_dir, &["build"]), "smith build (--cli)");
    let cli_run = smith(&cli_dir, &["run"]);
    assert_ok(&cli_run, "smith run (--cli)");
    assert!(
        String::from_utf8_lossy(&cli_run.stdout).contains("Hello, Smith!"),
        "{}",
        String::from_utf8_lossy(&cli_run.stdout)
    );
    assert_ok(&smith(&cli_dir, &["test"]), "smith test (--cli)");

    // --ml
    assert_ok(
        &smith(&base, &["new", "mlapp", "--ml"]),
        "smith new mlapp --ml",
    );
    let ml_dir = base.join("mlapp");
    assert_three_files(&ml_dir);
    assert_ok(&smith(&ml_dir, &["check"]), "smith check (--ml)");
    assert_ok(&smith(&ml_dir, &["build"]), "smith build (--ml)");
    assert_ok(&smith(&ml_dir, &["test"]), "smith test (--ml)");
}

fn smith_new_os_scaffolds_and_passes_check_build_boot_test() {
    let freestanding = Target::ALL
        .iter()
        .copied()
        .find(|t| t.is_freestanding())
        .expect("freestanding target");
    let base = folder("new_os");
    assert_ok(
        &smith(&base, &["new", "myos", "--os"]),
        "smith new myos --os",
    );

    let app = base.join("myos");
    assert_three_files(&app);
    let project = std::fs::read_to_string(app.join("project.smith")).unwrap();
    let expected_pkg = format!(
        r#"package = Package(name: "myos", target: .{})"#,
        freestanding.case_name()
    );
    assert!(project.contains(&expected_pkg), "{project}");
    assert!(project.contains("pub fn boot()"), "{project}");
    assert!(project.contains("build(package)"), "{project}");

    assert_ok(&smith(&app, &["check"]), "smith check (--os)");
    assert_ok(&smith(&app, &["build"]), "smith build (--os)");
    let elf = std::fs::read(app.join("myos")).expect("OS kernel ELF");
    assert!(elf.len() >= 4 && &elf[0..4] == b"\x7fELF", "not an ELF");
    assert_ok(&smith(&app, &["build", "boot"]), "smith build boot");
    assert_ok(&smith(&app, &["test"]), "smith test (--os)");
}

fn smith_new_derives_package_name_and_handles_errors() {
    let base = folder("new_edges");

    // Nested path derives package name from the final directory component.
    assert_ok(
        &smith(&base, &["new", "nested/path/my_app"]),
        "smith new nested/path/my_app",
    );
    let nested = base.join("nested/path/my_app");
    let project = std::fs::read_to_string(nested.join("project.smith")).unwrap();
    assert!(
        project.contains(r#"package = Package(name: "my_app")"#),
        "{project}"
    );

    // Existing empty directory succeeds.
    let empty_dir = base.join("empty_ok");
    std::fs::create_dir_all(&empty_dir).unwrap();
    assert_ok(&smith(&base, &["new", "empty_ok"]), "smith new empty_ok");
    assert_three_files(&empty_dir);

    // Non-empty existing directory fails without overwriting existing files.
    let existing = base.join("nonempty");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("main.smith"), "keep me\n").unwrap();
    let res = smith(&base, &["new", "nonempty"]);
    assert!(!res.status.success(), "non-empty dir must fail");
    assert!(stderr(&res).contains("not empty"), "{}", stderr(&res));
    assert_eq!(
        std::fs::read_to_string(existing.join("main.smith")).unwrap(),
        "keep me\n"
    );

    // Existing regular file fails cleanly.
    std::fs::write(base.join("afile"), "hi\n").unwrap();
    let res = smith(&base, &["new", "afile"]);
    assert!(!res.status.success(), "existing file must fail");
    assert!(
        stderr(&res).contains("not a directory"),
        "{}",
        stderr(&res)
    );

    // Conflicting template flags fail cleanly.
    let res = smith(&base, &["new", "conflict", "--web", "--cli"]);
    assert!(!res.status.success(), "conflicting flags must fail");
    assert!(stderr(&res).contains("conflicting"), "{}", stderr(&res));
    assert!(!base.join("conflict").exists());

    // Duplicate template flag fails cleanly.
    let res = smith(&base, &["new", "dup", "--mcp", "--mcp"]);
    assert!(!res.status.success(), "duplicate flag must fail");
    assert!(stderr(&res).contains("twice"), "{}", stderr(&res));

    // Missing directory fails cleanly.
    let res = smith(&base, &["new"]);
    assert!(!res.status.success(), "missing dir must fail");
    assert!(stderr(&res).contains("directory"), "{}", stderr(&res));

    // Empty directory argument fails cleanly without overwriting files in CWD.
    let res = smith(&existing, &["new", ""]);
    assert!(!res.status.success(), "empty dir arg must fail");
    assert!(stderr(&res).contains("directory"), "{}", stderr(&res));
    assert_eq!(
        std::fs::read_to_string(existing.join("main.smith")).unwrap(),
        "keep me\n"
    );

    // Unknown flag fails cleanly.
    let res = smith(&base, &["new", "badflag", "--bogus"]);
    assert!(!res.status.success(), "unknown flag must fail");
    assert!(stderr(&res).contains("--bogus"), "{}", stderr(&res));

    // Flag of smith written after `new` fails cleanly.
    let res = smith(&base, &["new", "--timings", "badorder"]);
    assert!(!res.status.success(), "--timings after new must fail");
    assert!(stderr(&res).contains("--timings"), "{}", stderr(&res));

    // Too many directories fails cleanly.
    let res = smith(&base, &["new", "one", "two"]);
    assert!(!res.status.success(), "two dirs must fail");
    assert!(stderr(&res).contains("one directory"), "{}", stderr(&res));
}
