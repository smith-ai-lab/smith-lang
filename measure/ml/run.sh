#!/bin/sh
# ML benchmark harness comparing Smith (CPU and `with device(gpu)`) against
# baseline C (-O3), optional PyTorch, and optional MLX on:
#   1. f32 GEMM across four orders of magnitude of FLOPs (64, 256, 1024, 2048)
#      and f16 GEMM ([128, 128] @ [128, 128])
#   2. Transformer (RMSNorm + Causal RoPE Attention + SwiGLU) + Titans training step
#   3. Predictive Coding settle_until + local weight update step
#
# Usage: sh measure/ml/run.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

os=$(uname -s)
arch=$(uname -m)

file_bytes() {
  if [ "$os" = "Darwin" ]; then
    stat -f %z "$1"
  else
    stat -c %s "$1"
  fi
}

# Build the release Smith compiler unless overridden via SMITH.
if [ -n "${SMITH:-}" ]; then
  smith="$SMITH"
  if [ ! -x "$smith" ]; then
    echo "error: SMITH='$smith' is not executable" >&2
    exit 1
  fi
else
  smith="$root/bootstrap/target/release/smith"
  (cd "$root/bootstrap" && cargo build --release --locked --quiet)
fi

# Pick C compiler and check whether -march=native is supported.
if command -v gcc >/dev/null 2>&1; then
  cc_bin=gcc
elif command -v cc >/dev/null 2>&1; then
  cc_bin=cc
else
  echo "error: no C compiler (gcc or cc) found on PATH" >&2
  exit 1
fi

cc_flags="-O3"
if "$cc_bin" -O3 -march=native -x c - -o "$work/probe" >/dev/null 2>&1 <<'EOF'
int main(void) { return 0; }
EOF
then
  cc_flags="-O3 -march=native"
fi
rm -f "$work/probe"

# Build the portable wait4() runner (wall-clock ms + peak RSS in KB).
"$cc_bin" -O2 "$here/c/rss_runner.c" -o "$work/rss_runner"

# Detect GPU runtime availability for `smith run` (macOS Metal or Linux Vulkan).
has_gpu=0
if [ "$os" = "Darwin" ]; then
  has_gpu=1
elif [ "$os" = "Linux" ] && command -v ldconfig >/dev/null 2>&1 && ldconfig -p 2>/dev/null | grep -q 'libvulkan\.so\.1'; then
  has_gpu=1
fi

# Detect optional Python ML frameworks.
has_torch=0
has_torch_gpu=0
has_mlx=0
if command -v python3 >/dev/null 2>&1; then
  if python3 -c "import torch" >/dev/null 2>&1; then
    has_torch=1
    if python3 -c "import torch; exit(0 if (torch.cuda.is_available() or torch.backends.mps.is_available()) else 1)" >/dev/null 2>&1; then
      has_torch_gpu=1
    fi
  fi
  if python3 -c "import mlx.core" >/dev/null 2>&1; then
    has_mlx=1
  fi
fi

failed=0

format_exit() {
  rc="$1"
  if [ "$rc" -gt 128 ]; then
    sig_num=$((rc - 128))
    sig_name=$(kill -l "$sig_num" 2>/dev/null || true)
    if [ -n "$sig_name" ]; then
      case "$sig_name" in
        SIG*) ;;
        *) sig_name="SIG$sig_name" ;;
      esac
      printf 'exit=%s (%s)' "$rc" "$sig_name"
      return
    fi
  fi
  printf 'exit=%s' "$rc"
}

