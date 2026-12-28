//! Automatic single-consumer array fusion (`knowledge/language/buffers.md`) on
//! CPU and `device(gpu)` (MSL and SPIR-V): zero intermediate buffer allocation
//! for single-consumer `for`/`map`/`sum`/`mean` chains, materialization for
//! multi-consumer and repeated-read arrays, and semantic equivalence against
//! unfused evaluation.

use smith::{emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "single_consumer_for_and_map_chains_allocate_zero_intermediate_buffers_on_cpu_and_gpu",
        single_consumer_for_and_map_chains_allocate_zero_intermediate_buffers_on_cpu_and_gpu,
    ),
    (
        "multi_consumer_and_repeated_read_arrays_materialize_buffers",
        multi_consumer_and_repeated_read_arrays_materialize_buffers,
    ),
    (
        "fused_chains_match_unfused_reference_property",
        fused_chains_match_unfused_reference_property,
    ),
];

fn lowered(source: &str) -> scalar::Program {
    lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}\n{source}"))
}

fn eval_stdout(source: &str) -> String {
    let prog = lowered(source);
    let out = scalar::run(&prog);
    assert_eq!(out.status, 0, "evaluator exited {}\n{source}", out.status);
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

/// Counts array-sized stack frames (`Op::Frame { bytes >= min_bytes }`) and
/// heap allocations (`Op::System { call: Allocate }`) inside a named function.
fn count_array_allocs(prog: &scalar::Program, fn_suffix: &str, min_bytes: u64) -> (usize, usize) {
    let func = prog
        .functions
        .iter()
        .find(|f| f.name == fn_suffix || f.name.ends_with(&format!(".{fn_suffix}")))
        .unwrap_or_else(|| panic!("function `{fn_suffix}` not found in lowered program"));
    let mut frames = 0usize;
    let mut allocs = 0usize;
    for blk in &func.blocks {
        for ins in &blk.instructions {
            match &ins.op {
                scalar::Op::Frame { bytes } if *bytes >= min_bytes => frames += 1,
                scalar::Op::System {
                    call: scalar::System::Allocate,
                    ..
                } => allocs += 1,
                scalar::Op::Call { function, .. }
                    if prog.functions[*function].name == "<stack_take>" =>
                {
                    allocs += 1;
                }
                _ => {}
            }
        }
    }
    (frames, allocs)
}

/// Counts `<gpu_dispatch>` calls inside a named function.
fn count_gpu_dispatches(prog: &scalar::Program, fn_suffix: &str) -> usize {
    let func = prog
        .functions
        .iter()
        .find(|f| f.name == fn_suffix || f.name.ends_with(&format!(".{fn_suffix}")))
        .unwrap_or_else(|| panic!("function `{fn_suffix}` not found in lowered program"));
    let mut dispatches = 0usize;
    for blk in &func.blocks {
        for ins in &blk.instructions {
            if let scalar::Op::Call { function, .. } = &ins.op
                && prog.functions[*function].name == "<gpu_dispatch>"
            {
                dispatches += 1;
            }
        }
    }
    dispatches
}

fn single_consumer_for_and_map_chains_allocate_zero_intermediate_buffers_on_cpu_and_gpu() {
    // 1. CPU IR verification on boxed arrays ([128]f32 = 512 bytes) and
    //    small unboxed arrays ([4]f32 = 16 bytes), covering 1D/2D/3D `for` and `map`.
    let cpu_src = r#"use std.console (Console, print)

fn add_five(x: f32) -> f32 { x + 5.0 }
fn mul_two(x: f32) -> f32 { x * 2.0 }

fn squares_plus_five_small(xs: [4]f32) -> f32 {
  ys = for i { xs[i] * xs[i] }
  zs = for i { ys[i] + 5.0 }
  sum(zs)
}

fn squares_plus_five_boxed(xs: [128]f32) -> f32 {
  ys = for i { xs[i] * xs[i] }
  zs = for i { ys[i] + 5.0 }
  sum(zs)
}

fn chain_2d_sum(m: [8, 16]f32) -> f32 {
  a = for r, c { m[r, c] * 2.0 }
  b = for r, c { a[r, c] + 1.0 }
  sum(b)
}

fn chain_3d_for(t: [4, 4, 8]f32) -> [4, 4, 8]f32 {
  a = for r, c, ch { t[r, c, ch] + 1.0 }
  b = for r, c, ch { a[r, c, ch] * 3.0 }
  for r, c, ch { b[r, c, ch] - 2.0 }
}

fn chain_map_for_sum(xs: [128]f32, scale: f32) -> f32 {
  a = map({ x -> x * scale }, xs)
  b = for i { a[i] + 1.0 }
  c = map(add_five, b)
  sum(c)
}

fn chain_for_map_out(xs: [128]f32) -> [128]f32 {
  a = for i { xs[i] + 1.0 }
  map(mul_two, a)
}

fn main() <Console, Alloc> {
  s: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  x: [128]f32 = for i { 1.0 }
  m: [8, 16]f32 = for r, c { 1.0 }
  t: [4, 4, 8]f32 = for r, c, ch { 2.0 }
  r3 = chain_3d_for(t)
  rm = chain_for_map_out(x)
  print("{squares_plus_five_small(s)}")
  print("{squares_plus_five_boxed(x)}")
  print("{chain_2d_sum(m)}")
  print("{r3[0, 0, 0]} {r3[3, 3, 7]}")
  print("{chain_map_for_sum(x, 2.0)}")
  print("{rm[0]} {rm[127]}")
}
"#;

    let prog = lowered(cpu_src);
    // Reduction chains allocate zero heap buffers and zero intermediate array frames.
    assert_eq!(
        count_array_allocs(&prog, "squares_plus_five_boxed", 512),
        (0, 0),
        "squares_plus_five_boxed must allocate zero intermediate buffers"
    );
    assert_eq!(
        count_array_allocs(&prog, "chain_2d_sum", 512),
        (0, 0),
        "chain_2d_sum must allocate zero intermediate buffers"
    );
    assert_eq!(
        count_array_allocs(&prog, "chain_map_for_sum", 512),
        (0, 0),
        "chain_map_for_sum must allocate zero intermediate buffers"
    );
    // Array-producing chains allocate only the single final output buffer.
    let (f3, a3) = count_array_allocs(&prog, "chain_3d_for", 512);
    assert_eq!(
        f3 + a3,
        1,
        "chain_3d_for must allocate only the final output buffer, got frames={f3} allocs={a3}"
    );
    let (fm, am) = count_array_allocs(&prog, "chain_for_map_out", 512);
    assert_eq!(
        fm + am,
        1,
        "chain_for_map_out must allocate only the final output buffer, got frames={fm} allocs={am}"
    );

    assert_eq!(
        eval_stdout(cpu_src),
        "50.0\n768.0\n384.0\n7.0 7.0\n1024.0\n4.0 4.0\n"
    );

    // 2. GPU IR + SPIR-V + MSL verification: each single-consumer chain compiles
    //    to exactly 1 GPU kernel and 1 `<gpu_dispatch>` with zero intermediate
    //    buffers, and matches CPU under `with gpu.cpu()`.
    let gpu_src = r#"use std.console (Console, print)
use std.gpu

fn add_five(x: f32) -> f32 { x + 5.0 }

fn gpu_squares_plus_five(xs: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  ys = for i { xs[i] * xs[i] }
  zs = for i { ys[i] + 5.0 }
  sum(zs)
}

fn gpu_3d_chain(t: [2, 2, 2]f32) -> [2, 2, 2]f32 <Gpu> {
  with device(gpu)
  a = for r, c, ch { t[r, c, ch] + 1.0 }
  b = for r, c, ch { a[r, c, ch] * 3.0 }
  for r, c, ch { b[r, c, ch] - 2.0 }
}

fn gpu_map_chain(xs: [4]f32, scale: f32) -> f32 <Gpu> {
  with device(gpu)
  a = map({ x -> x * scale }, xs)
  b = for i { a[i] + 1.0 }
  c = map(add_five, b)
  sum(c)
}

fn main() <Console, Alloc> {
  xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  t: [2, 2, 2]f32 = for r, c, ch { 2.0 }
  with gpu.cpu()
  r1 = gpu_squares_plus_five(xs)
  r2 = gpu_3d_chain(t)
  r3 = gpu_map_chain(xs, 2.0)
  print("{r1}")
  print("{r2[0, 0, 0]} {r2[1, 1, 1]}")
  print("{r3}")
}
"#;

    let gpu_prog = lowered(gpu_src);
    assert_eq!(count_gpu_dispatches(&gpu_prog, "gpu_squares_plus_five"), 1);
    assert_eq!(count_gpu_dispatches(&gpu_prog, "gpu_3d_chain"), 1);
    assert_eq!(count_gpu_dispatches(&gpu_prog, "gpu_map_chain"), 1);

    let spirv_kernels =
        emit_gpu_kernels(gpu_src.as_bytes()).expect("emit SPIR-V for fused GPU chains");
    let msl_kernels =
        emit_gpu_msl_kernels(gpu_src.as_bytes()).expect("emit MSL for fused GPU chains");
    assert_eq!(
        spirv_kernels.len(),
        3,
        "expected exactly 3 fused SPIR-V kernels (one per chain), got {}",
        spirv_kernels.len()
    );
    assert_eq!(
        msl_kernels.len(),
        3,
        "expected exactly 3 fused MSL kernels (one per chain), got {}",
        msl_kernels.len()
    );
    for k in &spirv_kernels {
        assert!(
            k.words.len() >= 5 && k.words[0] == 0x0723_0203,
            "invalid SPIR-V header for {}",
            k.spec.name
        );
    }
    for k in &msl_kernels {
        assert!(
            k.source.contains("kernel void"),
            "invalid MSL kernel for {}: {}",
            k.spec.name,
            k.source
        );
    }

    assert_eq!(eval_stdout(gpu_src), "50.0\n7.0 7.0\n44.0\n");
}

fn multi_consumer_and_repeated_read_arrays_materialize_buffers() {
    let src = r#"use std.console (Console, print)
use std.gpu

fn relu(x: f32) -> f32 {
  if x > 0.0 { x } else { 0.0 }
}

fn apply_layer[i: Nat, o: Nat](w: [o, i]f32, x: [i]f32) -> [o]f32 {
  for r { sum(for c { w[r, c] * x[c] }) }
}

fn mlp_forward(w1: [4, 4]f32, w2: [2, 4]f32, x: [4]f32) -> [2]f32 {
  hidden = map(relu, apply_layer(w1, x))
  apply_layer(w2, hidden)
}

fn multi_consumer_diamond(xs: [128]f32) -> f32 {
  a = for i { xs[i] * 2.0 }
  p = for i { a[i] + 1.0 }
  q = for i { a[i] + 3.0 }
  sum(for i { p[i] + q[i] })
}

fn repeated_read_contraction(w: [4, 128]f32, xs: [128]f32) -> [4]f32 {
  hidden = for i { xs[i] + 1.0 }
  for r { sum(for c { w[r, c] * hidden[c] }) }
}

fn transpose_read(m: [8, 8]f32) -> [8, 8]f32 {
  a = for i, j { m[i, j] + 1.0 }
  for i, j { a[j, i] * 2.0 }
}

fn mutation_barriers(xs: [4]f32) -> (f32, f32) {
  mut k: f32 = 2.0
  a = for i { xs[i] * k }
  k = 10.0
  r1 = sum(for i { a[i] + k })

  mut scale: f32 = 2.0
  b = map({ x -> x * scale }, xs)
  scale = 10.0
  r2 = sum(b)
  (r1, r2)
}

fn mutate_in_arith_if_inline(xs: [4]f32) -> f32 {
  mut k: f32 = 2.0
  ys = for i { xs[i] * k }
  one: f32 = 1.0
  zero: f32 = 0.0
  (if true {
    k = 10.0
    one
  } else {
    zero
  }) + sum(ys)
}

fn mutate_in_arith_destructure(xs: [4]f32) -> f32 {
  mut k: f32 = 2.0
  ys = for i { xs[i] * k }
  one: f32 = 1.0
  zero: f32 = 0.0
  ten: f32 = 10.0
  (if true {
    (k, _) = (ten, zero)
    one
  } else {
    zero
  }) + sum(ys)
}

fn mutate_in_arith_loop(xs: [4]f32) -> f32 {
  mut k: f32 = 2.0
  ys = for i { xs[i] * k }
  one: f32 = 1.0
  zero: f32 = 0.0
  (if true {
    loop _ in 0..1 {
      k = 10.0
    }
    one
  } else {
    zero
  }) + sum(ys)
}

fn gpu_diamond(xs: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  a = for i { xs[i] * 2.0 }
  p = for i { a[i] + 1.0 }
  q = for i { a[i] + 3.0 }
  sum(for i { p[i] + q[i] })
}

fn main() <Console, Alloc> {
  w1: [4, 4]f32 = for r, c { if r == c { 1.0 } else { 0.0 } }
  w2: [2, 4]f32 = for r, c { 1.0 }
  x4: [4]f32 = [-2.0, 3.0, -1.0, 4.0]
  x_pos: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  out_mlp = mlp_forward(w1, w2, x4)

  x128: [128]f32 = for i { 1.0 }
  w4: [4, 128]f32 = for r, c { 1.0 }
  m8: [8, 8]f32 = for i, j { float(i) }
  c4 = repeated_read_contraction(w4, x128)
  t8 = transpose_read(m8)
  (mb1, mb2) = mutation_barriers(x4)
  mi1 = mutate_in_arith_if_inline(x_pos)
  mi2 = mutate_in_arith_destructure(x_pos)
  mi3 = mutate_in_arith_loop(x_pos)

  with gpu.cpu()
  gd = gpu_diamond(x4)

  print("{out_mlp[0]} {out_mlp[1]}")
  print("{multi_consumer_diamond(x128)}")
  print("{c4[0]} {c4[3]}")
  print("{t8[0, 3]} {t8[3, 0]}")
  print("{mb1} {mb2}")
  print("{mi1} {mi2} {mi3}")
  print("{gd}")
}
"#;

    let prog = lowered(src);
    // `a` in `multi_consumer_diamond` is used by both `p` and `q`, so `a` MUST
    // materialize (1 buffer), while `p` and `q` still fuse into the final `sum`.
    let (fd, ad) = count_array_allocs(&prog, "multi_consumer_diamond", 512);
    assert_eq!(
        fd + ad,
        1,
        "multi_consumer_diamond must materialize only `a`, got frames={fd} allocs={ad}"
    );
    // `hidden` in `repeated_read_contraction` is read across all 4 rows, so it
    // MUST materialize (at least 1 buffer for `hidden` >= 512 bytes).
    let (fc, ac) = count_array_allocs(&prog, "repeated_read_contraction", 512);
    assert!(
        fc + ac >= 1,
        "repeated_read_contraction must materialize `hidden`, got frames={fc} allocs={ac}"
    );
    // `transpose_read` must materialize both `a` and the output (2 buffers of 256 bytes).
    let (ft, at) = count_array_allocs(&prog, "transpose_read", 256);
    assert_eq!(
        ft + at,
        2,
        "transpose_read must materialize intermediate `a` and output, got frames={ft} allocs={at}"
    );
    // On GPU, `gpu_diamond` must materialize `a` (1 dispatch for `a` + 1 fused
    // dispatch for `p`, `q`, and `sum` = 2 dispatches).
    assert_eq!(
        count_gpu_dispatches(&prog, "gpu_diamond"),
        2,
        "gpu_diamond must materialize `a` and fuse `p`/`q`/`sum`"
    );

    // Check exact numerical outputs:
    // mlp: relu([-2, 3, -1, 4]) = [0, 3, 0, 4], sum = 7.0
    // multi_consumer_diamond: 128 * ((2+1) + (2+3)) = 128 * 8 = 1024.0
    // repeated_read_contraction: 128 * 2.0 = 256.0
    // transpose_read: t8[0, 3] = (m8[3, 0] + 1) * 2 = (3 + 1) * 2 = 8.0; t8[3, 0] = (0 + 1) * 2 = 2.0
    // mutation_barriers: x4 sum = 4.0; r1 = sum(x4*2 + 10) = 8 + 40 = 48.0; r2 = sum(x4*2) = 8.0
    // mutate_in_arith_*: 1.0 + sum([1, 2, 3, 4] * 2.0) = 21.0 (not 101.0)
    // gpu_diamond: sum((2x+1)+(2x+3)) = sum(4x+4) = 4*4 + 16 = 32.0
    assert_eq!(
        eval_stdout(src),
        "7.0 7.0\n1024.0\n256.0 256.0\n8.0 2.0\n48.0 8.0\n21.0 21.0 21.0\n32.0\n"
    );
}

#[derive(Clone, Debug)]
enum Step {
    ForAdd(f32),
    ForMul(f32),
    ForSquareAdd(f32),
    MapNamed,
    MapLambda(f32),
}

#[derive(Clone, Debug)]
enum Consumer {
    ForOut(f32),
    MapOut,
    Sum,
    Mean,
}

fn fmt_f32(x: f32) -> String {
    let s = format!("{x}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

fn fused_chains_match_unfused_reference_property() {
    generate::check(
        0x1829_f05e,
        6,
        |g: &mut Gen| {
            let rank = 1 + g.below(3); // 1, 2, or 3
            let dims: Vec<usize> = match rank {
                1 => vec![2 + g.below(4)],
                2 => vec![2 + g.below(2), 2 + g.below(3)],
                _ => vec![2, 2, 2],
            };
            let total: usize = dims.iter().product();
            let mut input = Vec::with_capacity(total);
            for _ in 0..total {
                input.push((g.below(9) as i32 - 4) as f32 * 0.5);
            }
            let num_steps = 1 + g.below(2); // 1 or 2 intermediate producers
            let mut steps = Vec::with_capacity(num_steps);
            for _ in 0..num_steps {
                let c = *g.pick(&[-2.0f32, -0.5, 0.5, 1.5, 2.0]);
                let step = match g.below(5) {
                    0 => Step::ForAdd(c),
                    1 => Step::ForMul(c),
                    2 => Step::ForSquareAdd(c),
                    3 => Step::MapNamed,
                    _ => Step::MapLambda(c),
                };
                steps.push(step);
            }
            let c_end = *g.pick(&[-1.0f32, 0.5, 2.0]);
            let consumer = match g.below(4) {
                0 => Consumer::ForOut(c_end),
                1 => Consumer::MapOut,
                2 => Consumer::Sum,
                _ => Consumer::Mean,
            };
            (dims, input, steps, consumer)
        },
        |(dims, input, steps, consumer)| {
            // Compute exact unfused reference in Rust (f32 arithmetic in order).
            let mut vals: Vec<f32> = input.clone();
            for step in steps {
                vals = vals
                    .iter()
                    .map(|&v| match step {
                        Step::ForAdd(c) => v + c,
                        Step::ForMul(c) => v * c,
                        Step::ForSquareAdd(c) => v * v + c,
                        Step::MapNamed => v * 0.5 + 1.0,
                        Step::MapLambda(c) => v + c,
                    })
                    .collect();
            }
            let expected_scalar: f32 = match consumer {
                Consumer::ForOut(c) => vals.iter().map(|&v| v + c).sum(),
                Consumer::MapOut => vals.iter().map(|&v| v * 0.5 + 1.0).sum(),
                Consumer::Sum => vals.iter().copied().sum(),
                Consumer::Mean => vals.iter().copied().sum::<f32>() / (vals.len() as f32),
            };

            let shape_ty = dims
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let idx_names = match dims.len() {
                1 => "i",
                2 => "i, j",
                _ => "i, j, k",
            };
            let flat_idx = match dims.len() {
                1 => "i".to_string(),
                2 => format!("i * {} + j", dims[1]),
                _ => format!("(i * {} + j) * {} + k", dims[1], dims[2]),
            };

            let mut chain_lines = String::new();
            let mut prev = "xs".to_string();
            for (s_idx, step) in steps.iter().enumerate() {
                let name = format!("v{s_idx}");
                match step {
                    Step::ForAdd(c) => {
                        chain_lines.push_str(&format!(
                            "  {name} = for {idx_names} {{ {prev}[{idx_names}] + {} }}\n",
                            fmt_f32(*c)
                        ));
                    }
                    Step::ForMul(c) => {
                        chain_lines.push_str(&format!(
                            "  {name} = for {idx_names} {{ {prev}[{idx_names}] * {} }}\n",
                            fmt_f32(*c)
                        ));
                    }
                    Step::ForSquareAdd(c) => {
                        chain_lines.push_str(&format!(
                            "  {name} = for {idx_names} {{ {prev}[{idx_names}] * {prev}[{idx_names}] + {} }}\n",
                            fmt_f32(*c)
                        ));
                    }
                    Step::MapNamed => {
                        chain_lines.push_str(&format!("  {name} = map(half_plus_one, {prev})\n"));
                    }
                    Step::MapLambda(c) => {
                        chain_lines.push_str(&format!(
                            "  {name} = map({{ x -> x + {} }}, {prev})\n",
                            fmt_f32(*c)
                        ));
                    }
                }
                prev = name;
            }

            let (ret_ty, tail_expr, is_array_out) = match consumer {
                Consumer::ForOut(c) => (
                    format!("[{shape_ty}]f32"),
                    format!("  for {idx_names} {{ {prev}[{idx_names}] + {} }}\n", fmt_f32(*c)),
                    true,
                ),
                Consumer::MapOut => (
                    format!("[{shape_ty}]f32"),
                    format!("  map(half_plus_one, {prev})\n"),
                    true,
                ),
                Consumer::Sum => ("f32".to_string(), format!("  sum({prev})\n"), false),
                Consumer::Mean => ("f32".to_string(), format!("  mean({prev})\n"), false),
            };

            let total = input.len();
            let in_lits: Vec<String> = input.iter().map(|&v| fmt_f32(v)).collect();
            let read_out = if is_array_out {
                "sum(out_cpu)\n  out_g_sum = sum(out_gpu)".to_string()
            } else {
                "out_cpu\n  out_g_sum = out_gpu".to_string()
            };

            let source = format!(
                "use std.console (Console, print)\n\
                 use std.gpu\n\
                 \n\
                 fn half_plus_one(x: f32) -> f32 {{ x * 0.5 + 1.0 }}\n\
                 \n\
                 fn run_cpu(xs: [{shape_ty}]f32) -> {ret_ty} {{\n\
                 {chain_lines}\
                 {tail_expr}\
                 }}\n\
                 \n\
                 fn run_gpu(xs: [{shape_ty}]f32) -> {ret_ty} <Gpu> {{\n\
                   with device(gpu)\n\
                 {chain_lines}\
                 {tail_expr}\
                 }}\n\
                 \n\
                 fn main() <Console, Alloc> {{\n\
                   flat: [{total}]f32 = [{in_str}]\n\
                   xs: [{shape_ty}]f32 = for {idx_names} {{ flat[{flat_idx}] }}\n\
                   out_cpu = run_cpu(xs)\n\
                   with gpu.cpu()\n\
                   out_gpu = run_gpu(xs)\n\
                   out_c_sum = {read_out}\n\
                   print(\"{{out_c_sum}} {{out_g_sum}}\")\n\
                 }}\n",
                in_str = in_lits.join(", "),
            );

            let prog = lowered(&source);
            let min_bytes = (total as u64) * 4;
            let (frames, allocs) = count_array_allocs(&prog, "run_cpu", min_bytes);
            let xs_spills = match &steps[0] {
                Step::MapNamed | Step::MapLambda(_) => 0,
                Step::ForAdd(_) | Step::ForMul(_) => 1,
                Step::ForSquareAdd(_) => 2,
            };
            let max_frames = xs_spills + usize::from(is_array_out);
            assert!(
                allocs == 0 && frames <= max_frames,
                "expected zero intermediate buffers in run_cpu (allocs=0, frames<={max_frames}), got frames={frames} allocs={allocs}\n{source}"
            );
            assert_eq!(
                count_gpu_dispatches(&prog, "run_gpu"),
                1,
                "expected 1 fused GPU dispatch in run_gpu\n{source}"
            );

            let spirv = emit_gpu_kernels(source.as_bytes())
                .unwrap_or_else(|e| panic!("SPIR-V failed: {e:?}\n{source}"));
            let msl = emit_gpu_msl_kernels(source.as_bytes())
                .unwrap_or_else(|e| panic!("MSL failed: {e:?}\n{source}"));
            assert_eq!(spirv.len(), 1, "expected 1 SPIR-V kernel\n{source}");
            assert_eq!(msl.len(), 1, "expected 1 MSL kernel\n{source}");

            let out = scalar::run(&prog);
            assert_eq!(out.status, 0, "evaluator failed\n{source}");
            let stdout = String::from_utf8(out.stdout).expect("utf8");
            let mut parts = stdout.split_whitespace();
            let got_cpu: f32 = parts.next().expect("cpu").parse().expect("f32");
            let got_gpu: f32 = parts.next().expect("gpu").parse().expect("f32");
            let tol = 1e-4_f32.max(expected_scalar.abs() * 1e-5);
            assert!(
                (got_cpu - expected_scalar).abs() <= tol,
                "CPU mismatch: got {got_cpu}, expected {expected_scalar}\n{source}"
            );
            assert!(
                (got_gpu - expected_scalar).abs() <= tol,
                "GPU mismatch: got {got_gpu}, expected {expected_scalar}\n{source}"
            );
        },
    );
}
