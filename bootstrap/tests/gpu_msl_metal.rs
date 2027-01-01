//! Metal Shading Language (MSL) compute kernel emission, structural validation,
//! and live Metal execution on macOS with zero-copy unified memory
//! (`MTLResourceStorageModeShared`), with clean skip on non-macOS or machines
//! without a Metal GPU device.

use smith::target::metal::MetalContext;
use smith::target::msl;
use smith::target::spirv::{BufferBinding, DEFAULT_LOCAL_SIZE, ElementType, KernelSpec, ReductionKind};
use smith::{emit_gpu_msl_kernels, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "msl_elementwise_and_reduction_kernels_validate_structurally",
        msl_elementwise_and_reduction_kernels_validate_structurally,
    ),
    (
        "msl_nested_if_bool_phi_int_types_and_math_ops",
        msl_nested_if_bool_phi_int_types_and_math_ops,
    ),
    (
        "msl_validator_and_error_paths",
        msl_validator_and_error_paths,
    ),
    (
        "msl_switch_same_target_different_phi_args_and_narrow_mask",
        msl_switch_same_target_different_phi_args_and_narrow_mask,
    ),
    (
        "msl_matmul_matvec_and_contraction_kernels_validate",
        msl_matmul_matvec_and_contraction_kernels_validate,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "metal_elementwise_and_reduction_match_cpu",
        metal_elementwise_and_reduction_match_cpu,
    ),
    (
        "metal_nested_if_bool_phi_and_i32_match_cpu",
        metal_nested_if_bool_phi_and_i32_match_cpu,
    ),
    (
        "metal_resident_unified_buffer_multi_kernel_no_redundant_copies",
        metal_resident_unified_buffer_multi_kernel_no_redundant_copies,
    ),
    (
        "metal_matmul_and_contraction_match_cpu",
        metal_matmul_and_contraction_match_cpu,
    ),
    (
        "metal_combined_msl_library_compiles_once_and_runs_all_kernels",
        metal_combined_msl_library_compiles_once_and_runs_all_kernels,
    ),
    (
        "metal_buffer_pool_reuses_size_classes_and_evicts_lru",
        metal_buffer_pool_reuses_size_classes_and_evicts_lru,
    ),
];

fn f32_slice_to_bytes(xs: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(xs.len() * 4);
    for &x in xs {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn bytes_to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    assert_eq!(bytes.len() % 4, 0, "expected f32 byte multiple");
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn i32_slice_to_bytes(xs: &[i32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(xs.len() * 4);
    for &x in xs {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn bytes_to_i32_vec(bytes: &[u8]) -> Vec<i32> {
    assert_eq!(bytes.len() % 4, 0, "expected i32 byte multiple");
    bytes
        .chunks_exact(4)
        .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn assert_close(got: &[f32], expected: &[f32], tol: f32, label: &str) {
    assert_eq!(got.len(), expected.len(), "{label}: length mismatch");
    for (i, (&g, &e)) in got.iter().zip(expected.iter()).enumerate() {
        assert!(
            (g - e).abs() <= tol,
            "{label}[{i}]: got {g}, expected {e} (diff {} > {tol})",
            (g - e).abs()
        );
    }
}

fn msl_elementwise_and_reduction_kernels_validate_structurally() {
    let source = r#"fn elem_1d(xs: [80]f32) -> [80]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.5 - 1.25 }
}

fn elem_2d(a: [4, 5]f32, b: [4, 5]f32) -> [4, 5]f32 <Gpu> {
  with device(gpu)
  for i, j { a[i, j] * 2.0 + b[i, j] }
}

fn relu_1d(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i { if xs[i] > 0.0 { xs[i] } else { 0.0 } }
}

fn red_sum_1d(xs: [80]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for i { xs[i] * xs[i] })
}

fn red_mean_2d(a: [4, 5]f32) -> f32 <Gpu> {
  with device(gpu)
  mean(for i, j { a[i, j] + 1.0 })
}

fn main() <Gpu> {
  xs80: [80]f32 = for i { float(i) }
  xs8: [8]f32 = [-3.0, -1.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0]
  a: [4, 5]f32 = for i, j { float(i * 5 + j) }
  b: [4, 5]f32 = for i, j { float(j) }
  _ = elem_1d(xs80)
  _ = elem_2d(a, b)
  _ = relu_1d(xs8)
  _ = red_sum_1d(xs80)
  _ = red_mean_2d(a)
}
"#;
    let kernels = emit_gpu_msl_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 5, "expected 5 MSL compute kernels");

    let mut saw_elem = 0usize;
    let mut saw_sum = 0usize;
    let mut saw_mean = 0usize;
    for k in &kernels {
        let summary = msl::validate_msl(k.source())
            .unwrap_or_else(|err| panic!("MSL validation failed for {}: {err}", k.spec.name));
        assert_eq!(summary.entry_point, k.entry_point());
        assert_eq!(summary.buffer_bindings.len(), k.binding_count() as usize);
        match k.spec.reduction {
            ReductionKind::None => {
                assert!(!summary.is_reduction);
                assert!(k.source().contains("[[thread_position_in_grid]]"));
                saw_elem += 1;
            }
            ReductionKind::Sum => {
                assert!(summary.is_reduction);
                assert!(k.source().contains("threadgroup_barrier(mem_flags::mem_threadgroup)"));
                saw_sum += 1;
            }
            ReductionKind::Mean => {
                assert!(summary.is_reduction);
                assert!(k.source().contains("threadgroup_barrier(mem_flags::mem_threadgroup)"));
                saw_mean += 1;
            }
        }
    }
    assert_eq!(saw_elem, 3);
    assert_eq!(saw_sum, 1);
    assert_eq!(saw_mean, 1);

    // 1D [80]f32 needs 2 threadgroups of 64 threads.
    assert_eq!(kernels[0].dispatch_groups(), (2, 1, 1));
    assert_eq!(kernels[0].threads_per_threadgroup(), (64, 1, 1));
    // Reductions run in 1 threadgroup of 64 threads.
    assert_eq!(kernels[3].dispatch_groups(), (1, 1, 1));
    assert_eq!(kernels[3].threads_per_threadgroup(), (64, 1, 1));
}

fn msl_nested_if_bool_phi_int_types_and_math_ops() {
    let source = r#"fn bool_phi_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    ok = if xs[i] > 0.0 { xs[i] < 5.0 } else { xs[i] == -2.0 }
    if ok { 1.0 } else { 0.0 }
  }
}

fn nested_if_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    if xs[i] > 0.0 {
      if xs[i] > 3.0 {
        xs[i] * 2.0
      } else {
        xs[i] + 1.0
      }
    } else {
      if xs[i] < -3.0 {
        -xs[i]
      } else {
        0.0
      }
    }
  }
}

