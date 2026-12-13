//! Large fixed-size tensor `for` comprehensions and `sum(for ...)` reductions
//! stay as tight loops on CPU targets (with SIMD SAXPY for 2D float GEMM)
//! instead of unrolling per-element loads, stores, and additions.

use std::path::PathBuf;

use smith::target::Target;
use smith::{compile, emit_gpu_kernels, lower, scalar};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "large_tensor_for_and_reductions_match_reference",
        large_tensor_for_and_reductions_match_reference,
    ),
    (
        "ml_benchmark_executables_stay_compact_without_unrolling",
        ml_benchmark_executables_stay_compact_without_unrolling,
    ),
    (
        "saxpy_vectorizer_rejects_shifted_overlap_recurrence",
        saxpy_vectorizer_rejects_shifted_overlap_recurrence,
    ),
    (
        "saxpy_vectorizer_preserves_ssa_dominance_for_invariant_header_params",
        saxpy_vectorizer_preserves_ssa_dominance_for_invariant_header_params,
    ),
    (
        "saxpy_vectorizer_preserves_ssa_dominance_for_header_const_limit",
        saxpy_vectorizer_preserves_ssa_dominance_for_header_const_limit,
    ),
    (
        "no_alloc_and_freestanding_arrays_emit_zero_system_allocate",
        no_alloc_and_freestanding_arrays_emit_zero_system_allocate,
    ),
    (
        "secret_arrays_and_secret_enum_arrays_never_heap_allocate",
        secret_arrays_and_secret_enum_arrays_never_heap_allocate,
    ),
    (
        "secret_edge_cases_enum_nested_and_top_level",
        secret_edge_cases_enum_nested_and_top_level,
    ),
    (
        "secret_equal_layout_enum_unboxes_and_reboxes",
        secret_equal_layout_enum_unboxes_and_reboxes,
    ),
    (
        "secret_nested_equal_layout_enum_unboxes_and_reboxes",
        secret_nested_equal_layout_enum_unboxes_and_reboxes,
    ),
    (
        "nested_boxed_array_widening_preserves_elements",
        nested_boxed_array_widening_preserves_elements,
    ),
    (
        "gpu_kernel_reduction_on_non_homed_boxed_array_field",
        gpu_kernel_reduction_on_non_homed_boxed_array_field,
    ),
    (
        "shadowed_sum_function_is_not_lowered_as_cpu_gemm",
        shadowed_sum_function_is_not_lowered_as_cpu_gemm,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "cpu_gemm_and_simd_saxpy_match_reference_in_every_executable",
        cpu_gemm_and_simd_saxpy_match_reference_in_every_executable,
    ),
    (
        "pc_settle_cpu_executable_matches_evaluator",
        pc_settle_cpu_executable_matches_evaluator,
    ),
];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("bootstrap parent is repo root")
        .to_path_buf()
}

/// Verifies large boxed 1D arrays, copy-on-write element assignment, `sum`/`mean`
/// reduction loops, and standard + transposed 2D GEMM contractions against exact
/// reference values.
fn large_tensor_for_and_reductions_match_reference() {
    let source = r#"use std.console (Console, print)

fn gemm(a: [5, 7]f32, b: [7, 11]f32) -> [5, 11]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_at(a: [7, 5]f32, b: [7, 11]f32) -> [5, 11]f32 {
  for i, j { sum(for k { a[k, i] * b[k, j] }) }
}

fn main() <Console, Alloc> {
  v: [40]f32 = for i { float(i) * 0.25 }
  mut w = v
  w[17] = 100.0
  print("{v[17]} {w[17]}")
  print("{sum(v)} {mean(v)}")
  print("{sum(for i { v[i] * 2.0 })}")

  a: [5, 7]f32 = for i, k { float(i * 3 + k + 1) * 0.5 }
  at: [7, 5]f32 = for k, i { float(i * 3 + k + 1) * 0.5 }
  b: [7, 11]f32 = for k, j { float(k * 2 + j + 1) * 0.25 }
  c1 = gemm(a, b)
  c2 = gemm_at(at, b)
  print("{c1[0, 0]} {c1[4, 10]} {c2[0, 0]} {c2[4, 10]}")
}
"#;
    let out = eval_stdout(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "unexpected output:\n{out}");

    // Copy-on-write: mutating w[17] must not modify v[17].
    assert_eq!(lines[0], "4.25 100.0");

    // sum(0..40) * 0.25 = 780 * 0.25 = 195.0, mean = 195.0 / 40 = 4.875.
    assert_eq!(lines[1], "195.0 4.875");
    assert_eq!(lines[2], "390.0");

    // Reference GEMM at (0, 0) and (4, 10).
    let ref_cell = |i: usize, j: usize| -> f32 {
        let mut acc = 0.0f32;
        for k in 0..7 {
            let av = ((i * 3 + k + 1) as f32) * 0.5;
            let bv = ((k * 2 + j + 1) as f32) * 0.25;
            acc += av * bv;
        }
        acc
    };
    let expected_00 = ref_cell(0, 0);
    let expected_410 = ref_cell(4, 10);
    let parts: Vec<f32> = lines[3]
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("f32"))
        .collect();
    assert_eq!(parts.len(), 4);
    assert!((parts[0] - expected_00).abs() < 1e-4, "{parts:?} vs {expected_00}");
    assert!((parts[1] - expected_410).abs() < 1e-4, "{parts:?} vs {expected_410}");
    assert!((parts[2] - expected_00).abs() < 1e-4, "{parts:?} vs {expected_00}");
    assert!((parts[3] - expected_410).abs() < 1e-4, "{parts:?} vs {expected_410}");
}