# Helper: run a command under rss_runner, parse RESULT + RUNNER lines, and print a table row.
run_and_record() {
  fb_bench="$1"
  fb_backend="$2"
  bin_size="$3"
  shift 3
  out_file="$work/out.txt"
  err_file="$work/err.txt"
  rc=0
  "$work/rss_runner" "$@" >"$out_file" 2>"$err_file" || rc=$?
  if [ "$rc" -ne 0 ]; then
    exit_desc=$(format_exit "$rc")
    echo "error: benchmark failed ($exit_desc): $*" >&2
    if [ -s "$out_file" ]; then
      echo "--- stdout ---" >&2
      cat "$out_file" >&2
    fi
    if [ -s "$err_file" ]; then
      echo "--- stderr ---" >&2
      cat "$err_file" >&2
    fi
    printf "%-20s %-14s %s\n" "$fb_bench" "$fb_backend" "FAILED ($exit_desc)"
    failed=1
    return 0
  fi

  res_line=$(grep '^RESULT ' "$out_file" | head -n 1 || true)
  run_line=$(grep '^RUNNER ' "$err_file" | tail -n 1 || true)
  if [ -z "$res_line" ]; then
    echo "error: missing RESULT line from command: $*" >&2
    if [ -s "$out_file" ]; then
      echo "--- stdout ---" >&2
      cat "$out_file" >&2
    fi
    if [ -s "$err_file" ]; then
      echo "--- stderr ---" >&2
      cat "$err_file" >&2
    fi
    printf "%-20s %-14s %s\n" "$fb_bench" "$fb_backend" "FAILED (missing RESULT)"
    failed=1
    return 0
  fi

  awk -v res="$res_line" -v run="$run_line" -v bsize="$bin_size" '
    function get_field(line, key,    n, arr, i, kv) {
      n = split(line, arr, " ")
      for (i = 1; i <= n; i++) {
        if (index(arr[i], key "=") == 1) {
          return substr(arr[i], length(key) + 2)
        }
      }
      return ""
    }
    BEGIN {
      bench = get_field(res, "benchmark")
      backend = get_field(res, "backend")
      steps = get_field(res, "steps") + 0
      elapsed_ms = get_field(res, "elapsed_ms") + 0.0
      flops = get_field(res, "flops_per_step") + 0.0
      wall_ms = get_field(run, "wall_ms") + 0.0
      mark_ms_str = get_field(run, "mark_ms")
      rss_kb = get_field(run, "rss_kb") + 0

      # Prefer sub-ms BENCH_START/BENCH_END timing from rss_runner when emitted.
      if (mark_ms_str != "") {
        elapsed_ms = mark_ms_str + 0.0
      }

      # Fall back to external wall_ms if internal millisecond timer rounded to 0.
      if (elapsed_ms <= 0.0 && wall_ms > 0.0) {
        elapsed_ms = wall_ms
      }
      ms_step = (steps > 0) ? (elapsed_ms / steps) : 0.0
      if (flops > 0.0 && ms_step > 0.0) {
        gflops = sprintf("%.2f", flops / (ms_step * 1e6))
      } else {
        gflops = "-"
      }
      if (rss_kb >= 1024) {
        rss_str = sprintf("%.2f MB (%d KB)", rss_kb / 1024.0, rss_kb)
      } else {
        rss_str = sprintf("%d KB", rss_kb)
      }
      printf "%-20s %-14s %10.3f %10s %22s %12s\n", bench, backend, ms_step, gflops, rss_str, bsize
    }
  '
}

build_and_run_smith() {
  name="$1"
  cp "$here/smith/$name.smith" "$work/$name.smith"
  build_log="$work/build.log"
  rc=0
  (cd "$work" && "$smith" build "$name.smith") >"$build_log" 2>&1 || rc=$?
  if [ "$rc" -ne 0 ]; then
    exit_desc=$(format_exit "$rc")
    echo "error: smith build failed for $name.smith ($exit_desc)" >&2
    if [ -s "$build_log" ]; then
      cat "$build_log" >&2
    fi
    printf "%-20s %-14s %s\n" "$name" "smith" "FAILED (build $exit_desc)"
    failed=1
    return 0
  fi
  bsize=$(file_bytes "$work/$name")
  run_and_record "$name" "smith" "$bsize" "$work/$name"
}

build_and_run_c() {
  macro="$1"
  out_name="$2"
  build_log="$work/build.log"
  rc=0
  # shellcheck disable=SC2086
  "$cc_bin" $cc_flags "-D$macro" "$here/c/bench.c" -lm -o "$work/$out_name" >"$build_log" 2>&1 || rc=$?
  if [ "$rc" -ne 0 ]; then
    exit_desc=$(format_exit "$rc")
    echo "error: C build failed for $out_name ($exit_desc)" >&2
    if [ -s "$build_log" ]; then
      cat "$build_log" >&2
    fi
    printf "%-20s %-14s %s\n" "$out_name" "c" "FAILED (build $exit_desc)"
    failed=1
    return 0
  fi
  bsize=$(file_bytes "$work/$out_name")
  run_and_record "$out_name" "c" "$bsize" "$work/$out_name"
}