fn int_i32_kernel(xs: [8]i32) -> [8]i32 <Gpu> {
  with device(gpu)
  for i {
    x = xs[i]
    if x > -1000 and x < 1000 {
      if x < 0 { -x } else { x * 2 }
    } else {
      0
    }
  }
}

fn int_u32_kernel(xs: [8]u32) -> [8]u32 <Gpu> {
  with device(gpu)
  for i {
    x = xs[i]
    if x < 1000 { x + 7 } else { x }
  }
}

fn main() <Gpu> {
  xs: [8]f32 = [-4.0, -2.0, -1.0, 0.0, 1.0, 3.0, 4.0, 6.0]
  xi: [8]i32 = [-4, -1, 0, 1, 2, 3, 4, 5]
  xu: [8]u32 = [0, 1, 2, 3, 4, 5, 6, 7]
  _ = bool_phi_kernel(xs)
  _ = nested_if_kernel(xs)
  _ = int_i32_kernel(xi)
  _ = int_u32_kernel(xu)
}
"#;
    let kernels = emit_gpu_msl_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 4, "expected 4 MSL kernels");
    for k in &kernels {
        msl::validate_msl(k.source())
            .unwrap_or_else(|err| panic!("MSL validation failed for {}: {err}", k.spec.name));
    }
    assert!(
        kernels[2].source().contains("device const int*"),
        "expected int buffer for i32 kernel:\n{}",
        kernels[2].source()
    );
    assert!(
        kernels[3].source().contains("device const uint*"),
        "expected uint buffer for u32 kernel:\n{}",
        kernels[3].source()
    );

    // Direct IR test for i8/i16 sign extension + FMA + sqrt + rounding.
    use scalar::{Bits, Block, Compare, Constant, End, FloatBits, Function, Fused, Instruction, Op, Place, Rounding, Type, Value};
    let func = Function {
        name: "sext_math".to_string(),
        types: vec![
            Type::Int(Bits::B32),        // v0: gid
            Type::Address,               // v1: in0 (f32)
            Type::Int(Bits::B8),         // v2: const 0xFE (-2 as i8)
            Type::Int(Bits::B8),         // v3: const 0
            Type::Int(Bits::B8),         // v4: LessS(v2, v3) -> true
            Type::Int(Bits::B32),        // v5: Widen signed i8 -> i32
            Type::Float(FloatBits::F32), // v6: FloatFromInt signed v5
            Type::Float(FloatBits::F32), // v7: const 4.0
            Type::Float(FloatBits::F32), // v8: sqrt(v7)
            Type::Float(FloatBits::F32), // v9: fma(v6, v8, v7)
            Type::Float(FloatBits::F32), // v10: rint(v9)
        ],
        results: vec![Type::Float(FloatBits::F32)],
        blocks: vec![Block {
            params: vec![Value(0), Value(1)],
            instructions: vec![
                Instruction {
                    op: Op::Constant(Constant::Int(0xFE)),
                    results: vec![Value(2)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Constant(Constant::Int(0)),
                    results: vec![Value(3)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Compare {
                        op: Compare::LessS,
                        a: Value(2),
                        b: Value(3),
                     secret: false },
                    results: vec![Value(4)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Widen {
                        signed: true,
                        value: Value(2),
                    },
                    results: vec![Value(5)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::FloatFromInt {
                        signed: true,
                        value: Value(5),
                    },
                    results: vec![Value(6)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Constant(Constant::Float(4.0f32.to_bits() as u64)),
                    results: vec![Value(7)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::FloatSqrt(Value(7)),
                    results: vec![Value(8)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::FloatFused {
                        op: Fused::MulAdd,
                        a: Value(6),
                        b: Value(8),
                        c: Value(7),
                    },
                    results: vec![Value(9)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::FloatRound {
                        mode: Rounding::Nearest,
                        value: Value(9),
                    },
                    results: vec![Value(10)],
                    at: Place::NONE,
                },
            ],
            end: End::Return(vec![Value(10)]),
        }],
        cold: false,
    };
    let spec = KernelSpec {
        name: "sext_math".to_string(),
        shape: vec![4],
        total_elements: 4,
        dynamic_total_binding: None,
        local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
        inputs: vec![BufferBinding {
            binding: 0,
            name: "in0".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: false,
        }],
        output: BufferBinding {
            binding: 1,
            name: "out".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: true,
        },
        reduction: ReductionKind::None,
        gemm: None,
        body: func,
    };
    let compiled = msl::emit_kernel(&spec).expect("emit sext_math MSL");
    msl::validate_msl(compiled.source()).expect("validate sext_math MSL");
    assert!(compiled.source().contains("<< 24u) >> 24u)"));
    assert!(compiled.source().contains("sqrt("));
    assert!(compiled.source().contains("fma("));
    assert!(compiled.source().contains("rint("));
}

fn msl_validator_and_error_paths() {
    // Malformed MSL sources must be rejected.
    assert!(msl::validate_msl("").is_err());
    assert!(msl::validate_msl("#include <metal_stdlib>\n").is_err());
    assert!(
        msl::validate_msl(
            "#include <metal_stdlib>\nusing namespace metal;\nkernel void k(device float* a [[buffer(0)]], uint g [[thread_position_in_grid]]) { double x = 0.0; }\n"
        )
        .is_err()
    );
    assert!(
        msl::validate_msl(
            "#include <metal_stdlib>\nusing namespace metal;\nkernel void k(device float* a [[buffer(1)]], uint g [[thread_position_in_grid]]) {}\n"
        )
        .is_err()
    );
    assert!(
        msl::validate_msl(
            "#include <metal_stdlib>\nusing namespace metal;\nkernel void k(device float* a [[buffer(0)]], uint g [[thread_position_in_grid]]) {\n"
        )
        .is_err()
    );

    // Cyclic kernel body must be rejected cleanly.
    use scalar::{Bits, Block, Constant, End, FloatBits, Function, Instruction, Jump, Op, Place, Type, Value};
    let cyclic_fn = Function {
        name: "cyclic_msl".to_string(),
        types: vec![
            Type::Int(Bits::B32),
            Type::Address,
            Type::Float(FloatBits::F32),
        ],
        results: vec![Type::Float(FloatBits::F32)],
        blocks: vec![
            Block {
                params: vec![Value(0), Value(1)],
                instructions: vec![Instruction {
                    op: Op::Constant(Constant::Float(0.0f32.to_bits() as u64)),
                    results: vec![Value(2)],
                    at: Place::NONE,
                }],
                end: End::Switch {
                    on: Value(0),
                    jumps: vec![
                        Jump {
                            block: 1,
                            args: Vec::new(),
                        },
                        Jump {
                            block: 2,
                            args: Vec::new(),
                        },
                    ],
                },
            },
            Block {
                params: Vec::new(),
                instructions: Vec::new(),
                end: End::Switch {
                    on: Value(0),
                    jumps: vec![
                        Jump {
                            block: 3,
                            args: Vec::new(),
                        },
                        Jump {
                            block: 2,
                            args: Vec::new(),
                        },
                    ],
                },
            },
            Block {
                params: Vec::new(),
                instructions: Vec::new(),
                end: End::Jump(Jump {
                    block: 1,
                    args: Vec::new(),
                }),
            },
            Block {
                params: Vec::new(),
                instructions: Vec::new(),
                end: End::Return(vec![Value(2)]),
            },
        ],
        cold: false,
    };
    let cyclic_spec = KernelSpec {
        name: "cyclic_msl".to_string(),
        shape: vec![4],
        total_elements: 4,
        dynamic_total_binding: None,
        local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
        inputs: vec![BufferBinding {
            binding: 0,
            name: "in0".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: false,
        }],
        output: BufferBinding {
            binding: 1,
            name: "out".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: true,
        },
        reduction: ReductionKind::None,
        gemm: None,
        body: cyclic_fn,
    };
    let err = msl::emit_kernel(&cyclic_spec).expect_err("cyclic kernel body must be rejected");
    assert!(err.contains("loop"), "expected loop error, got: {err}");

    // f64 element type must be rejected cleanly for MSL.
    let mut f64_spec = cyclic_spec;
    f64_spec.output.element = ElementType::F64;
    let err = msl::emit_kernel(&f64_spec).expect_err("f64 kernel must be rejected for MSL");
    assert!(err.contains("f64"), "expected f64 error, got: {err}");

    // On non-macOS platforms, MetalContext::new() must cleanly return None.
    #[cfg(not(target_os = "macos"))]
    assert!(MetalContext::new().is_none());
}

fn msl_switch_same_target_different_phi_args_and_narrow_mask() {
    use scalar::{
        Binary, Bits, Block, Constant, End, FloatBits, Function, Instruction, Jump, Op, Place,
        Type, Value,
    };

    // 1. End::Switch where both arms jump to the same merge block (block 1)
    //    with different phi arguments (1.0f vs 2.0f). Must emit `if (...)` and
    //    assign both arguments rather than collapsing to an unconditional jump.
    let one_bits = 1.0f32.to_bits();
    let two_bits = 2.0f32.to_bits();
    let switch_fn = Function {
        name: "same_target_diff_args".to_string(),
        types: vec![
            Type::Int(Bits::B32),        // v0: gid
            Type::Address,               // v1: in0
            Type::Float(FloatBits::F32), // v2: const 1.0
            Type::Float(FloatBits::F32), // v3: const 2.0
            Type::Float(FloatBits::F32), // v4: block 1 phi param
        ],
        results: vec![Type::Float(FloatBits::F32)],
        blocks: vec![
            Block {
                params: vec![Value(0), Value(1)],
                instructions: vec![
                    Instruction {
                        op: Op::Constant(Constant::Float(one_bits as u64)),
                        results: vec![Value(2)],
                        at: Place::NONE,
                    },
                    Instruction {
                        op: Op::Constant(Constant::Float(two_bits as u64)),
                        results: vec![Value(3)],
                        at: Place::NONE,
                    },
                ],
                end: End::Switch {
                    on: Value(0),
                    jumps: vec![
                        Jump {
                            block: 1,
                            args: vec![Value(2)],
                        },
                        Jump {
                            block: 1,
                            args: vec![Value(3)],
                        },
                    ],
                },
            },
            Block {
                params: vec![Value(4)],
                instructions: Vec::new(),
                end: End::Return(vec![Value(4)]),
            },
        ],
        cold: false,
    };
    let switch_spec = KernelSpec {
        name: "same_target_diff_args".to_string(),
        shape: vec![4],
        total_elements: 4,
        dynamic_total_binding: None,
        local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
        inputs: vec![BufferBinding {
            binding: 0,
            name: "in0".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: false,
        }],
        output: BufferBinding {
            binding: 1,
            name: "out".to_string(),
            element: ElementType::F32,
            len: 4,
            shape: vec![4],
            writable: true,
        },
        reduction: ReductionKind::None,
        gemm: None,
        body: switch_fn,
    };
    let compiled = msl::emit_kernel(&switch_spec).expect("emit same_target_diff_args MSL");
    msl::validate_msl(compiled.source()).expect("validate same_target_diff_args MSL");
    assert!(
        compiled.source().contains("if ("),
        "expected `if (` selection for same-target switch with different phi args:\n{}",
        compiled.source()
    );
    assert!(
        compiled
            .source()
            .contains(&format!("v4 = as_type<float>(0x{one_bits:08x}u);")),
        "expected false-arm phi assignment in MSL:\n{}",
        compiled.source()
    );
    assert!(
        compiled
            .source()
            .contains(&format!("v4 = as_type<float>(0x{two_bits:08x}u);")),
        "expected true-arm phi assignment in MSL:\n{}",
        compiled.source()
    );

    // 2. Narrow B8 Binary::Add must mask to 0xffu and B64 constant must use `ul` (not `ull`).
    let mask_fn = Function {
        name: "narrow_mask_and_ul".to_string(),
        types: vec![
            Type::Int(Bits::B32), // v0: gid
            Type::Address,        // v1: in0
            Type::Int(Bits::B8),  // v2: const 200
            Type::Int(Bits::B8),  // v3: const 100
            Type::Int(Bits::B8),  // v4: v2 + v3 (must wrap/mask to 0xffu)
            Type::Int(Bits::B64), // v5: const 0x123456789u64
            Type::Int(Bits::B32), // v6: Narrow(v5)
            Type::Int(Bits::B32), // v7: v4 + v6
        ],
        results: vec![Type::Int(Bits::B32)],
        blocks: vec![Block {
            params: vec![Value(0), Value(1)],
            instructions: vec![
                Instruction {
                    op: Op::Constant(Constant::Int(200)),
                    results: vec![Value(2)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Constant(Constant::Int(100)),
                    results: vec![Value(3)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Binary {
                        op: Binary::Add,
                        a: Value(2),
                        b: Value(3),
                     secret: false },
                    results: vec![Value(4)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Constant(Constant::Int(0x1_2345_6789)),
                    results: vec![Value(5)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Narrow(Value(5)),
                    results: vec![Value(6)],
                    at: Place::NONE,
                },
                Instruction {
                    op: Op::Binary {
                        op: Binary::Add,
                        a: Value(4),
                        b: Value(6),
                     secret: false },
                    results: vec![Value(7)],
                    at: Place::NONE,
                },
            ],
            end: End::Return(vec![Value(7)]),
        }],
        cold: false,
    };
    let mask_spec = KernelSpec {
        name: "narrow_mask_and_ul".to_string(),
        shape: vec![4],
        total_elements: 4,
        dynamic_total_binding: None,
        local_size: [DEFAULT_LOCAL_SIZE, 1, 1],
        inputs: vec![BufferBinding {
            binding: 0,
            name: "in0".to_string(),
            element: ElementType::U32,
            len: 4,
            shape: vec![4],
            writable: false,
        }],
        output: BufferBinding {
            binding: 1,
            name: "out".to_string(),
            element: ElementType::U32,
            len: 4,
            shape: vec![4],
            writable: true,
        },
        reduction: ReductionKind::None,
        gemm: None,
        body: mask_fn,
    };
    let compiled = msl::emit_kernel(&mask_spec).expect("emit narrow_mask_and_ul MSL");
    msl::validate_msl(compiled.source()).expect("validate narrow_mask_and_ul MSL");
    assert!(
        compiled.source().contains("& 0xffu)"),
        "expected 0xffu mask on B8 Binary::Add:\n{}",
        compiled.source()
    );
    assert!(
        compiled.source().contains("ulong(0x123456789ul)"),
        "expected `ul` suffix on B64 constant:\n{}",
        compiled.source()
    );
    assert!(
        !compiled.source().contains("ull"),
        "must not emit non-standard `ull` suffix:\n{}",
        compiled.source()
    );
}

fn metal_elementwise_and_reduction_match_cpu() {
    let source = r#"fn elem_1d(xs: [80]f32) -> [80]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.5 - 1.25 }
}

fn elem_2d(a: [4, 5]f32, b: [4, 5]f32) -> [4, 5]f32 <Gpu> {
  with device(gpu)
  for i, j { a[i, j] * 2.0 + b[i, j] }
}

fn relu_1d(xs: [16]f32) -> [16]f32 <Gpu> {
  with device(gpu)
  for i { if xs[i] > 0.0 { xs[i] } else { 0.0 } }
}

fn sum_1d(xs: [80]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for i { xs[i] * xs[i] })
}

fn mean_2d(a: [4, 5]f32) -> f32 <Gpu> {
  with device(gpu)
  mean(for i, j { a[i, j] + 1.0 })
}

fn main() <Gpu> {
  xs80: [80]f32 = for i { float(i) }
  xs16: [16]f32 = for i { float(i) - 8.0 }
  a: [4, 5]f32 = for i, j { float(i * 5 + j) }
  b: [4, 5]f32 = for i, j { float(j) * 0.5 }
  _ = elem_1d(xs80)
  _ = elem_2d(a, b)
  _ = relu_1d(xs16)
  _ = sum_1d(xs80)
  _ = mean_2d(a)
}
"#;
    let kernels = emit_gpu_msl_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 5);
    for k in &kernels {
        msl::validate_msl(k.source())
            .unwrap_or_else(|err| panic!("validate_msl failed for {}: {err}", k.spec.name));
    }

    let Some(mut ctx) = MetalContext::new() else {
        // No Metal GPU device on this machine (Linux/Windows or headless Intel macOS VM).
        return;
    };

    // 1. 1D elementwise over [80]f32 (> 1 threadgroup of 64).
    let xs80: Vec<f32> = (0..80).map(|i| i as f32 * 0.25 - 5.0).collect();
    let expected_1d: Vec<f32> = xs80.iter().map(|&x| x * 2.5 - 1.25).collect();
    let got_1d = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[0], &[&f32_slice_to_bytes(&xs80)])
            .expect("Metal run elem_1d"),
    );
    assert_close(&got_1d, &expected_1d, 1e-5, "metal elem_1d");

    // 2. 2D elementwise over [4, 5]f32.
    let a2d: Vec<f32> = (0..20).map(|i| i as f32 * 0.5).collect();
    let b2d: Vec<f32> = (0..20).map(|i| (i % 5) as f32 - 2.0).collect();
    let expected_2d: Vec<f32> = a2d.iter().zip(&b2d).map(|(&a, &b)| a * 2.0 + b).collect();
    let got_2d = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[1],
            &[&f32_slice_to_bytes(&a2d), &f32_slice_to_bytes(&b2d)],
        )
        .expect("Metal run elem_2d"),
    );
    assert_close(&got_2d, &expected_2d, 1e-5, "metal elem_2d");

    // 3. Conditional if/else ReLU over [16]f32.
    let xs16: Vec<f32> = (0..16).map(|i| i as f32 - 7.5).collect();
    let expected_relu: Vec<f32> = xs16.iter().map(|&x| if x > 0.0 { x } else { 0.0 }).collect();
    let got_relu = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[2], &[&f32_slice_to_bytes(&xs16)])
            .expect("Metal run relu_1d"),
    );
    assert_close(&got_relu, &expected_relu, 1e-5, "metal relu_1d");

    // 4. 1D reduction sum(for i { xs[i] * xs[i] }) over [80]f32.
    let expected_sum: f32 = xs80.iter().map(|&x| x * x).sum();
    let got_sum = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[3], &[&f32_slice_to_bytes(&xs80)])
            .expect("Metal run sum_1d"),
    );
    assert_close(&got_sum, &[expected_sum], 1e-2, "metal sum_1d");

    // 5. 2D reduction mean(for i, j { a[i, j] + 1.0 }) over [4, 5]f32.
    let expected_mean: f32 = a2d.iter().map(|&x| x + 1.0).sum::<f32>() / (a2d.len() as f32);
    let got_mean = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[4], &[&f32_slice_to_bytes(&a2d)])
            .expect("Metal run mean_2d"),
    );
    assert_close(&got_mean, &[expected_mean], 1e-4, "metal mean_2d");
}

