//! CI verification of every project under `examples/`:
//! `web`, `triangle`, `linear-regression`, `cli`, `os`, `mcp`, `continual_world`,
//! and `code_synth`.
//!
//! Each example is copied into a scratch folder and verified with `smith check`,
//! `smith build`, and `smith test` (plus live QEMU boot for `examples/os` when
//! `qemu-system-aarch64` is available on `PATH`).

use std::path::{Path, PathBuf};
use std::process::Command;

use smith::target::Target;

use crate::Test;
use crate::cli::{folder, smith, stderr};
use crate::clock;

pub const ONCE: &[Test] = &[
    ("example_web_checks_builds_and_passes_tests", example_web),
    (
        "example_triangle_checks_builds_and_passes_tests",
        example_triangle,
    ),
    (
        "example_linear_regression_checks_builds_and_passes_tests",
        example_linear_regression,
    ),
    ("example_cli_checks_builds_and_passes_tests", example_cli),
    (
        "example_os_checks_builds_passes_tests_and_boots_in_qemu",
        example_os,
    ),
    ("example_mcp_checks_builds_and_passes_tests", example_mcp),
    (
        "example_continual_world_checks_builds_and_passes_tests",
        example_continual_world,
    ),
    (
        "example_code_synth_checks_builds_and_passes_tests",
        example_code_synth,
    ),
];

fn copy_example(name: &str) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .join("examples")
        .join(name);
    let dst = folder(name);
    for entry in std::fs::read_dir(&src)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", src.display()))
    {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_file() {
            std::fs::copy(&path, dst.join(entry.file_name())).unwrap();
        }
    }
    dst
}

