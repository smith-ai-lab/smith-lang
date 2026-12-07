//! End-to-end native GPU compute dispatch tests for `with device(gpu)` and
//! persistent `std.gpu.Buffer[T]` across elementwise, reduction, matmul,
//! matvec, and multi-step training loops — verifying both live GPU dispatch
//! (Metal/Vulkan when available) and clean CPU fallback.

use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[(
    "native_gpu_dispatch_compiles_for_all_targets_and_matches_cpu",
    native_gpu_dispatch_compiles_for_all_targets_and_matches_cpu,
)];

pub const MACHINE: &[Test] = &[(
    "native_executable_gpu_dispatch_and_cpu_fallback_parity",
    native_executable_gpu_dispatch_and_cpu_fallback_parity,
)];

const NATIVE_GPU_TRAINING_SOURCE: &str = r#"use std.console (Console, print)
use std.gpu

fn scale_gpu(xs: [4]f32) -> [4]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 + 1.0 }
}

fn matvec_gpu(w: [2, 3]f32, x: [3]f32, bias: [2]f32) -> [2]f32 <Gpu> {
  with device(gpu)
  for o { sum(for k { w[o, k] * x[k] }) + bias[o] }
}

fn matmul_gpu(a: [2, 3]f32, b: [3, 2]f32) -> [2, 2]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn train_resident(init: [4]f32) -> ([4]f32, f32) <Gpu> {
  mut weights: gpu.Buffer[[4]f32] = gpu.upload(init)
  mut last_loss: f32 = 0.0
  loop _step in 0..5 {
    last_loss = gpu.run(mut weights) { w ->
      next = for i { w[i] * 0.5 }
      (next, sum(for i { next[i] * next[i] }))
    }
  }
  (gpu.download(take weights), last_loss)
}

fn main() <Gpu, Console, Alloc> {
  xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  scaled = scale_gpu(xs)
  w: [2, 3]f32 = [[1.0, 2.0, 3.0], [-1.0, 0.5, 2.0]]
  x3: [3]f32 = [2.0, 4.0, 6.0]
  bias: [2]f32 = [0.5, -1.0]
  mv = matvec_gpu(w, x3, bias)
  b32: [3, 2]f32 = [[1.0, 0.0], [0.5, 2.0], [-1.0, 1.0]]
  mm = matmul_gpu(w, b32)
  (final_w, last_loss) = train_resident([16.0, 32.0, 48.0, 64.0])
  print("{scaled[0]} {scaled[3]}")
  print("{mv[0]} {mv[1]}")
  print("{mm[0, 0]} {mm[0, 1]} {mm[1, 0]} {mm[1, 1]}")
  print("{final_w[0]} {final_w[3]} {last_loss}")
}
"#;

fn parse_f32_lines(output: &str) -> Vec<Vec<f32>> {
    output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            line.split_whitespace()
                .map(|tok| tok.parse::<f32>().unwrap_or_else(|e| panic!("bad float `{tok}`: {e}")))
                .collect()
        })
        .collect()
}

fn assert_lines_close(got: &[Vec<f32>], expected: &[Vec<f32>], tol: f32, label: &str) {
    assert_eq!(got.len(), expected.len(), "{label}: line count mismatch");
    for (li, (gl, el)) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(gl.len(), el.len(), "{label} line {li}: token count mismatch");
        for (ti, (&g, &e)) in gl.iter().zip(el.iter()).enumerate() {
            assert!(
                (g - e).abs() <= tol,
                "{label}[{li}][{ti}]: got {g}, expected {e} (diff {} > {tol})",
                (g - e).abs()
            );
        }
    }
}