fn metal_nested_if_bool_phi_and_i32_match_cpu() {
    let source = r#"fn bool_phi_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    ok = if xs[i] > 0.0 { xs[i] < 5.0 } else { xs[i] == -2.0 }
    if ok { 1.0 } else { 0.0 }
  }
}

fn nested_if_kernel(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i {
    if xs[i] > 0.0 {
      if xs[i] > 3.0 {
        xs[i] * 2.0
      } else {
        xs[i] + 1.0
      }
    } else {
      if xs[i] < -3.0 {
        -xs[i]
      } else {
        0.0
      }
    }
  }
}

fn abs_or_double(xs: [8]i32) -> [8]i32 <Gpu> {
  with device(gpu)
  for i {
    x = xs[i]
    if x > -1000 and x < 1000 {
      if x < 0 { -x } else { x * 2 }
    } else {
      0
    }
  }
}

fn main() <Gpu> {
  xs: [8]f32 = [-4.0, -2.0, -1.0, 0.0, 1.0, 3.0, 4.0, 6.0]
  xi: [8]i32 = [-4, -2, -1, 0, 1, 3, 4, 6]
  _ = bool_phi_kernel(xs)
  _ = nested_if_kernel(xs)
  _ = abs_or_double(xi)
}
"#;
    let kernels = emit_gpu_msl_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 3);
    for k in &kernels {
        msl::validate_msl(k.source())
            .unwrap_or_else(|err| panic!("validate_msl failed for {}: {err}", k.spec.name));
    }

    let Some(mut ctx) = MetalContext::new() else {
        return;
    };

    let xs = vec![-4.0f32, -2.0, -1.0, 0.0, 1.0, 3.0, 4.0, 6.0];
    let expected_bool_phi: Vec<f32> = xs
        .iter()
        .map(|&x| {
            let ok = if x > 0.0 { x < 5.0 } else { x == -2.0 };
            if ok { 1.0 } else { 0.0 }
        })
        .collect();
    let got_bool_phi = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[0], &[&f32_slice_to_bytes(&xs)])
            .expect("Metal run bool_phi_kernel"),
    );
    assert_close(&got_bool_phi, &expected_bool_phi, 1e-5, "metal bool_phi");

    let expected_nested: Vec<f32> = xs
        .iter()
        .map(|&x| {
            if x > 0.0 {
                if x > 3.0 { x * 2.0 } else { x + 1.0 }
            } else if x < -3.0 {
                -x
            } else {
                0.0
            }
        })
        .collect();
    let got_nested = bytes_to_f32_vec(
        &ctx.run_kernel(&kernels[1], &[&f32_slice_to_bytes(&xs)])
            .expect("Metal run nested_if_kernel"),
    );
    assert_close(&got_nested, &expected_nested, 1e-5, "metal nested_if");

    let xi = vec![-4i32, -2, -1, 0, 1, 3, 4, 6];
    let expected_i32: Vec<i32> = xi
        .iter()
        .map(|&x| if x < 0 { -x } else { x * 2 })
        .collect();
    let got_i32 = bytes_to_i32_vec(
        &ctx.run_kernel(&kernels[2], &[&i32_slice_to_bytes(&xi)])
            .expect("Metal run abs_or_double"),
    );
    assert_eq!(got_i32, expected_i32, "metal abs_or_double i32 mismatch");
}