/// Ensures the ML benchmark programs stay compact on CPU (no multi-MB unrolling).
fn ml_benchmark_executables_stay_compact_without_unrolling() {
    let ml_dir = repo_root().join("measure/ml/smith");
    let target = runnable()[0];

    let gemm_f32 = std::fs::read(ml_dir.join("gemm_f32_cpu.smith")).expect("gemm_f32_cpu.smith");
    let gemm_f32_bin = compile(&gemm_f32, target).expect("compile gemm_f32_cpu");
    assert!(
        gemm_f32_bin.len() < 250 * 1024,
        "gemm_f32_cpu executable too large: {} bytes (limit 250 KB)",
        gemm_f32_bin.len()
    );

    let gemm_f16 = std::fs::read(ml_dir.join("gemm_f16_gpu.smith")).expect("gemm_f16_gpu.smith");
    let gemm_f16_bin = compile(&gemm_f16, target).expect("compile gemm_f16_gpu");
    assert!(
        gemm_f16_bin.len() < 350 * 1024,
        "gemm_f16_gpu executable too large: {} bytes (limit 350 KB)",
        gemm_f16_bin.len()
    );

    let pc_settle = std::fs::read(ml_dir.join("pc_settle_cpu.smith")).expect("pc_settle_cpu.smith");
    let pc_settle_bin = compile(&pc_settle, target).expect("compile pc_settle_cpu");
    assert!(
        pc_settle_bin.len() < 250 * 1024,
        "pc_settle_cpu executable too large: {} bytes (limit 250 KB)",
        pc_settle_bin.len()
    );
}

