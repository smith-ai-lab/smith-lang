//! CI verification of every project under `examples/`:
//! `web`, `triangle`, `linear-regression`, `cli`, `os`, `mcp`, `continual_world`,
//! `embodied_pc_agent`, and `curriculum_agent`.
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
        "example_embodied_pc_agent_checks_builds_and_passes_tests",
        example_embodied_pc_agent,
    ),
    (
        "example_curriculum_agent_checks_builds_and_passes_tests",
        example_curriculum_agent,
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

fn assert_smith_ok_within(dir: &Path, args: &[&str], limit: std::time::Duration) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_smith"));
    cmd.args(args).current_dir(dir);
    let out = clock::output_within_limit(&mut cmd, limit, true).unwrap();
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

fn example_embodied_pc_agent() {
    let dir = copy_example("embodied_pc_agent");
    let limit = clock::hang() * 6;
    assert_smith_ok_within(&dir, &["check"], limit);
    assert_smith_ok_within(&dir, &["build"], limit);
    for (args, expected) in [
        (
            &["test", "world_test.smith"][..],
            &[
                "passed world_test.smith test_deterministic_physics_and_observations",
                "passed world_test.smith test_distinct_poses_produce_distinct_observations",
                "passed world_test.smith test_three_phase_curriculum_and_rule_shift",
                "passed world_test.smith test_gpu_and_cpu_offscreen_paths",
                "passed world_test.smith test_obstacle_collision_keeps_agent_outside_obstacle",
                "passed world_test.smith test_energy_drain_and_food_foraging_respawn",
                "passed world_test.smith test_predator_damage_shock_and_endless_respawn",
                "passed world_test.smith test_wall_and_pillar_whiskers_and_vitals_channels",
                "passed world_test.smith test_food_touch_radius_safe_corner_respawn_and_near_plane_culling",
            ][..],
        ),
        (
            &["test", "cortex_test.smith"][..],
            &[
                "passed cortex_test.smith test_online_free_energy_decreases_from_random_init",
                "passed cortex_test.smith test_variable_compute_and_surprise_gating_on_novel_pose_and_rule_shift",
                "passed cortex_test.smith test_cpu_and_gpu_paths_match",
                "passed cortex_test.smith test_top_down_predict_observation_reduces_pixel_mse_online",
                "passed cortex_test.smith test_settle_within_budget_early_convergence",
                "passed cortex_test.smith test_settle_within_budget_deadline_expiration",
                "passed cortex_test.smith test_perceive_and_learn_budgeted_decreases_free_energy_online",
                "passed cortex_test.smith test_spatial_attention_distant_patch_sensitivity",
                "passed cortex_test.smith test_patch_token_dream_decoding_bounded_and_cpu_gpu_parity",
                "passed cortex_test.smith test_deq_attention_converges_early_deepens_on_novelty_respects_budget_and_matches_gpu",
            ][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_transition_model_prediction_error_decreases_online"][..],
            &["passed policy_test.smith test_transition_model_prediction_error_decreases_online"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_homeostatic_active_inference_forages_and_beats_random_baseline"][..],
            &["passed policy_test.smith test_homeostatic_active_inference_forages_and_beats_random_baseline"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_phase3_ecology_flip_spikes_surprise_and_recovers_online"][..],
            &["passed policy_test.smith test_phase3_ecology_flip_spikes_surprise_and_recovers_online"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_rolling_forage_rate_wraps_past_100_steps_and_never_caps_at_10"][..],
            &["passed policy_test.smith test_rolling_forage_rate_wraps_past_100_steps_and_never_caps_at_10"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_decaying_shock_does_not_trigger_phantom_pain_event"][..],
            &["passed policy_test.smith test_decaying_shock_does_not_trigger_phantom_pain_event"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_cpu_and_gpu_agent_step_paths_match"][..],
            &["passed policy_test.smith test_cpu_and_gpu_agent_step_paths_match"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_closed_loop_pixel_prediction_error_decreases_online"][..],
            &["passed policy_test.smith test_closed_loop_pixel_prediction_error_decreases_online"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_agent_step_budgeted_propagates_time_budget_to_tick"][..],
            &["passed policy_test.smith test_agent_step_budgeted_propagates_time_budget_to_tick"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_sensory_and_homeostatic_policy_is_rgb_symmetric"][..],
            &["passed policy_test.smith test_sensory_and_homeostatic_policy_is_rgb_symmetric"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_three_phase_survival_forages_across_phases_with_low_deaths"][..],
            &["passed policy_test.smith test_three_phase_survival_forages_across_phases_with_low_deaths"][..],
        ),
        (
            &["test", "policy_test.smith", "--name", "test_anytime_planner_exits_early_when_calm_deepens_on_threat_and_respects_budget"][..],
            &["passed policy_test.smith test_anytime_planner_exits_early_when_calm_deepens_on_threat_and_respects_budget"][..],
        ),
        (
            &["test", "main_test.smith", "--name", "test_unbroken_three_phase_lifetime_and_rule_shift_recovery"][..],
            &["passed main_test.smith test_unbroken_three_phase_lifetime_and_rule_shift_recovery"][..],
        ),
        (
            &["test", "main_test.smith", "--name", "test_cpu_and_gpu_lifetime_reports_match"][..],
            &["passed main_test.smith test_cpu_and_gpu_lifetime_reports_match"][..],
        ),
        (
            &["test", "flow_test.smith"][..],
            &[
                "passed flow_test.smith test_spatial_flow_velocity_mse_decreases_and_beats_mean_dream",
                "passed flow_test.smith test_spatial_flow_adaptive_ode_early_exit_high_surprise_and_budget",
                "passed flow_test.smith test_spatial_flow_action_sensitivity_and_bounded_rgb",
                "passed flow_test.smith test_spatial_flow_train_and_sample_cpu_gpu_parity",
                "passed flow_test.smith test_fused_spatial_flow_train_and_sample_matches_separate_steps",
            ][..],
        ),
        (
            &["test", "viz_test.smith"][..],
            &[
                "passed viz_test.smith test_scene_vertices_bounded_and_non_empty",
                "passed viz_test.smith test_distinct_inputs_produce_distinct_scene_geometry_and_colors",
                "passed viz_test.smith test_surprise_heatmap_black_at_zero_and_warm_on_error",
                "passed viz_test.smith test_pixel_bitmap_text_and_numbers_emit_bounded_vertices",
                "passed viz_test.smith test_dream_match_pct_and_mse_for_identical_and_differing_frames",
                "passed viz_test.smith test_decimal_percent_fps_and_sparkline_geometry_bounded",
                "passed viz_test.smith test_pace_frame_60fps_sleeps_remainder_or_skips_when_over_budget",
                "passed viz_test.smith test_preallocated_viewports_and_hud_match_full_scene_with_zero_push",
                "passed viz_test.smith test_run_window_handles_portable_keys_toggles_and_60fps_pacing",
                "passed viz_test.smith test_paused_f_toggle_after_mean_tick_refreshes_flow_dream",
                "passed viz_test.smith test_fm_ode_steps_badge_bounded_and_distinct_from_mean",
                "passed viz_test.smith test_adaptive_compute_hud_and_shared_frame_budget_accounting",
                "passed viz_test.smith test_run_agent_tick_enforces_shared_budget_when_gpu_enabled",
                "passed viz_test.smith test_hud_mesh_caching_cadence_and_dirty_invalidation",
                "passed viz_test.smith test_decoupled_multi_agent_step_round_robin_and_double_buffered_motors",
                "passed viz_test.smith test_f16_half_buffer_flow_dream_into_buf_finite_and_bounded",
            ][..],
        ),
    ] {
        let test_out = assert_smith_ok_within(&dir, args, limit);
        for line in expected {
            assert!(
                test_out.contains(line),
                "expected `{line}` in test output:\n{test_out}"
            );
        }
    }

    if let Some(target) = Target::host() {
        let exe = dir.join(target.executable_name("embodied_pc_agent"));
        let mut cmd = Command::new(&exe);
        cmd.arg("--cpu");
        let ran = clock::output_within_limit(&mut cmd, limit, true).unwrap();
        assert!(
            ran.status.success(),
            "embodied_pc_agent binary failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let stdout = String::from_utf8_lossy(&ran.stdout);
        assert!(
            stdout.contains("embodied_pc_agent | 3-phase unbroken lifetime")
                && stdout.contains("device=cpu |")
                && stdout.contains("px:")
                && stdout.contains("forage/100:")
                && stdout.contains("alive:")
                && stdout.contains("deaths:")
                && stdout.contains("Phase 1 (static food + patrol)")
                && stdout.contains("Phase 2 (orbit + chase + pillar)")
                && stdout.contains("Phase 3 (ecology + steer flip)")
                && stdout.contains("Shift onset (Phase 3 window)"),
            "unexpected stdout:\n{stdout}"
        );
    }
}

fn example_curriculum_agent() {
    let dir = copy_example("curriculum_agent");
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
        "expected zero warnings from `smith check` on curriculum_agent, got:\n{check_err}"
    );

    assert_smith_ok(&dir, &["build"]);
    let test_out = assert_smith_ok(&dir, &["test", "agent_test.smith"]);
    for expected in [
        "passed agent_test.smith test_act_key_chords_and_percept_bounds",
        "passed agent_test.smith test_agent_cross_environment_transfer_and_online_learning",
        "passed agent_test.smith test_deq_adaptive_depth_and_titans_surprise_updates",
        "passed agent_test.smith test_viz_reticle_audio_heatmap_and_hud_bounds",
    ] {
        assert!(
            test_out.contains(expected),
            "expected `{expected}` in test output:\n{test_out}"
        );
    }

    if let Some(target) = Target::host() {
        let exe = dir.join(target.executable_name("curriculum_agent"));
        let ran = clock::output_within(&mut Command::new(&exe), true).unwrap();
        assert!(
            ran.status.success(),
            "curriculum_agent binary failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let stdout = String::from_utf8_lossy(&ran.stdout);
        assert!(
            stdout.contains("curriculum_agent |")
                && stdout.contains("PROBE-1")
                && stdout.contains("PROBE-2-SHIFT")
                && stdout.contains("rss="),
            "unexpected stdout:\n{stdout}"
        );
    }
}