fn metal_resident_unified_buffer_multi_kernel_no_redundant_copies() {
    let source = r#"use std.gpu

fn train_step(weights: mut gpu.Buffer[[64]f32]) -> f32 <Gpu> {
  gpu.run(mut weights) { w ->
    next = for i { w[i] * 0.9 }
    (next, sum(for i { next[i] * next[i] }))
  }
}

fn main() <Gpu> {
  init: [64]f32 = for i { float(i) + 1.0 }
  mut w = gpu.upload(init)
  _ = train_step(mut w)
  _ = gpu.download(take w)
}
"#;
    let kernels = emit_gpu_msl_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 2);
    for k in &kernels {
        msl::validate_msl(k.source())
            .unwrap_or_else(|err| panic!("validate_msl failed for {}: {err}", k.spec.name));
    }

    let Some(mut ctx) = MetalContext::new() else {
        return;
    };

    let step_pipe = ctx.compile_pipeline(&kernels[0]).expect("compile step");
    let loss_pipe = ctx.compile_pipeline(&kernels[1]).expect("compile loss");

    let init: Vec<f32> = (0..64).map(|i| (i + 1) as f32).collect();
    let init_bytes = f32_slice_to_bytes(&init);
    let mut buf_cur = ctx.upload(&init_bytes).expect("upload init");
    let mut buf_next = ctx.alloc_buffer(64 * 4).expect("alloc next");
    let mut buf_loss = ctx.alloc_buffer(4).expect("alloc loss");

    // Shared unified memory is directly readable by CPU with zero copies.
    assert_eq!(buf_cur.as_slice(), init_bytes.as_slice());
    assert_eq!(ctx.stats().uploads, 1);
    assert_eq!(ctx.stats().downloads, 0);

    // Zero dispatch dimensions must be rejected cleanly.
    assert!(
        ctx.dispatch(&step_pipe, &[&buf_cur], &mut buf_next, (0, 1, 1), (64, 1, 1))
            .is_err()
    );
    assert!(
        ctx.dispatch(&step_pipe, &[&buf_cur], &mut buf_next, (1, 1, 1), (0, 1, 1))
            .is_err()
    );

    let steps = 5;
    for _ in 0..steps {
        ctx.dispatch(
            &step_pipe,
            &[&buf_cur],
            &mut buf_next,
            kernels[0].dispatch_groups(),
            kernels[0].threads_per_threadgroup(),
        )
        .expect("Metal dispatch step");
        ctx.dispatch(
            &loss_pipe,
            &[&buf_next],
            &mut buf_loss,
            kernels[1].dispatch_groups(),
            kernels[1].threads_per_threadgroup(),
        )
        .expect("Metal dispatch loss");
        std::mem::swap(&mut buf_cur, &mut buf_next);
    }

    assert_eq!(ctx.stats().uploads, 1, "expected 1 upload");
    assert_eq!(ctx.stats().downloads, 0, "expected 0 downloads before read");
    assert_eq!(ctx.stats().dispatches, steps * 2);

    // Zero-copy read directly from MTLResourceStorageModeShared unified memory.
    let direct_weights = bytes_to_f32_vec(buf_cur.as_slice());
    let direct_loss = bytes_to_f32_vec(buf_loss.as_slice());

    let decay = 0.9f32.powi(steps as i32);
    let expected_weights: Vec<f32> = init.iter().map(|&x| x * decay).collect();
    let expected_loss: f32 = expected_weights.iter().map(|&x| x * x).sum();
    assert_close(&direct_weights, &expected_weights, 1e-3, "metal unified weights");
    assert_close(&direct_loss, &[expected_loss], 1e-1, "metal unified loss");
}