fn assert_smith_ok(dir: &Path, args: &[&str]) -> String {
    let out = smith(dir, args);
    assert!(
        out.status.success(),
        "`smith {}` in {} failed (status {:?}):\nstdout:\n{}\nstderr:\n{}",
        args.join(" "),
        dir.display(),
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        stderr(&out),
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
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

fn example_web() {
    let dir = copy_example("web");
    assert_three_files(&dir);
    assert_smith_ok(&dir, &["check"]);
    assert_smith_ok(&dir, &["build"]);
    assert_smith_ok(&dir, &["build", "serve"]);
    let test_out = assert_smith_ok(&dir, &["test"]);
    assert!(
        test_out.contains("passed main_test.smith test_web_html_json_sql_and_mcp"),
        "unexpected test output:\n{test_out}"
    );
}

fn example_triangle() {
    let dir = copy_example("triangle");
    assert_three_files(&dir);
    assert_smith_ok(&dir, &["check"]);
    assert_smith_ok(&dir, &["build"]);
    let test_out = assert_smith_ok(&dir, &["test"]);
    assert!(
        test_out.contains("passed main_test.smith test_redraw_renders_and_escape_closes"),
        "unexpected test output:\n{test_out}"
    );
}

fn example_linear_regression() {
    let dir = copy_example("linear-regression");
    assert_three_files(&dir);
    assert_smith_ok(&dir, &["check"]);
    assert_smith_ok(&dir, &["build"]);
    let test_out = assert_smith_ok(&dir, &["test"]);
    assert!(
        test_out.contains("passed main_test.smith test_gradient_descent_converges"),
        "unexpected test output:\n{test_out}"
    );

    if let Some(target) = Target::host() {
        let exe = dir.join(target.executable_name("linear-regression"));
        let ran = clock::output_within(&mut Command::new(&exe), true).unwrap();
        assert!(
            ran.status.success(),
            "linear-regression binary failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let stdout = String::from_utf8_lossy(&ran.stdout);
        assert!(
            stdout.contains("slope=") && stdout.contains("intercept="),
            "unexpected stdout:\n{stdout}"
        );
    }
}

fn example_cli() {
    let dir = copy_example("cli");
    assert_three_files(&dir);
    assert_smith_ok(&dir, &["check"]);
    assert_smith_ok(&dir, &["build"]);
    let test_out = assert_smith_ok(&dir, &["test"]);
    assert!(
        test_out.contains("passed main_test.smith test_parse_defaults_and_flags"),
        "unexpected test output:\n{test_out}"
    );
    assert!(
        test_out.contains("passed main_test.smith test_help_renders_doc_comments"),
        "unexpected test output:\n{test_out}"
    );
    assert!(
        test_out.contains("passed main_test.smith test_errors_for_missing_and_unknown_flags"),
        "unexpected test output:\n{test_out}"
    );

    if let Some(target) = Target::host() {
        let exe = dir.join(target.executable_name("cli"));
        let ran = clock::output_within(&mut Command::new(&exe), true).unwrap();
        assert!(
            ran.status.success(),
            "cli binary failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let stdout = String::from_utf8_lossy(&ran.stdout);
        assert_eq!(stdout.trim(), "Hello, Smith! (x3)");
    }
}

fn example_os() {
    let dir = copy_example("os");
    assert_three_files(&dir);
    assert_smith_ok(&dir, &["check"]);
    assert_smith_ok(&dir, &["build"]);
    let test_out = assert_smith_ok(&dir, &["test"]);
    assert!(
        test_out.contains("passed main_test.smith test_uart_writes_exact_bytes_to_pl011"),
        "unexpected test output:\n{test_out}"
    );

    let kernel = dir.join("os");
    let elf = std::fs::read(&kernel)
        .unwrap_or_else(|e| panic!("expected built kernel at {}: {e}", kernel.display()));
    assert!(
        elf.len() >= 20 && &elf[0..4] == b"\x7fELF",
        "expected ELF binary for freestanding OS kernel"
    );
    let e_machine = u16::from_le_bytes([elf[18], elf[19]]);
    assert_eq!(e_machine, 183, "expected EM_AARCH64 (183), got {e_machine}");

    let has_qemu = Command::new("qemu-system-aarch64")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if has_qemu {
        let mut cmd = Command::new("qemu-system-aarch64");
        cmd.args([
            "-M",
            "virt",
            "-cpu",
            "cortex-a53",
            "-nographic",
            "-nic",
            "none",
            "-monitor",
            "none",
            "-serial",
            "stdio",
            "-kernel",
        ])
        .arg(&kernel);
        let output = clock::output_within(&mut cmd, true).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "QEMU exited with {:?}, stdout={stdout:?}, stderr={err:?}",
            output.status.code()
        );
        assert_eq!(stdout, "Hello from Smith OS!\n");
    } else {
        println!("skipped live QEMU boot for examples/os: qemu-system-aarch64 is not on PATH");
    }

    assert_smith_ok(&dir, &["build", "boot"]);
}

fn example_mcp() {
    let dir = copy_example("mcp");
    assert_three_files(&dir);
    assert_smith_ok(&dir, &["check"]);
    assert_smith_ok(&dir, &["build"]);
    let test_out = assert_smith_ok(&dir, &["test"]);
    assert!(
        test_out.contains("passed main_test.smith test_discover_and_list_tools"),
        "unexpected test output:\n{test_out}"
    );
    assert!(
        test_out.contains("passed main_test.smith test_call_tools_success_and_error"),
        "unexpected test output:\n{test_out}"
    );
    assert_smith_ok(&dir, &["build", "local"]);

    if let Some(target) = Target::host() {
        let exe = dir.join(target.executable_name("mcp"));
        let meta = "\"_meta\":{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientCapabilities\":{}}";
        let input = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{{{meta}}}}}\n\
             {{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"divide\",\"arguments\":{{\"a\":6,\"b\":3}},{meta}}}}}\n"
        );
        let ran =
            clock::output_within_given(&mut Command::new(&exe), input.as_bytes(), true).unwrap();
        assert!(
            ran.status.success(),
            "mcp local binary failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let stdout = String::from_utf8_lossy(&ran.stdout);
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines.len(), 2, "expected 2 JSON-RPC lines, got:\n{stdout}");
        assert!(
            lines[0].contains("\"name\":\"add\"") && lines[0].contains("\"name\":\"divide\""),
            "unexpected tools/list response:\n{}",
            lines[0]
        );
        assert!(
            lines[1].contains("\"structuredContent\":2"),
            "unexpected tools/call response:\n{}",
            lines[1]
        );
    }
}

fn example_continual_world() {
    let dir = copy_example("continual_world");
    assert_smith_ok(&dir, &["check"]);
    assert_smith_ok(&dir, &["build"]);
    for (filter, expected) in [
        ("test_determinism", &["test_determinism"][..]),
        (
            "test_bounded_and_smooth_frames",
            &["test_bounded_and_smooth_frames"][..],
        ),
        ("test_action_sensitivity", &["test_action_sensitivity"][..]),
        (
            "test_rule_shift_and_return",
            &["test_rule_shift_and_return"][..],
        ),
        (
            "test_encoder",
            &[
                "test_encoder_finite_nonzero_latents",
                "test_encoder_vicreg_ema_training_non_collapse",
                "test_encoder_cpu_gpu_parity",
                "test_encoder_safetensors_roundtrip",
            ][..],
        ),
        (
            "test_path_a",
            &[
                "test_path_a_online_energy_decreases",
                "test_path_a_variable_compute_on_surprise",
                "test_path_a_titans_memory_improves_prediction",
                "test_path_a_cpu_gpu_parity_and_safetensors",
            ][..],
        ),
        (
            "test_path_b_online_error_decreases",
            &["test_path_b_online_error_decreases"][..],
        ),
        (
            "test_path_b_rule_shift_retention",
            &["test_path_b_rule_shift_retention"][..],
        ),
        (
            "test_path_b_cpu_gpu_parity_and_safetensors",
            &["test_path_b_cpu_gpu_parity_and_safetensors"][..],
        ),
        ("test_cli_parses_flags", &["test_cli_parses_flags"][..]),
    ] {
        let test_out = assert_smith_ok(&dir, &["test", "--name", filter]);
        for name in expected {
            assert!(
                test_out.contains(&format!("passed main_test.smith {name}")),
                "expected {name} to pass, got:\n{test_out}"
            );
        }
    }

    if let Some(target) = Target::host() {
        let exe = dir.join(target.executable_name("continual_world"));
        let ran = clock::output_within(&mut Command::new(&exe), true).unwrap();
        assert!(
            ran.status.success(),
            "continual_world binary failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let stdout = String::from_utf8_lossy(&ran.stdout);
        assert!(
            (stdout.contains("device=gpu |")
                || stdout.contains("device=cpu (no GPU available) |")
                || stdout.contains("device=cpu |"))
                && stdout.contains("Path A (PC + Titans)")
                && stdout.contains("Path B (Looped Attn + Titans + Muon)")
                && stdout.contains("retention=")
                && stdout.contains("ms/step="),
            "unexpected default stdout:\n{stdout}"
        );

        let mut cpu_cmd = Command::new(&exe);
        cpu_cmd.args(["--cpu", "--steps", "12"]);
        let ran_cpu = clock::output_within(&mut cpu_cmd, true).unwrap();
        assert!(
            ran_cpu.status.success(),
            "continual_world --cpu binary failed: {}",
            String::from_utf8_lossy(&ran_cpu.stderr)
        );
        let stdout_cpu = String::from_utf8_lossy(&ran_cpu.stdout);
        assert!(
            stdout_cpu.contains("device=cpu")
                && stdout_cpu.contains("steps=12")
                && stdout_cpu.contains("Path A (PC + Titans)")
                && stdout_cpu.contains("Path B (Looped Attn + Titans + Muon)"),
            "unexpected --cpu stdout:\n{stdout_cpu}"
        );

        let mut bad_cmd = Command::new(&exe);
        bad_cmd.args(["--bogus"]);
        let ran_bad = clock::output_within(&mut bad_cmd, true).unwrap();
        assert!(
            !ran_bad.status.success(),
            "continual_world --bogus must exit non-zero"
        );
        assert!(
            String::from_utf8_lossy(&ran_bad.stderr).contains("error:"),
            "unexpected --bogus stderr:\n{}",
            String::from_utf8_lossy(&ran_bad.stderr)
        );
    }
}

fn example_code_synth() {
    let dir = copy_example("code_synth");
    let check_out = smith(&dir, &["check"]);
    assert!(
        check_out.status.success(),
        "`smith check` in {} failed:\n{}",
        dir.display(),
        stderr(&check_out)
    );
    let check_err = stderr(&check_out);
    assert!(
        check_err.trim().is_empty(),
        "expected zero warnings from `smith check` on code_synth, got:\n{check_err}"
    );

    assert_smith_ok(&dir, &["build"]);
    let test_out = assert_smith_ok(&dir, &["test", "code_synth_test.smith"]);
    for expected in [
        "passed code_synth_test.smith test_vocab_roundtrip_and_token_seq_prefix",
        "passed code_synth_test.smith test_threefry_forward_masking_determinism_and_prefix_lock",
        "passed code_synth_test.smith test_deq_adaptive_depth_and_titans_memory",
        "passed code_synth_test.smith test_parallel_k_step_unmasking",
        "passed code_synth_test.smith test_infill_span_preserves_surrounding_code",
        "passed code_synth_test.smith test_training_decreases_masked_cross_entropy_loss",
        "passed code_synth_test.smith test_corpus_deterministic_split_and_bpb_reduction",
        "passed code_synth_test.smith test_safetensors_checkpoint_bit_exact_roundtrip",
        "passed code_synth_test.smith test_diagnostic_parsing_span_mapping_and_inplace_repair",
        "passed code_synth_test.smith test_compiler_verifier_end_to_end_when_available",
        "passed code_synth_test.smith test_scoreboard_row_json_encoding_and_cli_flags",
    ] {
        assert!(
            test_out.contains(expected),
            "expected `{expected}` in test output:\n{test_out}"
        );
    }

    if let Some(target) = Target::host() {
        let exe = dir.join(target.executable_name("code_synth"));
        let ran = clock::output_within(&mut Command::new(&exe), true).unwrap();
        assert!(
            ran.status.success(),
            "code_synth binary failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let stdout = String::from_utf8_lossy(&ran.stdout);
        assert!(
            stdout.contains("code_synth |")
                && stdout.contains("loss0=")
                && stdout.contains("loss1=")
                && stdout.contains("bpb=")
                && stdout.contains("tok/s=")
                && stdout.contains("deq=")
                && stdout.contains("sample=")
                && stdout.contains("infill="),
            "unexpected stdout:\n{stdout}"
        );
    }
}
