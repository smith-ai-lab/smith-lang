//! End-to-end standalone native GPU compute dispatch tests for `with device(gpu)`,
//! persistent `std.gpu.Buffer[T]`, `with gpu.cpu()`, `gpu.available()`, and loud
//! failure on missing GPU devices.

use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "native_gpu_dispatch_compiles_for_all_targets_and_matches_cpu",
        native_gpu_dispatch_compiles_for_all_targets_and_matches_cpu,
    ),
    (
        "gpu_narrow_ints_in0_and_gpu_run_regressions",
        gpu_narrow_ints_in0_and_gpu_run_regressions,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "native_executable_gpu_dispatch_and_cpu_fallback_parity",
        native_executable_gpu_dispatch_and_cpu_fallback_parity,
    ),
    (
        "native_gpu_fd_isolation_and_regressions",
        native_gpu_fd_isolation_and_regressions,
    ),
    (
        "native_gpu_hot_loop_buffer_pool_and_aliasing_safety",
        native_gpu_hot_loop_buffer_pool_and_aliasing_safety,
    ),
];

const NATIVE_GPU_TRAINING_BODY: &str = r#"use std.console (Console, print)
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

fn run_all() <Gpu, Console, Alloc> {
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

const GPU_REGRESSIONS_SOURCE: &str = r#"use std.console (Console, print)
use std.gpu

struct BoxedArr {
  arr: [2]f32
}

fn narrow_u8_gpu(xs: [4]u8) -> [4]u8 <Gpu> {
  with device(gpu)
  mid: [4]u8 = for i { if xs[i] < 100 { xs[i] + 1 } else { 0 } }
  for i { if mid[i] < 100 { mid[i] * 2 } else { 0 } }
}

fn narrow_i16_gpu(xs: [4]i16) -> [4]i16 <Gpu> {
  with device(gpu)
  mid: [4]i16 = for i { if xs[i] > -1000 and xs[i] < 1000 { xs[i] - 5 } else { 0 } }
  for i { if mid[i] > -1000 and mid[i] < 1000 { mid[i] * 3 } else { 0 } }
}

fn in0_collision_gpu(s: BoxedArr) -> f32 <Gpu> {
  with device(gpu)
  in0: [2]f32 = [100.0, 200.0]
  _ = in0
  sum(s.arr)
}

fn gpu_run_two_fors(init: [4]f32) -> ([4]f32, [4]f32) <Gpu> {
  mut buf: gpu.Buffer[[4]f32] = gpu.upload(init)
  doubled = gpu.run(mut buf) { w ->
    (for i { w[i] + 1.0 }, for i { w[i] * 2.0 })
  }
  (gpu.download(take buf), doubled)
}

fn gpu_run_host_index(init: [4]f32) -> ([4]f32, f32) <Gpu> {
  mut buf: gpu.Buffer[[4]f32] = gpu.upload(init)
  mut first: f32 = 0.0
  loop _step in 0..2 {
    first = gpu.run(mut buf) { w ->
      next = for i { w[i] + 1.0 }
      (next, next[0])
    }
  }
  (gpu.download(take buf), first)
}

fn run_regressions() <Gpu, Console, Alloc> {
  u8s: [4]u8 = [1, 2, 3, 4]
  u8_out = narrow_u8_gpu(u8s)
  i16s: [4]i16 = [10, 2, 0, -5]
  i16_out = narrow_i16_gpu(i16s)
  s_sum = in0_collision_gpu(BoxedArr(arr: [1.5, 2.5]))
  (inc_w, dbl_w) = gpu_run_two_fors([1.0, 2.0, 3.0, 4.0])
  (idx_w, first) = gpu_run_host_index([10.0, 20.0, 30.0, 40.0])
  print("{u8_out[0]} {u8_out[1]} {u8_out[2]} {u8_out[3]}")
  print("{i16_out[0]} {i16_out[1]} {i16_out[2]} {i16_out[3]}")
  print("{s_sum}")
  print("{inc_w[0]} {inc_w[3]} {dbl_w[0]} {dbl_w[3]}")
  print("{idx_w[0]} {idx_w[3]} {first}")
}

fn main() <Gpu, Console, Alloc> {
  if gpu.available() {
    run_regressions()
  } else {
    with gpu.cpu()
    run_regressions()
  }
}
"#;

const GPU_AVAILABLE_SOURCE: &str = r#"use std.console (Console, print)
use std.gpu

fn main() <Console, Alloc> {
  avail = gpu.available()
  print("{avail}")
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
    let unhandled_src = format!(
        "{NATIVE_GPU_TRAINING_BODY}\nfn main() <Gpu, Console, Alloc> {{\n  run_all()\n}}\n"
    );
    // Explicit `with gpu.cpu()` discharges `<Gpu>` so `main` needs no `<Gpu>`!
    let cpu_handled_src = format!(
        "{NATIVE_GPU_TRAINING_BODY}\nfn main() <Console, Alloc> {{\n  with gpu.cpu()\n  run_all()\n}}\n"
    );

    let unhandled = lower(unhandled_src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(unhandled.uses_gpu(), "GPU program must report uses_gpu() == true");

    // Non-GPU program must report uses_gpu() == false.
    let plain = lower(b"fn main() {}\n").unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!plain.uses_gpu(), "plain program must report uses_gpu() == false");

    // Unhandled <Gpu> in evaluator (no hardware GPU) must fail loudly!
    let fail_run = scalar::run(&unhandled);
    assert_ne!(fail_run.status, 0, "unhandled <Gpu> without GPU must exit non-zero");

    // Explicit `with gpu.cpu()` runs cleanly in evaluator and produces exact results.
    let cpu_prog = lower(cpu_handled_src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let eval_run = scalar::run(&cpu_prog);
    assert_eq!(eval_run.status, 0);
    let eval_out = String::from_utf8(eval_run.stdout).expect("UTF-8 stdout");
    let got = parse_f32_lines(&eval_out);
    let expected = vec![
        vec![3.0, 9.0],
        vec![28.5, 11.0],
        vec![-1.0, 7.0, -2.75, 3.0],
        vec![0.5, 2.0, 7.5],
    ];
    assert_lines_close(&got, &expected, 1e-4, "evaluator explicit gpu.cpu()");

    // `gpu.available()` returns false in evaluator without aborting.
    let avail_prog = lower(GPU_AVAILABLE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let avail_run = scalar::run(&avail_prog);
    assert_eq!(avail_run.status, 0);
    assert_eq!(
        String::from_utf8(avail_run.stdout).expect("UTF-8").trim(),
        "false"
    );

    // Compiles to valid executables for every target in Target::ALL.
    let valid_headers: &[&[u8]] = &[b"\x7fELF", b"\xcf\xfa\xed\xfe", b"MZ", b"\0asm"];
    for &target in Target::ALL {
        let bytes = compile(unhandled_src.as_bytes(), target)
            .unwrap_or_else(|e| panic!("failed to compile for {}: {e:?}", target.name()));
        assert!(
            valid_headers.iter().any(|h| bytes.starts_with(h)),
            "unexpected header for {}",
            target.name()
        );
    }
}

fn gpu_narrow_ints_in0_and_gpu_run_regressions() {
    let program = lower(GPU_REGRESSIONS_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(program.uses_gpu());
    let eval_run = scalar::run(&program);
    assert_eq!(eval_run.status, 0);
    let eval_out = String::from_utf8(eval_run.stdout).expect("UTF-8 stdout");
    let got = parse_f32_lines(&eval_out);
    let expected = vec![
        vec![4.0, 6.0, 8.0, 10.0],
        vec![15.0, -9.0, -15.0, -30.0],
        vec![4.0],
        vec![2.0, 5.0, 2.0, 8.0],
        vec![12.0, 42.0, 12.0],
    ];
    assert_lines_close(&got, &expected, 1e-4, "gpu regressions evaluator");
}

fn write_exe(path: &std::path::Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write native executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod +x");
    }
}

fn native_executable_gpu_dispatch_and_cpu_fallback_parity() {
    let Some(host) = Target::host() else {
        eprintln!("skipping native_executable_gpu_dispatch_and_cpu_fallback_parity: unknown host");
        return;
    };
    let unhandled_src = format!(
        "{NATIVE_GPU_TRAINING_BODY}\nfn main() <Gpu, Console, Alloc> {{\n  run_all()\n}}\n"
    );
    let cpu_handled_src = format!(
        "{NATIVE_GPU_TRAINING_BODY}\nfn main() <Console, Alloc> {{\n  with gpu.cpu()\n  run_all()\n}}\n"
    );

    let dir = std::env::temp_dir().join(format!(
        "smith_gpu_native_dispatch_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);

    let gpu_exe = dir.join(host.executable_name("gpu_native_unhandled"));
    let cpu_exe = dir.join(host.executable_name("gpu_native_cpu_handler"));
    let avail_exe = dir.join(host.executable_name("gpu_available_probe"));
    write_exe(
        &gpu_exe,
        &compile(unhandled_src.as_bytes(), host).expect("compile unhandled gpu"),
    );
    write_exe(
        &cpu_exe,
        &compile(cpu_handled_src.as_bytes(), host).expect("compile gpu.cpu()"),
    );
    write_exe(
        &avail_exe,
        &compile(GPU_AVAILABLE_SOURCE.as_bytes(), host).expect("compile gpu.available()"),
    );

    let expected = vec![
        vec![3.0, 9.0],
        vec![28.5, 11.0],
        vec![-1.0, 7.0, -2.75, 3.0],
        vec![0.5, 2.0, 7.5],
    ];

    // 1. Unhandled <Gpu> binary with SMITH_GPU_DISABLE=1 MUST fail loudly.
    let mut fail_cmd = std::process::Command::new(&gpu_exe);
    fail_cmd.env("SMITH_GPU_DISABLE", "1");
    let fail_out = crate::clock::output_within(&mut fail_cmd, true).expect("run disabled gpu exe");
    assert!(
        !fail_out.status.success(),
        "unhandled <Gpu> binary with SMITH_GPU_DISABLE=1 must exit non-zero"
    );
    let fail_stderr = String::from_utf8_lossy(&fail_out.stderr);
    assert!(
        fail_stderr.contains("no GPU device") && fail_stderr.contains("gpu.cpu()"),
        "expected clear missing-GPU message naming gpu.cpu(), got: {fail_stderr}"
    );

    // 2. `with gpu.cpu()` standalone binary MUST succeed even with SMITH_GPU_DISABLE=1.
    let mut cpu_cmd = std::process::Command::new(&cpu_exe);
    cpu_cmd.env("SMITH_GPU_DISABLE", "1");
    let cpu_out = crate::clock::output_within(&mut cpu_cmd, true).expect("run gpu.cpu() exe");
    assert!(
        cpu_out.status.success(),
        "gpu.cpu() binary failed: status={:?}, stderr={}",
        cpu_out.status,
        String::from_utf8_lossy(&cpu_out.stderr)
    );
    let cpu_lines = parse_f32_lines(&String::from_utf8(cpu_out.stdout).expect("UTF-8 stdout"));
    assert_lines_close(&cpu_lines, &expected, 1e-4, "native gpu.cpu()");

    // 3. `gpu.available()` returns `false` under SMITH_GPU_DISABLE=1 without aborting.
    let mut av_dis_cmd = std::process::Command::new(&avail_exe);
    av_dis_cmd.env("SMITH_GPU_DISABLE", "1");
    let av_dis = crate::clock::output_within(&mut av_dis_cmd, true).expect("run avail disabled");
    assert!(av_dis.status.success());
    assert_eq!(String::from_utf8_lossy(&av_dis.stdout).trim(), "false");

    // 4. Probe live GPU availability in standalone binary; when present, run the
    //    unhandled <Gpu> standalone binary directly (NO smith run, NO GPU_FD!)
    //    and verify exact Metal/Vulkan parity with CPU.
    let mut av_cmd = std::process::Command::new(&avail_exe);
    av_cmd.env_remove("SMITH_GPU_DISABLE");
    let av_out = crate::clock::output_within(&mut av_cmd, true).expect("run avail live");
    assert!(av_out.status.success());
    let has_gpu = String::from_utf8_lossy(&av_out.stdout).trim() == "true";

    if has_gpu {
        let mut live_cmd = std::process::Command::new(&gpu_exe);
        live_cmd.env_remove("SMITH_GPU_DISABLE");
        let live_out =
            crate::clock::output_within(&mut live_cmd, true).expect("run standalone native gpu");
        assert!(
            live_out.status.success(),
            "standalone native GPU execution failed: status={:?}, stderr={}",
            live_out.status,
            String::from_utf8_lossy(&live_out.stderr)
        );
        let live_lines =
            parse_f32_lines(&String::from_utf8(live_out.stdout).expect("UTF-8 stdout"));
        assert_lines_close(&live_lines, &cpu_lines, 1e-4, "standalone native gpu vs cpu");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

fn native_gpu_fd_isolation_and_regressions() {
    let Some(host) = Target::host() else {
        eprintln!("skipping native_gpu_fd_isolation_and_regressions: unknown host");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "smith_gpu_fd_isolation_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);

    // 1. Standalone binary opening 3 files via std.fs before running `with device(gpu)`
    //    and `gpu.upload`/`gpu.run`/`gpu.download` must never corrupt user fds.
    let f1 = dir.join("file1.bin");
    let f2 = dir.join("file2.bin");
    let f3 = dir.join("file3.bin");
    let f1_s = f1.to_str().expect("utf8 path").replace('\\', "\\\\");
    let f2_s = f2.to_str().expect("utf8 path").replace('\\', "\\\\");
    let f3_s = f3.to_str().expect("utf8 path").replace('\\', "\\\\");
    let fd_src = format!(
        r#"use std.console (Console, print)
use std.fs (Error, Fs, create, write)
use std.gpu

fn scale_gpu(xs: [4]f32) -> [4]f32 <Gpu> {{
  with device(gpu)
  for i {{ xs[i] * 3.0 }}
}}

fn work() -> [4]f32 <Gpu> {{
  ys = scale_gpu([1.0, 2.0, 3.0, 4.0])
  mut buf: gpu.Buffer[[4]f32] = gpu.upload(ys)
  _ = gpu.run(mut buf) {{ w ->
    next = for i {{ w[i] + 1.0 }}
    (next, next[0])
  }}
  gpu.download(take buf)
}}

fn main() -> Result[(), Error] <Gpu, Fs, Console, Alloc> {{
  with a = create("{f1_s}")
  with b = create("{f2_s}")
  with c = create("{f3_s}")
  try write(a, 0, [65, 66, 67])
  try write(b, 0, [68, 69, 70])
  try write(c, 0, [71, 72, 73])
  done = if gpu.available() {{
    work()
  }} else {{
    with gpu.cpu()
    work()
  }}
  print("{{done[0]}} {{done[3]}}")
  .ok(())
}}
"#
    );
    let fd_bytes = compile(fd_src.as_bytes(), host)
        .unwrap_or_else(|e| panic!("failed to compile fd isolation test: {e:?}"));
    let fd_exe = dir.join(host.executable_name("gpu_fd_isolation"));
    write_exe(&fd_exe, &fd_bytes);

    let mut fd_cmd = std::process::Command::new(&fd_exe);
    let fd_out = crate::clock::output_within(&mut fd_cmd, true).expect("run fd isolation exe");
    assert!(
        fd_out.status.success(),
        "fd isolation exe failed: status={:?}, stderr={}",
        fd_out.status,
        String::from_utf8_lossy(&fd_out.stderr)
    );
    let fd_lines = parse_f32_lines(&String::from_utf8(fd_out.stdout).expect("utf8"));
    assert_lines_close(&fd_lines, &[vec![4.0, 13.0]], 1e-4, "fd isolation output");
    assert_eq!(std::fs::read(&f1).expect("read f1"), b"ABC", "file 1 corrupted");
    assert_eq!(std::fs::read(&f2).expect("read f2"), b"DEF", "file 2 corrupted");
    assert_eq!(std::fs::read(&f3).expect("read f3"), b"GHI", "file 3 corrupted");

    // 2. Narrow integer arrays ([4]u8, [4]i16), in0 collision, and gpu.run
    //    two-for / host-index regressions natively (both explicit CPU & live GPU).
    let reg_bytes = compile(GPU_REGRESSIONS_SOURCE.as_bytes(), host)
        .unwrap_or_else(|e| panic!("failed to compile regressions test: {e:?}"));
    let reg_exe = dir.join(host.executable_name("gpu_regressions"));
    write_exe(&reg_exe, &reg_bytes);

    let expected = vec![
        vec![4.0, 6.0, 8.0, 10.0],
        vec![15.0, -9.0, -15.0, -30.0],
        vec![4.0],
        vec![2.0, 5.0, 2.0, 8.0],
        vec![12.0, 42.0, 12.0],
    ];
    let mut reg_cpu_cmd = std::process::Command::new(&reg_exe);
    reg_cpu_cmd.env("SMITH_GPU_DISABLE", "1");
    let reg_cpu_out =
        crate::clock::output_within(&mut reg_cpu_cmd, true).expect("run regressions cpu");
    assert!(
        reg_cpu_out.status.success(),
        "regressions cpu failed: status={:?}, stderr={}",
        reg_cpu_out.status,
        String::from_utf8_lossy(&reg_cpu_out.stderr)
    );
    let reg_cpu_lines = parse_f32_lines(&String::from_utf8(reg_cpu_out.stdout).expect("utf8"));
    assert_lines_close(&reg_cpu_lines, &expected, 1e-4, "native regressions cpu");

    let mut reg_gpu_cmd = std::process::Command::new(&reg_exe);
    reg_gpu_cmd.env_remove("SMITH_GPU_DISABLE");
    let reg_gpu_out =
        crate::clock::output_within(&mut reg_gpu_cmd, true).expect("run regressions live");
    assert!(
        reg_gpu_out.status.success(),
        "regressions live failed: status={:?}, stderr={}",
        reg_gpu_out.status,
        String::from_utf8_lossy(&reg_gpu_out.stderr)
    );
    let reg_gpu_lines = parse_f32_lines(&String::from_utf8(reg_gpu_out.stdout).expect("utf8"));
    assert_lines_close(&reg_gpu_lines, &expected, 1e-4, "native regressions live");

    let _ = std::fs::remove_dir_all(&dir);
}

fn native_gpu_hot_loop_buffer_pool_and_aliasing_safety() {
    let Some(host) = Target::host() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("smith_gpu_pool_hot_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    let src = r#"use std.console (Console, print)
use std.gpu

fn hot_pool_stress() <Gpu, Console, Alloc> {
  mut acc_small: f32 = 0.0
  mut acc_med: f32 = 0.0
  mut acc_large: f32 = 0.0
  mut s: f32 = 1.0

  // Repeated upload -> multi-kernel gpu.run -> download across multiple size classes
  // (16 B & 256 B sharing the 256 B class, plus 1024 B class) to verify buffer reuse
  // and zero in-flight aliasing corruption over 160 iterations.
  loop _step in 0..160 {
    mut b4: gpu.Buffer[[4]f32] = gpu.upload([s, s + 1.0, s + 2.0, s + 3.0])
    loss4 = gpu.run(mut b4) { w ->
      mid = for i { w[i] * 2.0 + 1.0 }
      next = for i { mid[i] * 0.5 }
      (next, sum(for i { next[i] }))
    }
    d4 = gpu.download(take b4)
    acc_small = acc_small + loss4 + d4[0] + d4[3]

    init64: [64]f32 = for _i { s }
    mut b64: gpu.Buffer[[64]f32] = gpu.upload(init64)
    loss64 = gpu.run(mut b64) { w ->
      next = for i { w[i] + 0.25 }
      (next, mean(for i { next[i] }))
    }
    d64 = gpu.download(take b64)
    acc_med = acc_med + loss64 + d64[0] + d64[63]

    init256: [256]f32 = for _i { s * 0.5 }
    mut b256: gpu.Buffer[[256]f32] = gpu.upload(init256)
    loss256 = gpu.run(mut b256) { w ->
      next = for i { w[i] * 2.0 - 0.5 }
      (next, mean(for i { next[i] }))
    }
    d256 = gpu.download(take b256)
    acc_large = acc_large + loss256 + d256[0] + d256[255]

    s = if s > 7.0 { 1.0 } else { s + 1.0 }
  }
  print("{acc_small} {acc_med} {acc_large}")
}

fn main() <Gpu, Console, Alloc> {
  if gpu.available() {
    hot_pool_stress()
  } else {
    with gpu.cpu()
    hot_pool_stress()
  }
}
"#;
    let exe_bytes = compile(src.as_bytes(), host)
        .unwrap_or_else(|e| panic!("failed to compile hot pool stress test: {e:?}"));
    let exe = dir.join(host.executable_name("gpu_pool_hot"));
    write_exe(&exe, &exe_bytes);

    let mut cpu_cmd = std::process::Command::new(&exe);
    cpu_cmd.env("SMITH_GPU_DISABLE", "1");
    let cpu_out = crate::clock::output_within(&mut cpu_cmd, true).expect("run hot pool cpu");
    assert!(
        cpu_out.status.success(),
        "hot pool cpu failed: status={:?}, stderr={}",
        cpu_out.status,
        String::from_utf8_lossy(&cpu_out.stderr)
    );
    let cpu_lines = parse_f32_lines(&String::from_utf8(cpu_out.stdout).expect("utf8"));
    assert_eq!(cpu_lines.len(), 1);
    assert_eq!(cpu_lines[0].len(), 3);

    let mut gpu_cmd = std::process::Command::new(&exe);
    gpu_cmd.env_remove("SMITH_GPU_DISABLE");
    let gpu_out = crate::clock::output_within(&mut gpu_cmd, true).expect("run hot pool live");
    assert!(
        gpu_out.status.success(),
        "hot pool live failed: status={:?}, stderr={}",
        gpu_out.status,
        String::from_utf8_lossy(&gpu_out.stderr)
    );
    let gpu_lines = parse_f32_lines(&String::from_utf8(gpu_out.stdout).expect("utf8"));
    assert_lines_close(&gpu_lines, &cpu_lines, 1e-2, "hot pool live vs cpu");

    let _ = std::fs::remove_dir_all(&dir);
}

