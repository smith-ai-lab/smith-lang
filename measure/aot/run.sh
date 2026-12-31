#!/bin/sh
# Benchmarks Smith Wasm-to-native AOT compile time and runtime against direct
# Smith native compilation and Node.js (when available).
# Usage: sh measure/aot/run.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
if [ -n "${SMITH_BIN:-}" ]; then
  smith_bin="$SMITH_BIN"
else
  smith_bin="$root/bootstrap/target/release/smith"
  (cd "$root/bootstrap" && CARGO_BUILD_JOBS=1 cargo build --release --bin smith)
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

cp "$here/bench.smith" "$tmp/bench.smith"

now_ms() {
  python3 -c 'import time; print(int(time.perf_counter() * 1000))'
}

time_cmd() {
  label="$1"
  shift
  t0=$(now_ms)
  "$@" >/dev/null
  t1=$(now_ms)
  echo "$label: $((t1 - t0)) ms"
}

echo "=== Wasm AOT Benchmark (fib(35) + 20M LCG iterations) ==="

# 1. Direct Smith native build
t0=$(now_ms)
"$smith_bin" build "$tmp/bench.smith" -o "$tmp/bench_native"
t1=$(now_ms)
native_compile_ms=$((t1 - t0))

# 2. Smith -> .wasm build
t0=$(now_ms)
(cd "$tmp" && "$smith_bin" build --target wasm "$tmp/bench.smith")
t1=$(now_ms)
wasm_compile_ms=$((t1 - t0))

# 3. .wasm -> native AOT build
t0=$(now_ms)
"$smith_bin" build "$tmp/bench.wasm" -o "$tmp/bench_aot"
t1=$(now_ms)
aot_compile_ms=$((t1 - t0))

echo "Compile times:"
echo "  smith build bench.smith (direct native): ${native_compile_ms} ms"
echo "  smith build --target wasm bench.smith:   ${wasm_compile_ms} ms"
echo "  smith build bench.wasm (Wasm -> native): ${aot_compile_ms} ms"

# Verify identical output
out_native=$("$tmp/bench_native")
out_aot=$("$tmp/bench_aot")
if [ "$out_native" != "$out_aot" ]; then
  echo "ERROR: output mismatch! native='$out_native' aot='$out_aot'" >&2
  exit 1
fi
echo "Verified output: $out_native"

echo "Runtime (best of 3 runs):"
best_ms() {
  best=999999999
  for _ in 1 2 3; do
    t0=$(now_ms)
    "$@" >/dev/null
    t1=$(now_ms)
    dt=$((t1 - t0))
    if [ "$dt" -lt "$best" ]; then
      best="$dt"
    fi
  done
  echo "$best"
}

rt_native=$(best_ms "$tmp/bench_native")
rt_aot=$(best_ms "$tmp/bench_aot")
echo "  Direct native binary:    ${rt_native} ms"
echo "  Wasm AOT native binary:  ${rt_aot} ms"

if command -v node >/dev/null 2>&1; then
  out_node=$(node "$tmp/bench.js")
  if [ "$out_node" != "$out_native" ]; then
    echo "ERROR: node output mismatch! node='$out_node'" >&2
    exit 1
  fi
  rt_node=$(best_ms node "$tmp/bench.js")
  echo "  Node.js (V8 Wasm JIT):   ${rt_node} ms"
fi