const MSL_MATMUL_SOURCE: &str = r#"fn dot_gpu(a: [4]f32, b: [4]f32) -> f32 <Gpu> {
  with device(gpu)
  sum(for k { a[k] * b[k] })
}

fn matvec_linear_gpu(w: [3, 4]f32, x: [4]f32, bias: [3]f32) -> [3]f32 <Gpu> {
  with device(gpu)
  for o { sum(for k { w[o, k] * x[k] }) + bias[o] }
}

fn matmul_gpu(a: [2, 3]f32, b: [3, 4]f32) -> [2, 4]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn main() <Gpu> {
  a4: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  b4: [4]f32 = [0.5, 1.5, 2.5, 3.5]
  w34: [3, 4]f32 = [[1.0, 2.0, 3.0, 4.0], [-1.0, 0.5, 1.0, -0.5], [0.25, 0.25, 0.25, 0.25]]
  bias3: [3]f32 = [0.5, -1.0, 2.0]
  a23: [2, 3]f32 = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]
  b34: [3, 4]f32 = [[1.0, 0.0, 2.0, -1.0], [0.5, 1.0, 0.0, 2.0], [-1.0, 0.5, 1.0, 0.0]]
  _ = dot_gpu(a4, b4)
  _ = matvec_linear_gpu(w34, a4, bias3)
  _ = matmul_gpu(a23, b34)
}
"#;