echo "== measure/ml benchmark harness"
echo "Host: $os $arch | C compiler: $cc_bin $cc_flags | GPU runtime: $([ "$has_gpu" = "1" ] && echo "native standalone" || echo "explicit gpu.cpu()")"
if [ "$has_torch" = "0" ]; then
  echo "PyTorch: skipped (not installed)"
else
  echo "PyTorch: available (gpu=$([ "$has_torch_gpu" = "1" ] && echo "yes" || echo "no"))"
fi
if [ "$has_mlx" = "0" ]; then
  echo "MLX: skipped (not installed)"
else
  echo "MLX: available"
fi
echo ""
printf "%-20s %-14s %10s %10s %22s %12s\n" "Benchmark" "Backend" "ms/step" "GFLOP/s" "Peak RSS" "Binary (B)"
printf "%-20s %-14s %10s %10s %22s %12s\n" "--------------------" "--------------" "----------" "----------" "----------------------" "------------"

run_gemm_f32_size() {
  size="$1"
  bench="gemm_f32_$size"
  build_and_run_smith "${bench}_cpu"
  build_and_run_smith "${bench}_gpu"
  build_and_run_c "BENCH_GEMM_F32_${size}" "bench_${bench}"
  if [ "$has_torch" = "1" ]; then
    run_and_record "$bench" "pytorch-cpu" "-" python3 "$here/pytorch/bench.py" "$bench" cpu
    if [ "$has_torch_gpu" = "1" ]; then
      run_and_record "$bench" "pytorch-gpu" "-" python3 "$here/pytorch/bench.py" "$bench" auto
    fi
  fi
  if [ "$has_mlx" = "1" ]; then
    run_and_record "$bench" "mlx" "-" python3 "$here/mlx/bench.py" "$bench"
  fi
}

# 1. GEMM f32 across four orders of magnitude of FLOPs (64, 256, 1024, 2048)
run_gemm_f32_size 64
run_gemm_f32_size 256
run_gemm_f32_size 1024
run_gemm_f32_size 2048

# 2. GEMM f16 ([128, 128] @ [128, 128], f16 storage + f32 accumulation)
build_and_run_smith gemm_f16_gpu
build_and_run_c BENCH_GEMM_F16 bench_gemm_f16
if [ "$has_torch" = "1" ]; then
  run_and_record "gemm_f16" "pytorch-cpu" "-" python3 "$here/pytorch/bench.py" gemm_f16 cpu
  if [ "$has_torch_gpu" = "1" ]; then
    run_and_record "gemm_f16" "pytorch-gpu" "-" python3 "$here/pytorch/bench.py" gemm_f16 auto
  fi
fi
if [ "$has_mlx" = "1" ]; then
  run_and_record "gemm_f16" "mlx" "-" python3 "$here/mlx/bench.py" gemm_f16
fi

# 3. Transformer (RMSNorm + Causal RoPE Attention + SwiGLU) + Titans + Muon
build_and_run_smith transformer_titans_cpu
build_and_run_smith transformer_titans_gpu
build_and_run_c BENCH_TRANSFORMER_TITANS bench_transformer_titans
if [ "$has_torch" = "1" ]; then
  run_and_record "transformer_titans" "pytorch-cpu" "-" python3 "$here/pytorch/bench.py" transformer_titans cpu
  if [ "$has_torch_gpu" = "1" ]; then
    run_and_record "transformer_titans" "pytorch-gpu" "-" python3 "$here/pytorch/bench.py" transformer_titans auto
  fi
fi
if [ "$has_mlx" = "1" ]; then
  run_and_record "transformer_titans" "mlx" "-" python3 "$here/mlx/bench.py" transformer_titans
fi

# 4. Predictive Coding settle_until + local weight update
build_and_run_smith pc_settle_cpu
build_and_run_smith pc_settle_gpu
build_and_run_c BENCH_PC_SETTLE bench_pc_settle
if [ "$has_torch" = "1" ]; then
  run_and_record "pc_settle" "pytorch-cpu" "-" python3 "$here/pytorch/bench.py" pc_settle cpu
  if [ "$has_torch_gpu" = "1" ]; then
    run_and_record "pc_settle" "pytorch-gpu" "-" python3 "$here/pytorch/bench.py" pc_settle auto
  fi
fi
if [ "$has_mlx" = "1" ]; then
  run_and_record "pc_settle" "mlx" "-" python3 "$here/mlx/bench.py" pc_settle
fi

exit "$failed"
