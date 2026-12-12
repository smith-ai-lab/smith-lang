#!/bin/sh
# ML benchmark harness comparing Smith (CPU and `with device(gpu)`) against
# baseline C (-O3), optional PyTorch, and optional MLX on:
#   1. f32 and f16 GEMM ([128, 128] @ [128, 128])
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

# Build the release Smith compiler if not already present.
smith="$root/bootstrap/target/release/smith"
if [ ! -x "$smith" ]; then
  echo "Building smith compiler (release)..." >&2
  (cd "$root/bootstrap" && CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=1 cargo build --release --locked)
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

# Helper: run a command under rss_runner, parse RESULT + RUNNER lines, and print a table row.
run_and_record() {
  bin_size="$1"
  shift
  out_file="$work/out.txt"
  err_file="$work/err.txt"
  "$work/rss_runner" "$@" >"$out_file" 2>"$err_file"

  res_line=$(grep '^RESULT ' "$out_file" | head -n 1)
  run_line=$(grep '^RUNNER ' "$err_file" | tail -n 1)
  if [ -z "$res_line" ]; then
    echo "error: missing RESULT line from command: $*" >&2
    cat "$out_file" >&2
    cat "$err_file" >&2
    exit 1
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
      rss_kb = get_field(run, "rss_kb") + 0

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
  is_gpu="$2"
  cp "$here/smith/$name.smith" "$work/$name.smith"
  (cd "$work" && "$smith" build "$name.smith" >/dev/null)
  bsize=$(file_bytes "$work/$name")
  if [ "$is_gpu" = "1" ] && [ "$has_gpu" = "1" ]; then
    (cd "$work" && run_and_record "$bsize" "$smith" run "$name.smith")
  else
    run_and_record "$bsize" "$work/$name"
  fi
}

build_and_run_c() {
  macro="$1"
  out_name="$2"
  # shellcheck disable=SC2086
  "$cc_bin" $cc_flags "-D$macro" "$here/c/bench.c" -lm -o "$work/$out_name"
  bsize=$(file_bytes "$work/$out_name")
  run_and_record "$bsize" "$work/$out_name"
}

echo "== measure/ml benchmark harness"
echo "Host: $os $arch | C compiler: $cc_bin $cc_flags | GPU runtime: $([ "$has_gpu" = "1" ] && echo "available" || echo "CPU fallback")"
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

# 1. GEMM f32 ([128, 128] @ [128, 128])
build_and_run_smith gemm_f32_cpu 0
build_and_run_smith gemm_f32_gpu 1
build_and_run_c BENCH_GEMM_F32 bench_gemm_f32
if [ "$has_torch" = "1" ]; then
  run_and_record "-" python3 "$here/pytorch/bench.py" gemm_f32 cpu
  if [ "$has_torch_gpu" = "1" ]; then
    run_and_record "-" python3 "$here/pytorch/bench.py" gemm_f32 auto
  fi
fi
if [ "$has_mlx" = "1" ]; then
  run_and_record "-" python3 "$here/mlx/bench.py" gemm_f32
fi

# 2. GEMM f16 ([128, 128] @ [128, 128], f16 storage + f32 accumulation)
build_and_run_smith gemm_f16_gpu 1
build_and_run_c BENCH_GEMM_F16 bench_gemm_f16
if [ "$has_torch" = "1" ]; then
  run_and_record "-" python3 "$here/pytorch/bench.py" gemm_f16 cpu
  if [ "$has_torch_gpu" = "1" ]; then
    run_and_record "-" python3 "$here/pytorch/bench.py" gemm_f16 auto
  fi
fi
if [ "$has_mlx" = "1" ]; then
  run_and_record "-" python3 "$here/mlx/bench.py" gemm_f16
fi

# 3. Transformer (RMSNorm + Causal RoPE Attention + SwiGLU) + Titans + Muon
build_and_run_smith transformer_titans_cpu 0
build_and_run_smith transformer_titans_gpu 1
build_and_run_c BENCH_TRANSFORMER_TITANS bench_transformer_titans
if [ "$has_torch" = "1" ]; then
  run_and_record "-" python3 "$here/pytorch/bench.py" transformer_titans cpu
  if [ "$has_torch_gpu" = "1" ]; then
    run_and_record "-" python3 "$here/pytorch/bench.py" transformer_titans auto
  fi
fi
if [ "$has_mlx" = "1" ]; then
  run_and_record "-" python3 "$here/mlx/bench.py" transformer_titans
fi

# 4. Predictive Coding settle_until + local weight update
build_and_run_smith pc_settle_cpu 0
build_and_run_smith pc_settle_gpu 1
build_and_run_c BENCH_PC_SETTLE bench_pc_settle
if [ "$has_torch" = "1" ]; then
  run_and_record "-" python3 "$here/pytorch/bench.py" pc_settle cpu
  if [ "$has_torch_gpu" = "1" ]; then
    run_and_record "-" python3 "$here/pytorch/bench.py" pc_settle auto
  fi
fi
if [ "$has_mlx" = "1" ]; then
  run_and_record "-" python3 "$here/mlx/bench.py" pc_settle
fi