fn msl_matmul_matvec_and_contraction_kernels_validate() {
    let kernels =
        emit_gpu_msl_kernels(MSL_MATMUL_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 3, "expected 3 MSL contraction kernels");
    for k in &kernels {
        let summary = msl::validate_msl(k.source())
            .unwrap_or_else(|err| panic!("MSL validation failed for {}: {err}", k.spec.name));
        assert_eq!(summary.entry_point, k.entry_point());
        assert_eq!(summary.buffer_bindings.len(), k.binding_count() as usize);
    }
    assert!(
        kernels[1].source().contains("while (true)"),
        "expected matvec MSL kernel to emit contraction loop:\n{}",
        kernels[1].source()
    );
    let gemm_summary = msl::validate_msl(kernels[2].source()).expect("validate tiled GEMM MSL");
    assert!(
        gemm_summary.is_tiled_gemm,
        "expected matmul MSL kernel to lower to tiled simdgroup_matrix GEMM:\n{}",
        kernels[2].source()
    );
    assert!(
        kernels[2].source().contains("simdgroup_multiply_accumulate"),
        "expected matmul MSL kernel to emit simdgroup_multiply_accumulate:\n{}",
        kernels[2].source()
    );
}

fn metal_matmul_and_contraction_match_cpu() {
    let Some(mut ctx) = MetalContext::new() else {
        eprintln!("skipping metal_matmul_and_contraction_match_cpu: no Metal device available");
        return;
    };
    let kernels =
        emit_gpu_msl_kernels(MSL_MATMUL_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 3);

    let a4 = [1.0f32, 2.0, 3.0, 4.0];
    let b4 = [0.5f32, 1.5, 2.5, 3.5];
    let dot_out = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[0],
            &[&f32_slice_to_bytes(&a4), &f32_slice_to_bytes(&b4)],
        )
        .expect("metal dot"),
    );
    assert_close(&dot_out, &[25.0], 1e-4, "metal dot");

    let w34: [f32; 12] = [
        1.0, 2.0, 3.0, 4.0, -1.0, 0.5, 1.0, -0.5, 0.25, 0.25, 0.25, 0.25,
    ];
    let bias3 = [0.5f32, -1.0, 2.0];
    let mv_out = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[1],
            &[
                &f32_slice_to_bytes(&w34),
                &f32_slice_to_bytes(&a4),
                &f32_slice_to_bytes(&bias3),
            ],
        )
        .expect("metal matvec"),
    );
    let mv_expected: Vec<f32> = (0..3)
        .map(|o| (0..4).map(|k| w34[o * 4 + k] * a4[k]).sum::<f32>() + bias3[o])
        .collect();
    assert_close(&mv_out, &mv_expected, 1e-4, "metal matvec");

    let a23: [f32; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let b34: [f32; 12] = [
        1.0, 0.0, 2.0, -1.0, 0.5, 1.0, 0.0, 2.0, -1.0, 0.5, 1.0, 0.0,
    ];
    let mm_out = bytes_to_f32_vec(
        &ctx.run_kernel(
            &kernels[2],
            &[&f32_slice_to_bytes(&a23), &f32_slice_to_bytes(&b34)],
        )
        .expect("metal matmul"),
    );
    let mut mm_expected = Vec::with_capacity(8);
    for i in 0..2 {
        for j in 0..4 {
            let s: f32 = (0..3).map(|k| a23[i * 3 + k] * b34[k * 4 + j]).sum();
            mm_expected.push(s);
        }
    }
    assert_close(&mm_out, &mm_expected, 1e-4, "metal matmul");
}