/// Exercises the 2x4-wide SIMD SAXPY vectorizer (aligned 16x16 and non-aligned
/// 7x13 with scalar tail, plus transposed A) on every runnable native target.
fn cpu_gemm_and_simd_saxpy_match_reference_in_every_executable() {
    let source = r#"use std.console (Console, print)

fn gemm16(a: [16, 16]f32, b: [16, 16]f32) -> [16, 16]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_odd(a: [7, 9]f32, b: [9, 13]f32) -> [7, 13]f32 {
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn main() <Console, Alloc> {
  a16: [16, 16]f32 = for i, k { float((i * 5 + k * 3) % 16) * 0.125 }
  b16: [16, 16]f32 = for k, j { float((k * 7 + j * 2) % 16) * 0.125 }
  c16 = gemm16(a16, b16)

  ao: [7, 9]f32 = for i, k { float(i + k + 1) * 0.25 }
  bo: [9, 13]f32 = for k, j { float(k * 2 + j + 1) * 0.25 }
  co = gemm_odd(ao, bo)

  s16 = sum(for i, j { c16[i, j] })
  so = sum(for i, j { co[i, j] })
  print("{s16} {so}")
}
"#;
    let expected = eval_stdout(source);
    let outcome = scalar::Outcome {
        stdout: expected.into_bytes(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}

/// Verifies a Predictive Coding settle_until + updates + sgd_step program with
/// boxed matrices matches the evaluator on every runnable native target.
fn pc_settle_cpu_executable_matches_evaluator() {
    let source = r#"use std.console (Console, print)
use std.nn.pc (PcNet, init_pc_net, init_state, settle_until, updates)
use std.optim (sgd_step)
use std.random (seeded)

fn main() <Console, Alloc> {
  model: PcNet[18, 18, 9] = init_pc_net(seeded(7))
  input: [18]f32 = for i { (float((i * 7 + 3) % 19) - 9.0) * 0.05 }
  target: [9]f32 = for i { (float((i * 5 + 1) % 13) - 6.0) * 0.05 }
  state = init_state(model, input)
  settled = settle_until(model, state, input, target, state_lr: 0.1, tol: 0.0001, max_steps: 2)
  g = updates(model, settled.state, input, target)
  next_model = sgd_step(model, g, 0.01)
  print("{settled.steps} {settled.energy} {next_model.w1[0, 0]}")
}
"#;
    let expected = eval_stdout(source);
    let outcome = scalar::Outcome {
        stdout: expected.into_bytes(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}

/// Regression test for Blocker 1: a shifted SAXPY recurrence
/// `a[j + 1] = a[j + 1] + alpha * a[j]` overlaps across consecutive iterations
/// and must NOT be vectorized by `try_vectorize_f32_saxpy`.
fn saxpy_vectorizer_rejects_shifted_overlap_recurrence() {
    use scalar::{
        Binary, Bits, Block, Compare, Constant, End, FloatBinary, FloatBits, Function, Instruction,
        Jump, Op, Place, Program, Type, Value,
    };

    let f32_ty = Type::Float(FloatBits::F32);
    let u64_ty = Type::Int(Bits::B64);
    let b8_ty = Type::Int(Bits::B8);
    let mut types = Vec::new();
    let mut fresh = |ty: Type| -> Value {
        let v = Value(types.len());
        types.push(ty);
        v
    };

    let arr = fresh(Type::Address);
    let one_f = fresh(f32_ty);
    let two_f = fresh(f32_ty);
    let zero = fresh(u64_ty);
    let four = fresh(u64_ty);
    let limit = fresh(u64_ty);
    let c_init = fresh(Type::Address);

    let mut entry_insts = vec![
        Instruction {
            results: vec![arr],
            op: Op::Frame { bytes: 17 * 4 },
            at: Place::NONE,
        },
        Instruction {
            results: vec![one_f],
            op: Op::Constant(Constant::Float(1.0f32.to_bits() as u64)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![two_f],
            op: Op::Constant(Constant::Float(2.0f32.to_bits() as u64)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![zero],
            op: Op::Constant(Constant::Int(0)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![four],
            op: Op::Constant(Constant::Int(4)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![limit],
            op: Op::Constant(Constant::Int(16)),
            at: Place::NONE,
        },
    ];
    for idx in 0..17u64 {
        let off = fresh(u64_ty);
        let p = fresh(Type::Address);
        entry_insts.push(Instruction {
            results: vec![off],
            op: Op::Constant(Constant::Int(idx * 4)),
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: vec![p],
            op: Op::Binary {
                op: Binary::Add,
                a: arr,
                b: off,
                secret: false,
            },
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: Vec::new(),
            op: Op::Store {
                ty: f32_ty,
                address: p,
                value: one_f,
            },
            at: Place::NONE,
        });
    }
    entry_insts.push(Instruction {
        results: vec![c_init],
        op: Op::Binary {
            op: Binary::Add,
            a: arr,
            b: four,
            secret: false,
        },
        at: Place::NONE,
    });

    // Loop header (block 1): params (j, b_ptr, c_ptr).
    let j = fresh(u64_ty);
    let b_ptr = fresh(Type::Address);
    let c_ptr = fresh(Type::Address);
    let bv = fresh(f32_ty);
    let cv = fresh(f32_ty);
    let prod = fresh(f32_ty);
    let sum = fresh(f32_ty);
    let one_u = fresh(u64_ty);
    let j_next = fresh(u64_ty);
    let b_next = fresh(Type::Address);
    let c_next = fresh(Type::Address);
    let cond = fresh(b8_ty);

    let loop_block = Block {
        params: vec![j, b_ptr, c_ptr],
        instructions: vec![
            Instruction {
                results: vec![bv],
                op: Op::Load {
                    ty: f32_ty,
                    address: b_ptr,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![cv],
                op: Op::Load {
                    ty: f32_ty,
                    address: c_ptr,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![prod],
                op: Op::FloatBinary {
                    op: FloatBinary::Mul,
                    a: two_f,
                    b: bv,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![sum],
                op: Op::FloatBinary {
                    op: FloatBinary::Add,
                    a: cv,
                    b: prod,
                },
                at: Place::NONE,
            },
            Instruction {
                results: Vec::new(),
                op: Op::Store {
                    ty: f32_ty,
                    address: c_ptr,
                    value: sum,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![one_u],
                op: Op::Constant(Constant::Int(1)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![j_next],
                op: Op::Binary {
                    op: Binary::Add,
                    a: j,
                    b: one_u,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![b_next],
                op: Op::Binary {
                    op: Binary::Add,
                    a: b_ptr,
                    b: four,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![c_next],
                op: Op::Binary {
                    op: Binary::Add,
                    a: c_ptr,
                    b: four,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![cond],
                op: Op::Compare {
                    op: Compare::LessU,
                    a: j_next,
                    b: limit,
                    secret: false,
                },
                at: Place::NONE,
            },
        ],
        end: End::Switch {
            on: cond,
            jumps: vec![
                Jump {
                    block: 2,
                    args: Vec::new(),
                },
                Jump {
                    block: 1,
                    args: vec![j_next, b_next, c_next],
                },
            ],
        },
    };

    // Exit block (block 2): return 0 iff a[16] == 2^17 - 1 == 131071.0.
    let off16 = fresh(u64_ty);
    let p16 = fresh(Type::Address);
    let v16 = fresh(f32_ty);
    let bits16 = fresh(Type::Int(Bits::B32));
    let expected_bits = fresh(Type::Int(Bits::B32));
    let ok = fresh(b8_ty);
    let z8 = fresh(b8_ty);
    let one8 = fresh(b8_ty);
    let status = fresh(b8_ty);

    let exit_block = Block {
        params: Vec::new(),
        instructions: vec![
            Instruction {
                results: vec![off16],
                op: Op::Constant(Constant::Int(16 * 4)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![p16],
                op: Op::Binary {
                    op: Binary::Add,
                    a: arr,
                    b: off16,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![v16],
                op: Op::Load {
                    ty: f32_ty,
                    address: p16,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![bits16],
                op: Op::FloatBits(v16),
                at: Place::NONE,
            },
            Instruction {
                results: vec![expected_bits],
                op: Op::Constant(Constant::Int(131071.0f32.to_bits() as u64)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![ok],
                op: Op::Compare {
                    op: Compare::Equal,
                    a: bits16,
                    b: expected_bits,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![z8],
                op: Op::Constant(Constant::Int(0)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![one8],
                op: Op::Constant(Constant::Int(1)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![status],
                op: Op::Choose {
                    on: ok,
                    then: z8,
                    otherwise: one8,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: Vec::new(),
                op: Op::System {
                    call: scalar::System::Exit,
                    args: vec![status],
                },
                at: Place::NONE,
            },
        ],
        end: End::Return(Vec::new()),
    };

    let entry_block = Block {
        params: Vec::new(),
        instructions: entry_insts,
        end: End::Jump(Jump {
            block: 1,
            args: vec![zero, arr, c_init],
        }),
    };

    let func = Function {
        name: "shifted_recurrence".to_string(),
        types,
        results: Vec::new(),
        cold: false,
        blocks: vec![entry_block, loop_block, exit_block],
    };
    let prog = Program {
        data: Vec::new(),
        functions: vec![func],
        main: 0,
    };
    scalar::check(&prog).expect("input IR well-formed");

    let unrolled = scalar::unroll_program(&prog);
    scalar::check(&unrolled).expect("unrolled IR well-formed");
    assert!(
        !unrolled.functions[0]
            .types
            .iter()
            .any(|t| matches!(t, Type::Vector(_))),
        "shifted recurrence must not be SIMD-vectorized"
    );
    let out = scalar::run(&unrolled);
    assert_eq!(out.status, 0, "shifted recurrence produced wrong result");
}

/// Regression test for Blocker 2: when `alpha`, `limit`, or `b_base` are
/// loop-invariant parameters of `header` (passed unchanged on the backedge),
/// `try_vectorize_f32_saxpy` must remap them to `pre_params` so the output IR
/// satisfies SSA dominance (`scalar::check`).
fn saxpy_vectorizer_preserves_ssa_dominance_for_invariant_header_params() {
    use scalar::{
        Binary, Bits, Block, Compare, Constant, End, FloatBinary, FloatBits, Function, Instruction,
        Jump, Op, Place, Program, Type, Value,
    };

    let f32_ty = Type::Float(FloatBits::F32);
    let u64_ty = Type::Int(Bits::B64);
    let b8_ty = Type::Int(Bits::B8);
    let mut types = Vec::new();
    let mut fresh = |ty: Type| -> Value {
        let v = Value(types.len());
        types.push(ty);
        v
    };

    let c_arr = fresh(Type::Address);
    let b_arr = fresh(Type::Address);
    let one_f = fresh(f32_ty);
    let alpha_init = fresh(f32_ty);
    let zero = fresh(u64_ty);
    let limit_init = fresh(u64_ty);

    let mut entry_insts = vec![
        Instruction {
            results: vec![c_arr],
            op: Op::Frame { bytes: 16 * 4 },
            at: Place::NONE,
        },
        Instruction {
            results: vec![b_arr],
            op: Op::Frame { bytes: 16 * 4 },
            at: Place::NONE,
        },
        Instruction {
            results: vec![one_f],
            op: Op::Constant(Constant::Float(1.0f32.to_bits() as u64)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![alpha_init],
            op: Op::Constant(Constant::Float(3.0f32.to_bits() as u64)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![zero],
            op: Op::Constant(Constant::Int(0)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![limit_init],
            op: Op::Constant(Constant::Int(16)),
            at: Place::NONE,
        },
    ];
    for idx in 0..16u64 {
        let off = fresh(u64_ty);
        let cp = fresh(Type::Address);
        let bp = fresh(Type::Address);
        entry_insts.push(Instruction {
            results: vec![off],
            op: Op::Constant(Constant::Int(idx * 4)),
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: vec![cp],
            op: Op::Binary {
                op: Binary::Add,
                a: c_arr,
                b: off,
                secret: false,
            },
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: vec![bp],
            op: Op::Binary {
                op: Binary::Add,
                a: b_arr,
                b: off,
                secret: false,
            },
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: Vec::new(),
            op: Op::Store {
                ty: f32_ty,
                address: cp,
                value: one_f,
            },
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: Vec::new(),
            op: Op::Store {
                ty: f32_ty,
                address: bp,
                value: one_f,
            },
            at: Place::NONE,
        });
    }

    let j = fresh(u64_ty);
    let alpha_p = fresh(f32_ty);
    let limit_p = fresh(u64_ty);
    let b_base_p = fresh(Type::Address);
    let two_u = fresh(u64_ty);
    let byte_off = fresh(u64_ty);
    let c_addr = fresh(Type::Address);
    let b_addr = fresh(Type::Address);
    let cv = fresh(f32_ty);
    let bv = fresh(f32_ty);
    let prod = fresh(f32_ty);
    let sum = fresh(f32_ty);
    let one_u = fresh(u64_ty);
    let j_next = fresh(u64_ty);
    let cond = fresh(b8_ty);

    let loop_block = Block {
        params: vec![j, alpha_p, limit_p, b_base_p],
        instructions: vec![
            Instruction {
                results: vec![two_u],
                op: Op::Constant(Constant::Int(2)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![byte_off],
                op: Op::Binary {
                    op: Binary::ShiftLeft,
                    a: j,
                    b: two_u,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![c_addr],
                op: Op::Binary {
                    op: Binary::Add,
                    a: c_arr,
                    b: byte_off,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![b_addr],
                op: Op::Binary {
                    op: Binary::Add,
                    a: b_base_p,
                    b: byte_off,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![cv],
                op: Op::Load {
                    ty: f32_ty,
                    address: c_addr,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![bv],
                op: Op::Load {
                    ty: f32_ty,
                    address: b_addr,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![prod],
                op: Op::FloatBinary {
                    op: FloatBinary::Mul,
                    a: alpha_p,
                    b: bv,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![sum],
                op: Op::FloatBinary {
                    op: FloatBinary::Add,
                    a: cv,
                    b: prod,
                },
                at: Place::NONE,
            },
            Instruction {
                results: Vec::new(),
                op: Op::Store {
                    ty: f32_ty,
                    address: c_addr,
                    value: sum,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![one_u],
                op: Op::Constant(Constant::Int(1)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![j_next],
                op: Op::Binary {
                    op: Binary::Add,
                    a: j,
                    b: one_u,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![cond],
                op: Op::Compare {
                    op: Compare::LessU,
                    a: j_next,
                    b: limit_p,
                    secret: false,
                },
                at: Place::NONE,
            },
        ],
        end: End::Switch {
            on: cond,
            jumps: vec![
                Jump {
                    block: 2,
                    args: Vec::new(),
                },
                Jump {
                    block: 1,
                    args: vec![j_next, alpha_p, limit_p, b_base_p],
                },
            ],
        },
    };

    // Exit block: check c[15] == 1.0 + 3.0 * 1.0 == 4.0.
    let off15 = fresh(u64_ty);
    let p15 = fresh(Type::Address);
    let v15 = fresh(f32_ty);
    let bits15 = fresh(Type::Int(Bits::B32));
    let expected_bits = fresh(Type::Int(Bits::B32));
    let ok = fresh(b8_ty);
    let z8 = fresh(b8_ty);
    let one8 = fresh(b8_ty);
    let status = fresh(b8_ty);

    let exit_block = Block {
        params: Vec::new(),
        instructions: vec![
            Instruction {
                results: vec![off15],
                op: Op::Constant(Constant::Int(15 * 4)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![p15],
                op: Op::Binary {
                    op: Binary::Add,
                    a: c_arr,
                    b: off15,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![v15],
                op: Op::Load {
                    ty: f32_ty,
                    address: p15,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![bits15],
                op: Op::FloatBits(v15),
                at: Place::NONE,
            },
            Instruction {
                results: vec![expected_bits],
                op: Op::Constant(Constant::Int(4.0f32.to_bits() as u64)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![ok],
                op: Op::Compare {
                    op: Compare::Equal,
                    a: bits15,
                    b: expected_bits,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![z8],
                op: Op::Constant(Constant::Int(0)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![one8],
                op: Op::Constant(Constant::Int(1)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![status],
                op: Op::Choose {
                    on: ok,
                    then: z8,
                    otherwise: one8,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: Vec::new(),
                op: Op::System {
                    call: scalar::System::Exit,
                    args: vec![status],
                },
                at: Place::NONE,
            },
        ],
        end: End::Return(Vec::new()),
    };

    let entry_block = Block {
        params: Vec::new(),
        instructions: entry_insts,
        end: End::Jump(Jump {
            block: 1,
            args: vec![zero, alpha_init, limit_init, b_arr],
        }),
    };

    let func = Function {
        name: "invariant_header_params".to_string(),
        types,
        results: Vec::new(),
        cold: false,
        blocks: vec![entry_block, loop_block, exit_block],
    };
    let prog = Program {
        data: Vec::new(),
        functions: vec![func],
        main: 0,
    };
    scalar::check(&prog).expect("input IR well-formed");

    let unrolled = scalar::unroll_program(&prog);
    scalar::check(&unrolled).expect("vectorized IR must satisfy SSA dominance");
    assert!(
        unrolled.functions[0]
            .types
            .iter()
            .any(|t| matches!(t, Type::Vector(_))),
        "disjoint SAXPY with invariant header params should vectorize"
    );
    let out = scalar::run(&unrolled);
    assert_eq!(out.status, 0, "vectorized SAXPY produced wrong result");
}

/// Regression test for Blocker 3: no-`<Alloc>` functions and freestanding
/// programs with large `[256]u8` and `[32]f32` arrays must never emit
/// `System::Allocate`.
fn no_alloc_and_freestanding_arrays_emit_zero_system_allocate() {
    let source = r#"use std.console (Console, print)

fn make_bytes() -> [256]u8 {
  for i { i % 256 }
}

fn make_floats() -> [32]f32 {
  for i { float(i) * 0.5 }
}

fn check_arrays() -> bool {
  bs = make_bytes()
  fs = make_floats()
  total = sum(fs)
  bs[200] == 200 and total == 248.0
}

fn main() <Console> {
  if check_arrays() {
    print("ok")
  } else {
    print("bad")
  }
}
"#;
    let program = lower(source.as_bytes()).expect("no-Alloc program lowers");
    assert!(
        !program.allocates(),
        "no-Alloc program with [256]u8 and [32]f32 must not allocate"
    );
    for f in &program.functions {
        for b in &f.blocks {
            for i in &b.instructions {
                assert!(
                    !matches!(
                        i.op,
                        scalar::Op::System {
                            call: scalar::System::Allocate,
                            ..
                        }
                    ),
                    "unexpected System::Allocate in {}",
                    f.name
                );
            }
        }
    }
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "no-Alloc program returned wrong status");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "ok\n");

    let bare_metal_source = r#"fn make_bytes() -> [256]u8 {
  for i { i % 256 }
}

fn make_floats() -> [32]f32 {
  for i { float(i) * 0.5 }
}

fn main() {
  bs = make_bytes()
  fs = make_floats()
  _ = bs[200]
  _ = sum(fs)
}
"#;
    let bare_prog = lower(bare_metal_source.as_bytes()).expect("bare-metal program lowers");
    assert!(
        !bare_prog.allocates(),
        "bare-metal program with [256]u8 and [32]f32 must not allocate"
    );
    let freestanding: Vec<Target> = Target::ALL
        .iter()
        .copied()
        .filter(|t| t.is_freestanding())
        .collect();
    assert!(!freestanding.is_empty(), "expected a freestanding target");
    for target in freestanding {
        let elf = compile(bare_metal_source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("freestanding {} compile failed: {e:?}", target.name()));
        assert!(elf.starts_with(b"\x7fELF"), "expected ELF header");
    }
}

/// Regression test for Blocker 4: `Secret[[200]Byte]`, `Secret[[32]f32]`, and
/// `[200]Option[Secret[Byte]]` must never heap-allocate their secret data.
fn secret_arrays_and_secret_enum_arrays_never_heap_allocate() {
    let source = r#"use std.console (Console, print)
use std.secret (Secret, reveal, secret, select)

fn touch_secret_bytes(a: Secret[[200]Byte], b: Secret[[200]Byte], pick: Secret[bool]) -> Secret[Byte] {
  mut chosen = select(pick, a, b)
  chosen[199] = secret(42)
  chosen[199]
}

fn touch_secret_floats(a: Secret[[32]f32]) -> Secret[f32] {
  a[31]
}

fn touch_secret_enum_array() -> Byte {
  arr: [200]Option[Secret[Byte]] = for i {
    if i == 150 {
      .some(secret(77))
    } else {
      .none
    }
  }
  match arr[150] {
    .some(v) { reveal(v) }
    .none { 0 }
  }
}

fn main() <Console, Alloc> {
  raw_a: [200]Byte = for i { i % 200 }
  raw_b: [200]Byte = for i { (i + 1) % 200 }
  sa: Secret[[200]Byte] = secret(raw_a)
  sb: Secret[[200]Byte] = secret(raw_b)
  r1 = reveal(touch_secret_bytes(sa, sb, secret(true)))

  raw_f: [32]f32 = for i { float(i) * 0.5 }
  sf: Secret[[32]f32] = secret(raw_f)
  r2 = reveal(touch_secret_floats(sf))

  r3 = touch_secret_enum_array()
  print("{r1} {r2} {r3}")
}
"#;
    let program = lower(source.as_bytes()).expect("secret arrays program lowers");
    scalar::check(&program).expect("secret arrays IR well-formed");
    for name in [
        "touch_secret_bytes",
        "touch_secret_floats",
        "touch_secret_enum_array",
    ] {
        let f = program
            .functions
            .iter()
            .find(|f| f.name.ends_with(name))
            .unwrap_or_else(|| panic!("missing function {name}"));
        assert!(
            !scalar::handler::takes_room(&program, f),
            "secret function {name} must not allocate on the heap"
        );
    }
    let out = scalar::run(&program);
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "42 15.5 77\n");
}

/// Regression test for Blocker 5: widening nested boxed arrays
/// (`[130][130]u8` -> `[130][130]u32`) must widen inner elements instead of
/// treating `[Type::Address] == [Type::Address]` as identical.
fn nested_boxed_array_widening_preserves_elements() {
    let source = r#"use std.console (Console, print)

trait ToU32[T] {
  fn to_u32(x: T) -> u32
}

impl ToU32[u32] {
  fn to_u32(x: u32) -> u32 { x }
}

fn sum_corners[T: ToU32](grid: [130][130]T) -> u64 {
  a: u64 = to_u32(grid[0][0])
  b: u64 = to_u32(grid[0][129])
  c: u64 = to_u32(grid[129][0])
  d: u64 = to_u32(grid[129][129])
  a + b + c + d
}

fn main() <Console, Alloc> {
  small: [130][130]u8 = for i {
    for j { (i + j) % 200 }
  }
  print("{sum_corners(small)}")
}
"#;
    let out = eval_stdout(source);
    // (0+0)%200 + (0+129)%200 + (129+0)%200 + (129+129)%200 = 0 + 129 + 129 + 58 = 316.
    assert_eq!(out, "316\n");
}

/// Regression test for Blocker 6: `sum(s.arr)` and `mean(s.arr)` on a
/// non-homed boxed array field inside a GPU device scope must not fall through
/// to scalar-folding `Type::Address` as a float.
fn gpu_kernel_reduction_on_non_homed_boxed_array_field() {
    let source = r#"use std.console (Console, print)
use std.gpu

struct Holder {
  arr: [32]f32
}

fn compute(h: Holder) -> [4]f32 <Gpu> {
  with device(gpu)
  for k { sum(h.arr) + mean(h.arr) + float(k) }
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  h = Holder(arr: for i { float(i) })
  res = compute(h)
  print("{res[0]} {res[3]}")
}
"#;
    let _kernels = emit_gpu_kernels(source.as_bytes()).expect("GPU kernels emit cleanly");
    let program = lower(source.as_bytes()).expect("program lowers cleanly");
    scalar::check(&program).expect("IR well-formed");
    let out = scalar::run(&program);
    assert_eq!(out.status, 0);
    // sum(0..32) = 496.0, mean(0..32) = 15.5, sum + mean = 511.5.
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "511.5 514.5\n");
}

/// Regression test for Polish 1: a user-defined function named `sum` must not
/// be hijacked by `try_lower_cpu_gemm`.
fn shadowed_sum_function_is_not_lowered_as_cpu_gemm() {
    let source = r#"use std.console (Console, print)

fn sum(xs: [4]f32) -> f32 {
  999.0 + xs[0]
}

fn main() <Console, Alloc> {
  a: [5, 4]f32 = for i, k { float(i + k + 1) }
  b: [4, 5]f32 = for k, j { float(k + j + 1) }
  c: [5, 5]f32 = for i, j { sum(for k { a[i, k] * b[k, j] }) }
  print("{c[0, 0]}")
}
"#;
    // a[0, 0] * b[0, 0] = 1.0 * 1.0 = 1.0; user sum returns 999.0 + 1.0 = 1000.0.
    let out = eval_stdout(source);
    assert_eq!(out, "1000.0\n");
}

/// Regression test: when `limit` in a vectorizable SAXPY loop is an
/// `Op::Constant(Constant::Int(n))` defined inside `header`, the vectorizer
/// must materialize it in `preheader` so `scalar::check` SSA dominance holds.
fn saxpy_vectorizer_preserves_ssa_dominance_for_header_const_limit() {
    use scalar::{
        Binary, Bits, Block, Compare, Constant, End, FloatBinary, FloatBits, Function, Instruction,
        Jump, Op, Place, Program, Type, Value,
    };

    let f32_ty = Type::Float(FloatBits::F32);
    let u64_ty = Type::Int(Bits::B64);
    let b8_ty = Type::Int(Bits::B8);
    let mut types = Vec::new();
    let mut fresh = |ty: Type| -> Value {
        let v = Value(types.len());
        types.push(ty);
        v
    };

    // Entry: allocate two disjoint 16-element f32 arrays, initialize to 1.0.
    let n_bytes = fresh(u64_ty);
    let c_arr = fresh(Type::Address);
    let b_arr = fresh(Type::Address);
    let one_f = fresh(f32_ty);
    let alpha = fresh(f32_ty);
    let zero = fresh(u64_ty);

    let mut entry_insts = vec![
        Instruction {
            results: vec![n_bytes],
            op: Op::Constant(Constant::Int(16 * 4)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![c_arr],
            op: Op::Frame { bytes: 16 * 4 },
            at: Place::NONE,
        },
        Instruction {
            results: vec![b_arr],
            op: Op::Frame { bytes: 16 * 4 },
            at: Place::NONE,
        },
        Instruction {
            results: vec![one_f],
            op: Op::Constant(Constant::Float(1.0f32.to_bits() as u64)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![alpha],
            op: Op::Constant(Constant::Float(2.0f32.to_bits() as u64)),
            at: Place::NONE,
        },
        Instruction {
            results: vec![zero],
            op: Op::Constant(Constant::Int(0)),
            at: Place::NONE,
        },
    ];
    for idx in 0..16u64 {
        let off = fresh(u64_ty);
        let cp = fresh(Type::Address);
        let bp = fresh(Type::Address);
        entry_insts.push(Instruction {
            results: vec![off],
            op: Op::Constant(Constant::Int(idx * 4)),
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: vec![cp],
            op: Op::Binary {
                op: Binary::Add,
                a: c_arr,
                b: off,
                secret: false,
            },
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: vec![bp],
            op: Op::Binary {
                op: Binary::Add,
                a: b_arr,
                b: off,
                secret: false,
            },
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: Vec::new(),
            op: Op::Store {
                ty: f32_ty,
                address: cp,
                value: one_f,
            },
            at: Place::NONE,
        });
        entry_insts.push(Instruction {
            results: Vec::new(),
            op: Op::Store {
                ty: f32_ty,
                address: bp,
                value: one_f,
            },
            at: Place::NONE,
        });
    }

    // Header defines `limit = Constant::Int(16)` locally inside `header`.
    let j = fresh(u64_ty);
    let two_u = fresh(u64_ty);
    let byte_off = fresh(u64_ty);
    let c_addr = fresh(Type::Address);
    let b_addr = fresh(Type::Address);
    let cv = fresh(f32_ty);
    let bv = fresh(f32_ty);
    let prod = fresh(f32_ty);
    let sum = fresh(f32_ty);
    let one_u = fresh(u64_ty);
    let j_next = fresh(u64_ty);
    let header_limit = fresh(u64_ty);
    let cond = fresh(b8_ty);

    let loop_block = Block {
        params: vec![j],
        instructions: vec![
            Instruction {
                results: vec![two_u],
                op: Op::Constant(Constant::Int(2)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![byte_off],
                op: Op::Binary {
                    op: Binary::ShiftLeft,
                    a: j,
                    b: two_u,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![c_addr],
                op: Op::Binary {
                    op: Binary::Add,
                    a: c_arr,
                    b: byte_off,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![b_addr],
                op: Op::Binary {
                    op: Binary::Add,
                    a: b_arr,
                    b: byte_off,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![cv],
                op: Op::Load {
                    ty: f32_ty,
                    address: c_addr,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![bv],
                op: Op::Load {
                    ty: f32_ty,
                    address: b_addr,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![prod],
                op: Op::FloatBinary {
                    op: FloatBinary::Mul,
                    a: alpha,
                    b: bv,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![sum],
                op: Op::FloatBinary {
                    op: FloatBinary::Add,
                    a: cv,
                    b: prod,
                },
                at: Place::NONE,
            },
            Instruction {
                results: Vec::new(),
                op: Op::Store {
                    ty: f32_ty,
                    address: c_addr,
                    value: sum,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![one_u],
                op: Op::Constant(Constant::Int(1)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![j_next],
                op: Op::Binary {
                    op: Binary::Add,
                    a: j,
                    b: one_u,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![header_limit],
                op: Op::Constant(Constant::Int(16)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![cond],
                op: Op::Compare {
                    op: Compare::LessU,
                    a: j_next,
                    b: header_limit,
                    secret: false,
                },
                at: Place::NONE,
            },
        ],
        end: End::Switch {
            on: cond,
            jumps: vec![
                Jump {
                    block: 2,
                    args: Vec::new(),
                },
                Jump {
                    block: 1,
                    args: vec![j_next],
                },
            ],
        },
    };

    // Exit block: check c[15] == 1.0 + 2.0 * 1.0 == 3.0.
    let off15 = fresh(u64_ty);
    let p15 = fresh(Type::Address);
    let v15 = fresh(f32_ty);
    let bits15 = fresh(Type::Int(Bits::B32));
    let expected_bits = fresh(Type::Int(Bits::B32));
    let ok = fresh(b8_ty);
    let z8 = fresh(b8_ty);
    let one8 = fresh(b8_ty);
    let status = fresh(b8_ty);

    let exit_block = Block {
        params: Vec::new(),
        instructions: vec![
            Instruction {
                results: vec![off15],
                op: Op::Constant(Constant::Int(15 * 4)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![p15],
                op: Op::Binary {
                    op: Binary::Add,
                    a: c_arr,
                    b: off15,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![v15],
                op: Op::Load {
                    ty: f32_ty,
                    address: p15,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![bits15],
                op: Op::FloatBits(v15),
                at: Place::NONE,
            },
            Instruction {
                results: vec![expected_bits],
                op: Op::Constant(Constant::Int(3.0f32.to_bits() as u64)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![ok],
                op: Op::Compare {
                    op: Compare::Equal,
                    a: bits15,
                    b: expected_bits,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: vec![z8],
                op: Op::Constant(Constant::Int(0)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![one8],
                op: Op::Constant(Constant::Int(1)),
                at: Place::NONE,
            },
            Instruction {
                results: vec![status],
                op: Op::Choose {
                    on: ok,
                    then: z8,
                    otherwise: one8,
                    secret: false,
                },
                at: Place::NONE,
            },
            Instruction {
                results: Vec::new(),
                op: Op::System {
                    call: scalar::System::Exit,
                    args: vec![status],
                },
                at: Place::NONE,
            },
        ],
        end: End::Return(Vec::new()),
    };

    let entry_block = Block {
        params: Vec::new(),
        instructions: entry_insts,
        end: End::Jump(Jump {
            block: 1,
            args: vec![zero],
        }),
    };

    let func = Function {
        name: "header_const_limit".to_string(),
        types,
        results: Vec::new(),
        cold: false,
        blocks: vec![entry_block, loop_block, exit_block],
    };
    let prog = Program {
        data: Vec::new(),
        functions: vec![func],
        main: 0,
    };
    scalar::check(&prog).expect("input IR well-formed");

    let unrolled = scalar::unroll_program(&prog);
    scalar::check(&unrolled).expect("vectorized IR must satisfy SSA dominance");
    assert!(
        unrolled.functions[0]
            .types
            .iter()
            .any(|t| matches!(t, Type::Vector(_))),
        "disjoint SAXPY with header-defined const limit should vectorize"
    );
    let out = scalar::run(&unrolled);
    assert_eq!(out.status, 0, "vectorized SAXPY produced wrong result");
}

/// Regression tests for Secret edge cases:
/// - `Secret[Option[[200]Byte]]` stays unboxed (`!handler::takes_room`) and
///   round-trips through `secret` / `select` / `reveal` for `.some` and `.none`
/// - nested `Secret[[4][200]Byte]` supports constant & dynamic indexing and
///   dynamic indexed assignment without allocating
/// - top-level `Secret[[200]Byte]` lowers and runs cleanly
fn secret_edge_cases_enum_nested_and_top_level() {
    let source = r#"use std.console (Console, print)
use std.secret (Secret, reveal, secret, select)

TOP_RAW: [200]Byte = for i { (i * 3 + 7) % 251 }
TOP_KEY: Secret[[200]Byte] = secret(TOP_RAW)

fn pick_secret_opt(
  a: Secret[Option[[200]Byte]],
  b: Secret[Option[[200]Byte]],
  pick: Secret[bool],
) -> Secret[Option[[200]Byte]] {
  select(pick, a, b)
}

fn touch_nested_secret(
  grid: Secret[[4][200]Byte],
  row: Secret[[200]Byte],
  idx: Nat,
) -> Secret[Byte]
  requires idx < 4
{
  mut g = grid
  g[idx] = row
  g[idx][199]
}

fn read_top_key() -> Secret[Byte] {
  TOP_KEY[199]
}

fn main() <Console, Alloc> {
  raw_a: [200]Byte = for i { i % 200 }
  opt_a: Option[[200]Byte] = .some(raw_a)
  opt_none: Option[[200]Byte] = .none
  chosen_some = reveal(pick_secret_opt(secret(opt_a), secret(opt_none), secret(true)))
  chosen_none = reveal(pick_secret_opt(secret(opt_a), secret(opt_none), secret(false)))
  r_some = match chosen_some {
    .some(arr) { arr[199] }
    .none { 0 }
  }
  r_none = match chosen_none {
    .some(arr) { arr[0] }
    .none { 255 }
  }

  raw_grid: [4][200]Byte = for r { for c { (r * 10 + c) % 200 } }
  raw_row: [200]Byte = for c { (c + 5) % 200 }
  r_nested = reveal(touch_nested_secret(secret(raw_grid), secret(raw_row), 2))
  r_top = reveal(read_top_key())
  print("{r_some} {r_none} {r_nested} {r_top}")
}
"#;
    let program = lower(source.as_bytes()).expect("secret edge cases program lowers");
    scalar::check(&program).expect("secret edge cases IR well-formed");
    for name in ["pick_secret_opt", "touch_nested_secret", "read_top_key"] {
        let f = program
            .functions
            .iter()
            .find(|f| f.name.ends_with(name))
            .unwrap_or_else(|| panic!("missing function {name}"));
        assert!(
            !scalar::handler::takes_room(&program, f),
            "secret function {name} must not allocate on the heap"
        );
    }
    let out = scalar::run(&program);
    assert_eq!(out.status, 0);
    // r_some = 199, r_none = 255, r_nested = (199 + 5) % 200 = 4, r_top = (199 * 3 + 7) % 251 = 102.
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "199 255 4 102\n");
}

/// Regression test for an enum whose normal and secret layouts have the exact
/// same scalar count (`1 + 19 == 20`), while one variant holds a boxed `[17]f32`
/// array and another holds `(str, [16]f32, f32)`: wrapping in `Secret[...]`
/// must still unbox the `[17]f32` variant and `reveal` must re-box it.
fn secret_equal_layout_enum_unboxes_and_reboxes() {
    let source = r#"use std.console (Console, print)
use std.secret (Secret, reveal, secret, select)

enum EqualLayout {
  boxed: [17]f32
  wide: (str, [16]f32, f32)
}

fn pick_equal(
  a: Secret[EqualLayout],
  b: Secret[EqualLayout],
  pick: Secret[bool],
) -> Secret[EqualLayout] {
  select(pick, a, b)
}

fn main() <Console, Alloc> {
  arr17: [17]f32 = for i { float(i) * 0.5 }
  arr16: [16]f32 = for i { float(i) * 0.25 }
  a: EqualLayout = .boxed(arr17)
  b: EqualLayout = .wide(("ok", arr16, 42.0))
  chosen_a = reveal(pick_equal(secret(a), secret(b), secret(true)))
  chosen_b = reveal(pick_equal(secret(a), secret(b), secret(false)))
  ra = match chosen_a {
    .boxed(xs) { xs[16] }
    .wide((_, _, x)) { x }
  }
  rb = match chosen_b {
    .boxed(xs) { xs[0] }
    .wide((_, _, x)) { x }
  }
  print("{ra} {rb}")
}
"#;
    let program = lower(source.as_bytes()).expect("equal-layout secret enum lowers");
    scalar::check(&program).expect("equal-layout secret enum IR well-formed");
    let pick = program
        .functions
        .iter()
        .find(|f| f.name.ends_with("pick_equal"))
        .expect("missing pick_equal");
    assert!(
        !scalar::handler::takes_room(&program, pick),
        "pick_equal must not allocate on the heap"
    );
    let out = scalar::run(&program);
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "8.0 42.0\n");
}

/// Regression test for outer enums (`Option[EqualLayout]` and
/// `Option[Option[Option[EqualLayout]]]`) wrapping an equal-layout enum whose
/// normal and secret scalar counts are identical: `unbox_for_secret` and
/// `box_from_secret` must still recurse through repeated generic instantiations
/// into the inner enum to unbox/re-box its `[17]f32` variant.
fn secret_nested_equal_layout_enum_unboxes_and_reboxes() {
    let source = r#"use std.console (Console, print)
use std.secret (Secret, reveal, secret, select)

enum EqualLayout {
  boxed: [17]f32
  wide: (str, [16]f32, f32)
}

fn pick_outer(
  a: Secret[Option[EqualLayout]],
  b: Secret[Option[EqualLayout]],
  pick: Secret[bool],
) -> Secret[Option[EqualLayout]] {
  select(pick, a, b)
}

fn pick_triple(
  a: Secret[Option[Option[Option[EqualLayout]]]],
  b: Secret[Option[Option[Option[EqualLayout]]]],
  pick: Secret[bool],
) -> Secret[Option[Option[Option[EqualLayout]]]] {
  select(pick, a, b)
}

fn read_opt(v: Option[EqualLayout]) -> f32 {
  match v {
    .some(inner) {
      match inner {
        .boxed(xs) { xs[16] }
        .wide((_, _, x)) { x }
      }
    }
    .none { -1.0 }
  }
}

fn read_triple(v: Option[Option[Option[EqualLayout]]]) -> f32 {
  match v {
    .some(v2) {
      match v2 {
        .some(v1) { read_opt(v1) }
        .none { -2.0 }
      }
    }
    .none { -3.0 }
  }
}

fn main() <Console, Alloc> {
  arr17: [17]f32 = for i { float(i) * 0.5 }
  arr16: [16]f32 = for i { float(i) * 0.25 }
  a: Option[EqualLayout] = .some(.boxed(arr17))
  b: Option[EqualLayout] = .some(.wide(("ok", arr16, 42.0)))
  none_v: Option[EqualLayout] = .none
  ra = read_opt(reveal(pick_outer(secret(a), secret(b), secret(true))))
  rb = read_opt(reveal(pick_outer(secret(a), secret(b), secret(false))))
  rc = read_opt(reveal(pick_outer(secret(a), secret(none_v), secret(false))))

  ta: Option[Option[Option[EqualLayout]]] = .some(.some(a))
  tb: Option[Option[Option[EqualLayout]]] = .some(.some(b))
  tnone: Option[Option[Option[EqualLayout]]] = .some(.none)
  rta = read_triple(reveal(pick_triple(secret(ta), secret(tb), secret(true))))
  rtb = read_triple(reveal(pick_triple(secret(ta), secret(tb), secret(false))))
  rtc = read_triple(reveal(pick_triple(secret(ta), secret(tnone), secret(false))))
  print("{ra} {rb} {rc} {rta} {rtb} {rtc}")
}
"#;
    let program = lower(source.as_bytes()).expect("nested equal-layout secret enum lowers");
    scalar::check(&program).expect("nested equal-layout secret enum IR well-formed");
    for name in ["pick_outer", "pick_triple"] {
        let pick = program
            .functions
            .iter()
            .find(|f| f.name.ends_with(name))
            .unwrap_or_else(|| panic!("missing {name}"));
        assert!(
            !scalar::handler::takes_room(&program, pick),
            "{name} must not allocate on the heap"
        );
    }
    let out = scalar::run(&program);
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "8.0 42.0 -1.0 8.0 42.0 -2.0\n"
    );
}