fn native_gpu_dispatch_compiles_for_all_targets_and_matches_cpu() {
    let program = lower(NATIVE_GPU_TRAINING_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(program.uses_gpu(), "GPU program must report uses_gpu() == true");

    // Non-GPU program must report uses_gpu() == false.
    let plain = lower(b"fn main() {}\n").unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!plain.uses_gpu(), "plain program must report uses_gpu() == false");

    // Evaluator runs the CPU fallback cleanly and produces exact numerical results.
    let eval_run = scalar::run(&program);
    assert_eq!(eval_run.status, 0);
    let eval_out = String::from_utf8(eval_run.stdout).expect("UTF-8 stdout");
    let got = parse_f32_lines(&eval_out);
    let expected = vec![
        vec![3.0, 9.0],
        vec![28.5, 11.0],
        vec![-1.0, 7.0, -2.75, 3.0],
        vec![0.5, 2.0, 7.5],
    ];
    assert_lines_close(&got, &expected, 1e-4, "evaluator cpu fallback");

    // Compiles to valid executables for every target in Target::ALL.
    let valid_headers: &[&[u8]] = &[b"\x7fELF", b"\xcf\xfa\xed\xfe", b"MZ", b"\0asm"];
    for &target in Target::ALL {
        let bytes = compile(NATIVE_GPU_TRAINING_SOURCE.as_bytes(), target)
            .unwrap_or_else(|e| panic!("failed to compile for {}: {e:?}", target.name()));
        assert!(
            valid_headers.iter().any(|h| bytes.starts_with(h)),
            "unexpected header for {}",
            target.name()
        );
    }
}

fn native_executable_gpu_dispatch_and_cpu_fallback_parity() {
    let Some(host) = Target::host() else {
        eprintln!("skipping native_executable_gpu_dispatch_and_cpu_fallback_parity: unknown host");
        return;
    };
    let bytes = compile(NATIVE_GPU_TRAINING_SOURCE.as_bytes(), host)
        .unwrap_or_else(|e| panic!("failed to compile for host {}: {e:?}", host.name()));

    let dir = std::env::temp_dir().join(format!(
        "smith_gpu_native_dispatch_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let exe_path = dir.join(host.executable_name("gpu_native_test"));
    std::fs::write(&exe_path, &bytes).expect("write native executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");
    }

    let expected = vec![
        vec![3.0, 9.0],
        vec![28.5, 11.0],
        vec![-1.0, 7.0, -2.75, 3.0],
        vec![0.5, 2.0, 7.5],
    ];

    // 1. Run standalone native executable with no GPU server attached (CPU fallback).
    let mut cpu_cmd = std::process::Command::new(&exe_path);
    cpu_cmd.env("SMITH_GPU_DISABLE", "1");
    let cpu_out = crate::clock::output_within(&mut cpu_cmd, true).expect("run native cpu fallback");
    assert!(
        cpu_out.status.success(),
        "native CPU fallback failed: status={:?}, stderr={}",
        cpu_out.status,
        String::from_utf8_lossy(&cpu_out.stderr)
    );
    let cpu_stdout = String::from_utf8(cpu_out.stdout).expect("UTF-8 stdout");
    let cpu_lines = parse_f32_lines(&cpu_stdout);
    assert_lines_close(&cpu_lines, &expected, 1e-4, "native cpu fallback");

    // 2. When a live GPU compute backend is available on this host, attach it
    //    on GPU_FD and verify real GPU execution + persistent buffer residency
    //    + numerical parity with CPU fallback.
    #[cfg(unix)]
    if let Some((client_sock, server_handle)) = smith::target::gpu_runtime::try_start_unix() {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;

        let mut gpu_cmd = std::process::Command::new(&exe_path);
        gpu_cmd
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let from_fd = client_sock.as_raw_fd();
        const GPU_AT: i32 = smith::target::gpu_runtime::GPU_FD;
        const F_SETFD: i32 = 2;
        unsafe extern "C" {
            fn dup2(from: i32, to: i32) -> i32;
            fn fcntl(fd: i32, command: i32, argument: i32) -> i32;
        }
        unsafe {
            gpu_cmd.pre_exec(move || {
                if from_fd == GPU_AT {
                    fcntl(GPU_AT, F_SETFD, 0);
                } else if dup2(from_fd, GPU_AT) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = gpu_cmd.spawn().expect("spawn native gpu executable");
        drop(client_sock);
        let gpu_out = child.wait_with_output().expect("wait native gpu executable");
        let stats = server_handle.join().expect("join gpu server");

        assert!(
            gpu_out.status.success(),
            "native GPU execution failed: status={:?}, stderr={}",
            gpu_out.status,
            String::from_utf8_lossy(&gpu_out.stderr)
        );
        let gpu_stdout = String::from_utf8(gpu_out.stdout).expect("UTF-8 stdout");
        let gpu_lines = parse_f32_lines(&gpu_stdout);
        assert_lines_close(&gpu_lines, &cpu_lines, 1e-4, "native gpu vs cpu parity");
        assert!(
            stats.dispatches >= 13,
            "expected >= 13 GPU dispatches (scale + matvec + matmul + 5*(step + loss)), got {}",
            stats.dispatches
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