fn metal_combined_msl_library_compiles_once_and_runs_all_kernels() {
    let kernels =
        emit_gpu_msl_kernels(MSL_MATMUL_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 3);
    let pairs: Vec<(&str, &str)> = kernels
        .iter()
        .map(|k| (k.entry_point(), k.source()))
        .collect();
    let (combined_src, entries) = smith::target::combine_msl_kernels(&pairs);
    assert_eq!(entries, vec!["k_0", "k_1", "k_2"]);
    assert_eq!(
        combined_src.matches("#include <metal_stdlib>").count(),
        1,
        "combined MSL library must include <metal_stdlib> exactly once"
    );
    assert_eq!(
        combined_src
            .matches("#include <metal_simdgroup_matrix>")
            .count(),
        1,
        "combined MSL library must include <metal_simdgroup_matrix> once when GEMM is present"
    );
    assert_eq!(
        combined_src.matches("using namespace metal;").count(),
        1,
        "combined MSL library must emit `using namespace metal;` exactly once"
    );

    let Some(mut ctx) = MetalContext::new() else {
        eprintln!(
            "skipping live Metal execution in metal_combined_msl_library_compiles_once_and_runs_all_kernels: no Metal device available"
        );
        return;
    };
    let entry_specs: Vec<(&str, u32)> = entries
        .iter()
        .zip(kernels.iter())
        .map(|(e, k)| (e.as_str(), k.binding_count()))
        .collect();
    let pipes = ctx
        .compile_pipelines_from_source(&combined_src, &entry_specs)
        .expect("compile combined MSL library once");
    assert_eq!(pipes.len(), 3);

    // Run kernel 0 (dot) and kernel 2 (tiled GEMM matmul) from the single combined library.
    let a4 = [1.0f32, 2.0, 3.0, 4.0];
    let b4 = [0.5f32, 1.5, 2.5, 3.5];
    let buf_a4 = ctx.upload(&f32_slice_to_bytes(&a4)).expect("upload a4");
    let buf_b4 = ctx.upload(&f32_slice_to_bytes(&b4)).expect("upload b4");
    let mut dot_out_buf = ctx.alloc_buffer(4).expect("alloc dot out");
    ctx.dispatch(
        &pipes[0],
        &[&buf_a4, &buf_b4],
        &mut dot_out_buf,
        kernels[0].dispatch_groups(),
        (
            kernels[0].spec.local_size[0],
            kernels[0].spec.local_size[1],
            kernels[0].spec.local_size[2],
        ),
    )
    .expect("dispatch dot from combined library");
    let dot_out = bytes_to_f32_vec(&ctx.download(&dot_out_buf).expect("download dot"));
    assert_close(&dot_out, &[25.0], 1e-4, "combined library dot");

    let a23: [f32; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let b34: [f32; 12] = [
        1.0, 0.0, 2.0, -1.0, 0.5, 1.0, 0.0, 2.0, -1.0, 0.5, 1.0, 0.0,
    ];
    let buf_a23 = ctx.upload(&f32_slice_to_bytes(&a23)).expect("upload a23");
    let buf_b34 = ctx.upload(&f32_slice_to_bytes(&b34)).expect("upload b34");
    let mut mm_out_buf = ctx.alloc_buffer(8 * 4).expect("alloc mm out");
    ctx.dispatch(
        &pipes[2],
        &[&buf_a23, &buf_b34],
        &mut mm_out_buf,
        kernels[2].dispatch_groups(),
        (
            kernels[2].spec.local_size[0],
            kernels[2].spec.local_size[1],
            kernels[2].spec.local_size[2],
        ),
    )
    .expect("dispatch matmul from combined library");
    let mm_out = bytes_to_f32_vec(&ctx.download(&mm_out_buf).expect("download mm"));
    let mut mm_expected = Vec::with_capacity(8);
    for i in 0..2 {
        for j in 0..4 {
            let s: f32 = (0..3).map(|k| a23[i * 3 + k] * b34[k * 4 + j]).sum();
            mm_expected.push(s);
        }
    }
    assert_close(&mm_out, &mm_expected, 1e-4, "combined library matmul");
}

fn metal_buffer_pool_reuses_size_classes_and_evicts_lru() {
    let Some(mut ctx) = MetalContext::new() else {
        return;
    };

    let source = r#"fn scale_add(xs: [8]f32) -> [8]f32 <Gpu> {
  with device(gpu)
  for i { xs[i] * 2.0 + 3.0 }
}

fn main() <Gpu> {
  xs: [8]f32 = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]
  _ = scale_add(xs)
}
"#;
    let kernels = emit_gpu_msl_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let pipe = ctx
        .compile_pipeline(&kernels[0])
        .expect("compile scale_add Metal pipeline");
    let tpg = (
        kernels[0].spec.local_size[0],
        kernels[0].spec.local_size[1],
        kernels[0].spec.local_size[2],
    );

    // 1. Batched dispatch safety + zero steady-state driver allocations:
    //    buffers freed while a batch is open stay in `pending_free` until `flush()`
    //    (never handed to a host `upload` while in flight).
    let mut allocs_after_warmup = 0usize;
    for step in 0..48usize {
        let base = step as f32;
        let xs: Vec<f32> = (0..8).map(|i| base + i as f32).collect();
        let expected: Vec<f32> = xs.iter().map(|&x| x * 2.0 + 3.0).collect();

        let in_buf = ctx.upload(&f32_slice_to_bytes(&xs)).expect("upload xs");
        let mut out_buf = ctx
            .alloc_gpu_output_buffer(8 * 4)
            .expect("alloc gpu output");
        ctx.dispatch_batched(&pipe, &[&in_buf], &mut out_buf, kernels[0].dispatch_groups(), tpg)
            .expect("dispatch_batched scale_add");
        // Freeing `in_buf` while the batch is open must defer it to `pending_free`.
        ctx.destroy_buffer(in_buf);
        assert!(
            ctx.pending_free_count() >= 1,
            "freed input buffer during open batch must stay in pending_free until flush"
        );

        let got = bytes_to_f32_vec(&ctx.download(&out_buf).expect("download out"));
        assert_eq!(
            ctx.pending_free_count(),
            0,
            "download flushes batch and drains pending_free into ready pool"
        );
        assert_close(&got, &expected, 1e-5, "metal pooled hot loop");
        ctx.destroy_buffer(out_buf);

        if step == 1 {
            allocs_after_warmup = ctx.driver_alloc_count();
        }
    }
    assert_eq!(
        ctx.driver_alloc_count(),
        allocs_after_warmup,
        "steady-state hot loop must reuse pooled Metal buffers with zero new driver allocations"
    );
    assert!(
        ctx.pool_hit_count() >= 90,
        "expected >= 90 pool hits across 48 iterations, got {}",
        ctx.pool_hit_count()
    );
    ctx.destroy_pipeline(pipe);

    // 2. Size-class reuse: 16 B and 200 B share the 256-byte size class.
    let before = ctx.driver_alloc_count();
    let b1 = ctx.upload(&[1u8; 16]).expect("upload 16B");
    assert_eq!(b1.byte_len(), 16);
    ctx.destroy_buffer(b1);
    let b2 = ctx.upload(&[2u8; 200]).expect("upload 200B");
    assert_eq!(b2.byte_len(), 200);
    assert_eq!(ctx.download(&b2).expect("download 200B"), vec![2u8; 200]);
    ctx.destroy_buffer(b2);
    assert_eq!(
        ctx.driver_alloc_count(),
        before,
        "different sizes within the 256-byte size class must reuse the pooled Metal buffer"
    );

    // 3. Bounded pool + LRU eviction: cap to 4 entries and 2048 bytes total.
    ctx.set_pool_limits(4, 2048);
    assert!(ctx.pooled_buffer_count() <= 4);
    assert!(ctx.pooled_bytes() <= 2048);

    for i in 0..8usize {
        let len = if i % 2 == 0 { 512 } else { 1024 };
        let buf = ctx.alloc_buffer(len).expect("alloc bounded");
        ctx.destroy_buffer(buf);
        assert!(ctx.pooled_buffer_count() <= 4);
        assert!(ctx.pooled_bytes() <= 2048);
    }

    // Oversized buffer (> max_bytes) is released immediately without evicting pooled entries.
    let count_before_huge = ctx.pooled_buffer_count();
    let bytes_before_huge = ctx.pooled_bytes();
    let huge = ctx.alloc_buffer(4096).expect("alloc oversized");
    ctx.destroy_buffer(huge);
    assert_eq!(ctx.pooled_buffer_count(), count_before_huge);
    assert_eq!(ctx.pooled_bytes(), bytes_before_huge);
}

