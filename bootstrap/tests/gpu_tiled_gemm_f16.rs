//! Tiled GEMM (Metal `simdgroup_matrix` & Vulkan `Workgroup` shared memory),
//! `std.nn.Linear` forward + `grad` in `with device(gpu)`, and `f16` GPU
//! buffer/compute storage tests.

use smith::target::Target;
use smith::target::metal::MetalContext;
use smith::target::msl;
use smith::target::spirv::{
    self, BufferBinding, ElementType, GEMM_TILE, GemmSpec, KernelSpec, ReductionKind,
};
use smith::target::vulkan::VulkanContext;
use smith::{check, compile, emit_gpu_kernels, emit_gpu_msl_kernels, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "msl_tiled_gemm_simdgroup_matrix_and_f16_validate",
        msl_tiled_gemm_simdgroup_matrix_and_f16_validate,
    ),
    (
        "spirv_tiled_gemm_workgroup_barrier_and_f16_validate",
        spirv_tiled_gemm_workgroup_barrier_and_f16_validate,
    ),
    (
        "std_nn_linear_forward_and_grad_in_gpu_device",
        std_nn_linear_forward_and_grad_in_gpu_device,
    ),
    (
        "std_gpu_f16_conversion_and_half_buffer_roundtrip",
        std_gpu_f16_conversion_and_half_buffer_roundtrip,
    ),
    (
        "gemm_f16_run_f16_keeps_half_buffer_resident_without_mid_loop_download",
        gemm_f16_run_f16_keeps_half_buffer_resident_without_mid_loop_download,
    ),
    (
        "gemm_f32_gpu_keeps_both_operands_resident_via_gpu_read",
        gemm_f32_gpu_keeps_both_operands_resident_via_gpu_read,
    ),
    (
        "gpu_read_borrowed_handle_guarded_to_direct_immutable_define",
        gpu_read_borrowed_handle_guarded_to_direct_immutable_define,
    ),
    (
        "gpu_run_f16_materializes_borrowed_gpu_read_as_next",
        gpu_run_f16_materializes_borrowed_gpu_read_as_next,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "gpu_tiled_gemm_aligned_and_non_aligned_match_cpu",
        gpu_tiled_gemm_aligned_and_non_aligned_match_cpu,
    ),
    (
        "metal_tiered_gemm_tiles_and_batched_dispatch_match_cpu",
        metal_tiered_gemm_tiles_and_batched_dispatch_match_cpu,
    ),
    (
        "native_run_f16_half_buffer_gemm_matches_cpu",
        native_run_f16_half_buffer_gemm_matches_cpu,
    ),
];

const TILED_GEMM_PATTERNS_SOURCE: &str = r#"fn gemm_32(a: [32, 32]f32, b: [32, 32]f32) -> [32, 32]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_linear_bt_bias(x: [13, 29]f32, w: [17, 29]f32, bias: [17]f32) -> [13, 17]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { x[i, k] * w[j, k] }) + bias[j] }
}

fn gemm_thin(a: [1, 16]f32, b: [16, 8]f32) -> [1, 8]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_batched(a: [2, 5, 7]f32, b: [2, 7, 3]f32) -> [2, 5, 3]f32 <Gpu> {
  with device(gpu)
  for b_i, i, j { sum(for k { a[b_i, i, k] * b[b_i, k, j] }) }
}

fn main() <Gpu> {
  a32: [32, 32]f32 = for i, j { float(i + j) * 0.01 }
  b32: [32, 32]f32 = for i, j { float(i - j) * 0.01 }
  x13: [13, 29]f32 = for i, j { float(i + j) * 0.02 }
  w17: [17, 29]f32 = for i, j { float(i - j) * 0.02 }
  bias17: [17]f32 = for j { float(j) * 0.1 }
  a1: [1, 16]f32 = for i, j { float(i + j) }
  b16: [16, 8]f32 = for i, j { float(i + j) * 0.1 }
  ab: [2, 5, 7]f32 = for b_i, i, j { float(b_i + i + j) * 0.1 }
  bb: [2, 7, 3]f32 = for b_i, i, j { float(b_i + i - j) * 0.1 }
  _ = gemm_32(a32, b32)
  _ = gemm_linear_bt_bias(x13, w17, bias17)
  _ = gemm_thin(a1, b16)
  _ = gemm_batched(ab, bb)
}
"#;

fn make_f16_gemm_spec(m: u32, n: u32, k: u32, b_trans: bool) -> KernelSpec {
    let dummy_fn = scalar::Function {
        name: "f16_gemm".to_string(),
        types: vec![scalar::Type::Int(scalar::Bits::B32)],
        results: vec![scalar::Type::Float(scalar::FloatBits::F32)],
        blocks: vec![scalar::Block {
            params: vec![scalar::Value(0)],
            instructions: Vec::new(),
            end: scalar::End::Return(vec![scalar::Value(0)]),
        }],
        cold: false,
    };
    KernelSpec {
        name: "f16_gemm".to_string(),
        shape: vec![m, n],
        total_elements: m * n,
        dynamic_total_binding: None,
        local_size: [GEMM_TILE, GEMM_TILE, 1],
        inputs: vec![
            BufferBinding {
                binding: 0,
                name: "a".to_string(),
                element: ElementType::F16,
                len: m * k,
                shape: vec![m, k],
                writable: false,
            },
            BufferBinding {
                binding: 1,
                name: "b".to_string(),
                element: ElementType::F16,
                len: k * n,
                shape: if b_trans { vec![n, k] } else { vec![k, n] },
                writable: false,
            },
        ],
        output: BufferBinding {
            binding: 2,
            name: "out".to_string(),
            element: ElementType::F16,
            len: m * n,
            shape: vec![m, n],
            writable: true,
        },
        reduction: ReductionKind::None,
        gemm: Some(GemmSpec {
            batch: 1,
            m,
            n,
            k,
            a_input: 0,
            b_input: 1,
            a_trans: false,
            b_trans,
            a_batch_stride: 0,
            b_batch_stride: 0,
            bias_input: None,
        }),
        body: dummy_fn,
    }
}

fn f32_to_f16_bits(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;
    if exp == 255 {
        return if mant == 0 {
            sign | 0x7C00
        } else {
            sign | 0x7E00 | ((mant >> 13) as u16)
        };
    }
    if exp > 142 {
        return sign | 0x7C00;
    }
    if exp < 113 {
        if exp < 102 {
            return sign;
        }
        let full = mant | 0x0080_0000;
        let shift = (126 - exp) as u32;
        let mut h = full >> shift;
        let half_bit = 1u32 << (shift - 1);
        let rem = full & ((1u32 << shift) - 1);
        if rem > half_bit || (rem == half_bit && (h & 1) == 1) {
            h += 1;
        }
        return sign | (h as u16 & 0x7FFF);
    }
    let h_exp = (exp - 112) as u32;
    let h_mant = mant >> 13;
    let rem = mant & 0x1FFF;
    let mut base = (h_exp << 10) | h_mant;
    if rem > 0x1000 || (rem == 0x1000 && (h_mant & 1) == 1) {
        base += 1;
    }
    sign | (base as u16 & 0x7FFF)
}

fn f16_bits_to_f32(bits: u16) -> f32 {
    let b = u32::from(bits);
    let sign = (b & 0x8000) << 16;
    let exp = (b >> 10) & 0x1F;
    let mant = b & 0x03FF;
    let f_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 113u32;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x03FF) << 13)
        }
    } else if exp == 31 {
        sign | 0x7F80_0000 | (mant << 13)
    } else {
        sign | ((exp + 112) << 23) | (mant << 13)
    };
    f32::from_bits(f_bits)
}

fn f32_slice_to_bytes(xs: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(xs.len() * 4);
    for &x in xs {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn bytes_to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    assert_eq!(bytes.len() % 4, 0);
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn f16_slice_to_bytes(xs: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(xs.len() * 2);
    for &x in xs {
        out.extend_from_slice(&f32_to_f16_bits(x).to_le_bytes());
    }
    out
}

fn bytes_to_f16_as_f32_vec(bytes: &[u8]) -> Vec<f32> {
    assert_eq!(bytes.len() % 2, 0);
    bytes
        .chunks_exact(2)
        .map(|c| f16_bits_to_f32(u16::from_le_bytes([c[0], c[1]])))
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

fn make_f32_gemm_spec(m: u32, n: u32, k: u32, a_trans: bool, b_trans: bool) -> KernelSpec {
    let mut spec = make_f16_gemm_spec(m, n, k, b_trans);
    spec.name = format!("f32_gemm_{m}x{n}x{k}");
    spec.inputs[0].element = ElementType::F32;
    spec.inputs[0].shape = if a_trans { vec![k, m] } else { vec![m, k] };
    spec.inputs[1].element = ElementType::F32;
    spec.output.element = ElementType::F32;
    if let Some(ref mut g) = spec.gemm {
        g.a_trans = a_trans;
    }
    spec
}

fn msl_tiled_gemm_simdgroup_matrix_and_f16_validate() {
    let kernels = emit_gpu_msl_kernels(TILED_GEMM_PATTERNS_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 4, "expected 4 tiled GEMM MSL kernels");

    for k in &kernels {
        assert!(
            k.spec.gemm.is_some(),
            "expected GemmSpec for {}",
            k.spec.name
        );
        let summary = msl::validate_msl(k.source())
            .unwrap_or_else(|err| panic!("MSL validation failed for {}: {err}", k.spec.name));
        assert!(summary.is_tiled_gemm, "expected tiled GEMM summary");
        assert!(k.source().contains("#include <metal_simdgroup_matrix>"));
        assert!(k.source().contains("#ifndef SMITH_NO_SIMDGROUP_MATRIX"));
        assert!(k.source().contains("#else"));
        assert!(k.source().contains("simdgroup_float8x8"));
        assert!(k.source().contains("simdgroup_load("));
        assert!(k.source().contains("simdgroup_multiply_accumulate("));
        assert!(k.source().contains("simdgroup_store("));
        assert!(k.source().contains("threadgroup float tile_a[256];"));
        assert_eq!(k.threads_per_threadgroup(), (128, 1, 1));
    }

    // 32x32 @ 32x32 -> 16x16 tile -> 2x2x1 threadgroups.
    assert_eq!(kernels[0].dispatch_groups(), (2, 2, 1));
    // 13x29 @ 17x29^T + bias -> 2x1x1 threadgroups, transposed B, fused bias, bounds guards.
    let bt_gemm = kernels[1].spec.gemm.as_ref().expect("gemm");
    assert!(bt_gemm.b_trans && !bt_gemm.a_trans && bt_gemm.bias_input.is_some());
    assert_eq!(kernels[1].dispatch_groups(), (2, 1, 1));
    assert!(kernels[1].source().contains("r < 13u && k_a < 29u"));
    assert!(kernels[1].source().contains("if (r < 13u && c < 17u)"));
    // 1x16 @ 16x8 -> 1x1x1 threadgroup, bounds guards.
    assert_eq!(kernels[2].dispatch_groups(), (1, 1, 1));
    assert!(kernels[2].source().contains("if (r < 1u && c < 8u)"));
    // Batched [2, 5, 7] @ [2, 7, 3] -> 1x1x2 threadgroups.
    assert_eq!(kernels[3].dispatch_groups(), (1, 1, 2));

    // Medium tier (64..127): 32x32 threadgroup tile with 2x2 simdgroup_float8x8 accumulators.
    let med_spec = make_f32_gemm_spec(65, 65, 65, false, false);
    let med_msl = msl::emit_kernel(&med_spec).expect("emit 65x65x65 MSL");
    let med_summary = msl::validate_msl(med_msl.source()).expect("validate 65x65x65 MSL");
    assert!(med_summary.is_tiled_gemm);
    assert_eq!(med_msl.dispatch_groups(), (3, 3, 1));
    assert_eq!(med_msl.threads_per_threadgroup(), (128, 1, 1));
    assert!(med_msl.source().contains("threadgroup float tile_a[640];"));
    assert!(med_msl.source().contains("threadgroup float tile_b[576];"));
    assert!(med_msl.source().contains("acc_1_1"));
    assert!(med_msl.source().contains("float s_acc[8];"));

    // Large tier (>= 128): 64x64 threadgroup tile, BK=16, 4 simdgroups (128 threads),
    // 4x4 = 16 simdgroup_float8x8 accumulators per simdgroup, double-buffered with
    // L2 threadgroup swizzling, branch-free aligned interior fast path, register
    // prefetch, and vectorized float4 global loads + threadgroup stores.
    let big_spec = make_f32_gemm_spec(256, 256, 256, false, false);
    let big_msl = msl::emit_kernel(&big_spec).expect("emit 256x256x256 MSL");
    let big_summary = msl::validate_msl(big_msl.source()).expect("validate 256x256x256 MSL");
    assert!(big_summary.is_tiled_gemm);
    assert_eq!(big_msl.dispatch_groups(), (4, 4, 1));
    assert_eq!(big_msl.threads_per_threadgroup(), (128, 1, 1));
    assert!(big_msl.source().contains("threadgroup float tile_a[2][1280];"));
    assert!(big_msl.source().contains("threadgroup float tile_b[2][1088];"));
    assert!(big_msl.source().contains("if (sg_id < 4u) {"));
    assert!(big_msl.source().contains("acc_3_3"));
    assert!(!big_msl.source().contains("acc_4_0"));
    assert!(big_msl.source().contains("float s_acc[32];"));
    // Compile-time aligned fast path: no runtime `full_tile` branch or `_store_subtile`.
    assert!(!big_msl.source().contains("full_tile"));
    assert!(!big_msl.source().contains("_store_subtile"));
    // L2 swizzling enabled for 4x4 grid, register prefetch + vectorized threadgroup stores.
    assert!(big_msl.source().contains("const uint swizzled_y ="));
    assert!(big_msl.source().contains("const uint swizzled_x ="));
    assert!(big_msl.source().contains("float4 a_pf0 = *(device const float4*)(in_buf_0"));
    assert!(big_msl.source().contains("float4 b_pf0 = *(device const float4*)(in_buf_1"));
    assert!(big_msl.source().contains("*(threadgroup float4*)(tile_a["));
    assert!(big_msl.source().contains("*(threadgroup float4*)(tile_b["));
    assert!(
        big_msl
            .source()
            .contains("const float4 av = *(device const float4*)(in_buf_0")
    );
    assert!(
        big_msl
            .source()
            .contains("const float4 bv = *(device const float4*)(in_buf_1")
    );

    // 1024x1024 and 2048x2048 aligned GEMMs also get L2 swizzling + branch-free fast path.
    for dim in [1024u32, 2048u32] {
        let spec = make_f32_gemm_spec(dim, dim, dim, false, false);
        let k = msl::emit_kernel(&spec).expect("emit large aligned MSL");
        assert!(msl::validate_msl(k.source()).is_ok());
        assert!(!k.source().contains("full_tile"));
        assert!(k.source().contains("const uint swizzled_y ="));
        assert!(k.source().contains("float4 a_pf0 ="));
    }

    // Non-multiple-of-8 grid_y (576x320 -> 5x9 grid) emits partial-strip `min(8u, 9u - first_m)`.
    let non_mult_spec = make_f32_gemm_spec(576, 320, 64, false, false);
    let non_mult_msl = msl::emit_kernel(&non_mult_spec).expect("emit 576x320x64 MSL");
    assert!(msl::validate_msl(non_mult_msl.source()).is_ok());
    assert_eq!(non_mult_msl.dispatch_groups(), (5, 9, 1));
    assert!(
        non_mult_msl
            .source()
            .contains("const uint cur_group_m = min(8u, 9u - first_m);")
    );

    // Verify L2 swizzle is a strict bijection over [0, grid_x) x [0, grid_y)
    // across exact multiples and non-multiples of GROUP_M = 8.
    for (gx, gy) in [
        (1u32, 1u32),
        (2, 2),
        (3, 5),
        (4, 4),
        (4, 5),
        (5, 7),
        (5, 9),
        (7, 11),
        (6, 13),
        (9, 17),
        (16, 16),
        (32, 32),
    ] {
        let mut seen = vec![false; (gx * gy) as usize];
        for ty in 0..gy {
            for tx in 0..gx {
                let (sx, sy) = msl::swizzle_gemm_threadgroup(tx, ty, gx, gy);
                assert!(
                    sx < gx && sy < gy,
                    "swizzle({tx}, {ty}, {gx}, {gy}) = ({sx}, {sy}) out of bounds"
                );
                let idx = (sy * gx + sx) as usize;
                assert!(
                    !seen[idx],
                    "swizzle({tx}, {ty}, {gx}, {gy}) collided at ({sx}, {sy})"
                );
                seen[idx] = true;
            }
        }
        assert!(
            seen.into_iter().all(|v| v),
            "swizzle for grid ({gx}, {gy}) missed coordinates"
        );
    }

    // Transposed aligned 64x64 still uses float4 loads (no swizzle for 2x2 grid);
    // unaligned shapes keep `full_tile` runtime guards and scalar edge loads.
    let big_tt = make_f32_gemm_spec(128, 128, 64, true, true);
    let big_tt_msl = msl::emit_kernel(&big_tt).expect("emit 128x128x64 TT MSL");
    assert!(msl::validate_msl(big_tt_msl.source()).is_ok());
    assert!(!big_tt_msl.source().contains("swizzled_y"));
    assert!(!big_tt_msl.source().contains("full_tile"));
    assert!(
        big_tt_msl
            .source()
            .contains("const float4 av = *(device const float4*)(in_buf_0")
    );
    assert!(
        big_tt_msl
            .source()
            .contains("const float4 bv = *(device const float4*)(in_buf_1")
    );
    let unaligned_big = make_f32_gemm_spec(129, 129, 65, false, false);
    let unaligned_msl = msl::emit_kernel(&unaligned_big).expect("emit 129x129x65 MSL");
    assert!(msl::validate_msl(unaligned_msl.source()).is_ok());
    assert!(unaligned_msl.source().contains("if (full_tile) {"));
    assert!(!unaligned_msl.source().contains("float4"));

    // Native half-precision (`threadgroup half` + `simdgroup_half8x8` loads with
    // `simdgroup_float8x8` `f32` accumulation) across all 3 tile tiers (16x16,
    // 32x32, 64x64) and Intel `#else` scalar fallback.
    for (m, n, k, tile_a_decl, tile_b_decl, stage_elems, threads, acc_name, expect_half4) in [
        (
            13u32,
            17u32,
            29u32,
            "threadgroup half tile_a[256];",
            "threadgroup half tile_b[256];",
            256u32,
            128u32,
            "acc_0_0",
            false,
        ),
        (
            65,
            65,
            65,
            "threadgroup half tile_a[768];",
            "threadgroup half tile_b[640];",
            256,
            128,
            "acc_1_1",
            false,
        ),
        (
            128,
            128,
            128,
            "threadgroup half tile_a[2][1536];",
            "threadgroup half tile_b[2][1152];",
            256,
            128,
            "acc_3_3",
            true,
        ),
    ] {
        let f16_spec = make_f16_gemm_spec(m, n, k, m == 13);
        let f16_msl = msl::emit_kernel(&f16_spec).expect("emit f16 tiled GEMM MSL");
        let f16_summary =
            msl::validate_msl(f16_msl.source()).expect("validate f16 tiled GEMM MSL");
        assert!(f16_summary.is_tiled_gemm);
        assert_eq!(f16_msl.threads_per_threadgroup(), (threads, 1, 1));
        let src = f16_msl.source();
        assert!(src.contains("device const half* in_buf_0"));
        assert!(src.contains("device const half* in_buf_1"));
        assert!(src.contains("device half* out_buf"));
        assert!(
            src.contains(tile_a_decl),
            "expected `{tile_a_decl}` for {m}x{n}x{k}:\n{src}"
        );
        assert!(
            src.contains(tile_b_decl),
            "expected `{tile_b_decl}` for {m}x{n}x{k}:\n{src}"
        );
        assert!(src.contains(&format!("threadgroup float sg_stage[{stage_elems}];")));
        assert!(src.contains("simdgroup_half8x8 a_0;"));
        assert!(src.contains("simdgroup_half8x8 b_0;"));
        assert!(src.contains(&format!("simdgroup_float8x8 {acc_name}")));
        assert_eq!(
            src.contains("half(0.0f)"),
            !expect_half4,
            "unexpected zero-pad half(0.0f) presence for {m}x{n}x{k}"
        );
        assert!(src.contains("half(val)"));
        assert_eq!(
            src.contains("const half4 av = *(device const half4*)("),
            expect_half4,
            "unexpected half4 load presence for {m}x{n}x{k}"
        );
        assert!(
            src.contains("acc_p += float(tile_a["),
            "expected Intel #else scalar f32-widened fallback for {m}x{n}x{k}"
        );
    }

    // Mixed F16 x F32 inputs fall back cleanly to `threadgroup float` + `simdgroup_float8x8`.
    let mut mixed_spec = make_f16_gemm_spec(64, 64, 64, false);
    mixed_spec.inputs[1].element = ElementType::F32;
    let mixed_msl = msl::emit_kernel(&mixed_spec).expect("emit mixed f16/f32 GEMM MSL");
    let mixed_summary =
        msl::validate_msl(mixed_msl.source()).expect("validate mixed f16/f32 GEMM MSL");
    assert!(mixed_summary.is_tiled_gemm);
    assert!(mixed_msl.source().contains("threadgroup float tile_a[640];"));
    assert!(mixed_msl.source().contains("simdgroup_float8x8 a_0;"));
    assert!(!mixed_msl.source().contains("simdgroup_half8x8"));
}

fn spirv_tiled_gemm_workgroup_barrier_and_f16_validate() {
    let kernels = emit_gpu_kernels(TILED_GEMM_PATTERNS_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(kernels.len(), 4, "expected 4 tiled GEMM SPIR-V kernels");

    for k in &kernels {
        assert!(k.spec.gemm.is_some());
        let summary = spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("SPIR-V validation failed for {}: {err}", k.spec.name));
        assert_eq!(summary.entry_point, "main");
        // Check that OpControlBarrier (opcode 224) is emitted for workgroup tile sync.
        let mut has_barrier = false;
        let mut i = 5;
        while i < k.words.len() {
            let w = k.words[i];
            let wc = (w >> 16) as usize;
            let op = (w & 0xFFFF) as u16;
            if op == 224 {
                has_barrier = true;
                break;
            }
            i += wc.max(1);
        }
        assert!(
            has_barrier,
            "expected OpControlBarrier in tiled GEMM SPIR-V for {}",
            k.spec.name
        );
    }

    assert_eq!(kernels[0].dispatch_groups(), (2, 2, 1));
    assert_eq!(kernels[1].dispatch_groups(), (2, 1, 1));
    assert_eq!(kernels[2].dispatch_groups(), (1, 1, 1));
    assert_eq!(kernels[3].dispatch_groups(), (1, 1, 2));

    // Half-precision (`f16`) SPIR-V tiled GEMM with `f32` accumulation.
    let f16_spec = make_f16_gemm_spec(13, 17, 29, true);
    let f16_spv = spirv::emit_kernel(&f16_spec).expect("emit f16 tiled GEMM SPIR-V");
    let f16_summary = spirv::validate_spirv(&f16_spv.words).expect("validate f16 SPIR-V");
    assert!(f16_spv.uses_f16());
    assert!(f16_summary.capabilities.contains(&9)); // Float16
    assert!(f16_summary.capabilities.contains(&4433)); // StorageBuffer16BitAccess
}

fn std_nn_linear_forward_and_grad_in_gpu_device() {
    let source = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)
use std.gpu
use std.nn (mse)
use std.nn.linear (Linear)

fn linear_loss(layer: Linear[4, 3], x: [4]f32, target: [3]f32) -> f32 {
  pred = layer(x)
  mse(pred, target)
}

fn forward_gpu(layer: Linear[4, 3], x: [4]f32) -> [3]f32 <Gpu> {
  with device(gpu)
  layer(x)
}

fn grad_gpu(layer: Linear[4, 3], x: [4]f32, target: [3]f32) -> Linear[4, 3] <Gpu> {
  with device(gpu)
  (_, dl) = value_and_grad(layer) { m -> linear_loss(m, x, target) }
  dl
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  layer: Linear[4, 3] = Linear(
    weight: [
      [0.5, -0.25, 0.75, 0.1],
      [-0.4, 0.6, 0.2, -0.3],
      [0.25, 0.25, -0.5, 0.8],
    ],
    bias: [0.1, -0.2, 0.3],
  )
  x: [4]f32 = [1.0, -2.0, 0.5, 3.0]
  target: [3]f32 = [1.0, 0.0, -1.0]

  y_cpu = layer(x)
  y_gpu = forward_gpu(layer, x)
  (_, dl_cpu) = value_and_grad(layer) { m -> linear_loss(m, x, target) }
  dl_gpu = grad_gpu(layer, x, target)

  dw_gpu = dl_gpu.weight
  dw_cpu = dl_cpu.weight
  db_gpu = dl_gpu.bias
  db_cpu = dl_cpu.bias
  diff_y = sum(for i { (y_gpu[i] - y_cpu[i]) * (y_gpu[i] - y_cpu[i]) })
  diff_w = sum(for r, c { (dw_gpu[r, c] - dw_cpu[r, c]) * (dw_gpu[r, c] - dw_cpu[r, c]) })
  diff_b = sum(for r { (db_gpu[r] - db_cpu[r]) * (db_gpu[r] - db_cpu[r]) })
  print("{diff_y} {diff_w} {diff_b}")
}
"#;
    // Verify GPU kernels are extracted for `std.nn.linear` inside `with device(gpu)`.
    let kernels = emit_gpu_kernels(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        !kernels.is_empty(),
        "expected GPU kernels to be extracted for std.nn.Linear inside with device(gpu)"
    );
    for k in &kernels {
        spirv::validate_spirv(&k.words)
            .unwrap_or_else(|err| panic!("SPIR-V validation failed: {err}"));
    }

    // Verify forward & grad parity in evaluator.
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let run = scalar::run(&program);
    assert_eq!(run.status, 0, "std.nn.Linear GPU test failed");
    let text = String::from_utf8(run.stdout).expect("utf8");
    let diffs: Vec<f32> = text
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("float"))
        .collect();
    assert_eq!(diffs.len(), 3);
    assert_close(&diffs, &[0.0, 0.0, 0.0], 1e-6, "std.nn.Linear GPU vs CPU");
}

fn std_gpu_f16_conversion_and_half_buffer_roundtrip() {
    let source = r#"use std.console (Console, print)
use std.gpu

fn main() <Console, Alloc> {
  with gpu.cpu()
  // Exact binary16 bit-pattern checks for special & normal values.
  b_zero = gpu.f32_to_f16(0.0)
  b_one = gpu.f32_to_f16(1.0)
  b_neg_two = gpu.f32_to_f16(-2.0)
  b_half = gpu.f32_to_f16(0.5)
  r_one = gpu.f16_to_f32(b_one)
  r_neg_two = gpu.f16_to_f32(b_neg_two)
  r_sub = gpu.f16_to_f32(1)
  print("{b_zero} {b_one} {b_neg_two} {b_half}")
  print("{r_one} {r_neg_two} {r_sub}")

  // HalfBuffer upload, multi-step f32-accumulated compute, and download.
  init: [4]f32 = [1.5, -2.25, 0.5, 4.0]
  mut buf: gpu.HalfBuffer[[4]u16] = gpu.upload_f16(init)
  mut last_sum: f32 = 0.0
  loop _step in 0..2 {
    last_sum = gpu.run_f16(mut buf) { xs ->
      next: [4]f32 = for i { xs[i] * 0.5 + 1.0 }
      (next, sum(next))
    }
  }
  res = gpu.download_f16(take buf)
  print("{res[0]} {res[1]} {res[2]} {res[3]} {last_sum}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let run = scalar::run(&program);
    assert_eq!(run.status, 0, "f16 HalfBuffer test failed");
    let text = String::from_utf8(run.stdout).expect("utf8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "unexpected output:\n{text}");
    // 0.0 -> 0x0000 (0), 1.0 -> 0x3C00 (15360), -2.0 -> 0xC000 (49152), 0.5 -> 0x3800 (14336)
    assert_eq!(lines[0], "0 15360 49152 14336");

    let vals1: Vec<f32> = lines[1]
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("float"))
        .collect();
    assert_close(
        &vals1,
        &[1.0, -2.0, 2.0f32.powi(-24)],
        1e-9,
        "f16_to_f32 scalar",
    );

    // Step 1: [1.75, -0.125, 1.25, 3.0]
    // Step 2: [1.875, 0.9375, 1.625, 2.5], sum = 6.9375
    let vals2: Vec<f32> = lines[2]
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("float"))
        .collect();
    assert_close(
        &vals2,
        &[1.875, 0.9375, 1.625, 2.5, 6.9375],
        1e-3,
        "HalfBuffer roundtrip",
    );

    // HalfBuffer is `without Copy` and must refuse duplication at compile time.
    let bad_copy = r#"use std.gpu

fn dup(xs: [4]f32) -> (gpu.HalfBuffer[[4]u16], gpu.HalfBuffer[[4]u16]) <Gpu> {
  b = gpu.upload_f16(xs)
  (b, b)
}
"#;
    assert!(
        check(bad_copy.as_bytes()).is_err(),
        "duplicating gpu.HalfBuffer must be refused (without Copy)"
    );
}

fn gemm_f16_run_f16_keeps_half_buffer_resident_without_mid_loop_download() {
    let bench_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../measure/ml/smith/gemm_f16_gpu.smith");
    let source = std::fs::read(&bench_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", bench_path.display()));

    // 1. MSL kernels extracted from gemm_f16_gpu.smith must be native f16 tiled GEMM
    //    using `threadgroup half` and `simdgroup_half8x8` with `simdgroup_float8x8` acc.
    let msl_kernels = emit_gpu_msl_kernels(&source).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        msl_kernels.len() >= 3,
        "expected >= 3 tiled f16 GEMM kernels in gemm_f16_gpu.smith, got {}",
        msl_kernels.len()
    );
    for k in &msl_kernels {
        let g = k
            .spec
            .gemm
            .as_ref()
            .unwrap_or_else(|| panic!("expected tiled GemmSpec for {}", k.spec.name));
        assert_eq!(k.spec.inputs[g.a_input].element, ElementType::F16);
        assert_eq!(k.spec.inputs[g.b_input].element, ElementType::F16);
        assert_eq!(k.spec.output.element, ElementType::F16);
        let summary = msl::validate_msl(k.source()).expect("validate gemm_f16 MSL");
        assert!(summary.is_tiled_gemm);
        assert!(k.source().contains("threadgroup half tile_a[2][1536];"));
        assert!(k.source().contains("simdgroup_half8x8 a_0;"));
        assert!(k.source().contains("simdgroup_float8x8 acc_3_3"));
        assert!(
            k.source()
                .contains("const half4 av = *(device const half4*)(")
        );
    }

    // 2. Lowered scalar IR for `run_bench` must not emit `GpuUpload` or `GpuDownload`
    //    inside the pipelined `run_f16` loop (only 2 initial `upload_f16`, 2 `download_f16`,
    //    and 2 `c[0, 0]` readbacks for warmup + final step).
    let program = lower(&source).unwrap_or_else(|e| panic!("{e:?}"));
    let run_bench = program
        .functions
        .iter()
        .find(|f| f.name.contains("run_bench"))
        .expect("run_bench function in scalar IR");
    let mut uploads = 0usize;
    let mut downloads = 0usize;
    let mut dispatches = 0usize;
    for blk in &run_bench.blocks {
        for inst in &blk.instructions {
            if let scalar::Op::Call { function, .. } = &inst.op {
                let callee = &program.functions[*function].name;
                if callee == "<gpu_upload>" {
                    uploads += 1;
                } else if callee == "<gpu_download>" {
                    downloads += 1;
                } else if callee == "<gpu_dispatch>" {
                    dispatches += 1;
                }
            }
        }
    }
    assert_eq!(
        uploads, 2,
        "expected only 2 GpuUpload calls (b_buf + a_buf, zero inside run_f16), got {uploads}"
    );
    // 4 host readbacks (b_buf, warm c[0,0], last c[0,0], final a_buf) + 3 cold `cpu_blk`
    // fallbacks (one per GpuDispatch, never taken when GpuDispatch succeeds on GPU).
    assert_eq!(
        downloads, 7,
        "expected 7 GpuDownload calls (4 host readbacks + 3 cold cpu_blk fallbacks, zero on pipelined GPU hot path), got {downloads}"
    );
    assert!(
        dispatches >= 3,
        "expected >= 3 GpuDispatch calls (warmup + loop + final), got {dispatches}"
    );
}

fn gemm_f32_gpu_keeps_both_operands_resident_via_gpu_read() {
    // 1. Verify `measure/ml/smith/gemm_f32_{64,256,1024,2048}_gpu.smith` keep BOTH
    //    `a_buf` and `b_buf` resident across `gpu.run` steps with zero per-step
    //    `GpuUpload` of `B` and emit valid double-buffered 64x64 MSL for >=128.
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for bench_name in [
        "gemm_f32_64_gpu.smith",
        "gemm_f32_256_gpu.smith",
        "gemm_f32_1024_gpu.smith",
        "gemm_f32_2048_gpu.smith",
    ] {
        let bench_path = manifest
            .parent()
            .expect("repo root")
            .join("measure/ml/smith")
            .join(bench_name);
        let source = std::fs::read_to_string(&bench_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", bench_path.display()));
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{bench_name}: {e:?}"));
        let run_bench = program
            .functions
            .iter()
            .find(|f| f.name.contains("run_bench"))
            .unwrap_or_else(|| panic!("{bench_name}: missing run_bench in scalar IR"));
        let mut uploads = 0usize;
        let mut dispatches = 0usize;
        for blk in &run_bench.blocks {
            for inst in &blk.instructions {
                if let scalar::Op::Call { function, .. } = &inst.op {
                    let callee = &program.functions[*function].name;
                    if callee == "<gpu_upload>" {
                        uploads += 1;
                    } else if callee == "<gpu_dispatch>" {
                        dispatches += 1;
                    }
                }
            }
        }
        assert_eq!(
            uploads, 2,
            "{bench_name}: expected exactly 2 GpuUpload calls (a_buf + b_buf, zero inside gpu.run), got {uploads}"
        );
        assert!(
            dispatches >= 3,
            "{bench_name}: expected >= 3 GpuDispatch calls (warmup + loop + final), got {dispatches}"
        );
    }

    // 2. Verify `gpu.read` semantics under `with gpu.cpu()` across `gpu.run`,
    //    `with device(gpu)`, outside device scope, and returning a borrowed
    //    `gpu.read` value as `next` in `gpu.run`.
    const DUAL_RESIDENT_SRC: &str = r#"use std.console (Console, print)
use std.gpu

fn check_dual_resident() -> (f32, f32, f32) {
  with gpu.cpu()
  a_init: [4, 4]f32 = for i, j { float(i * 4 + j + 1) * 0.25 }
  b_init: [4, 4]f32 = for i, j { float((i + j * 3) % 5 + 1) * 0.5 }
  mut a_buf = gpu.upload(a_init)
  b_buf = gpu.upload(b_init)

  v_run = gpu.run(mut a_buf) { a ->
    b = gpu.read(b_buf)
    c = for i, j { sum(for k { a[i, k] * b[k, j] }) }
    (a, c[1, 2])
  }

  v_dev = device(gpu) {
    b = gpu.read(b_buf)
    c = for i, j { sum(for k { a_init[i, k] * b[k, j] }) }
    c[1, 2]
  }

  // Returning a borrowed `gpu.read` buffer as `next` must copy cleanly without
  // aliasing or corrupting `b_buf`.
  _ = gpu.run(mut a_buf) { _a ->
    b = gpu.read(b_buf)
    (b, ())
  }
  b_peek = gpu.read(b_buf)
  a_final = gpu.download(take a_buf)
  _ = gpu.download(take b_buf)
  (v_run, v_dev, a_final[2, 3] - b_peek[2, 3])
}

fn main() <Console, Alloc> {
  (r0, r1, diff) = check_dual_resident()
  print("{r0} {r1} {diff}")
}
"#;
    let prog = lower(DUAL_RESIDENT_SRC.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let run = scalar::run(&prog);
    assert_eq!(run.status, 0, "dual-resident gpu.read check failed");
    let text = String::from_utf8(run.stdout).expect("utf8");
    let nums: Vec<f32> = text
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("float"))
        .collect();
    assert_eq!(nums.len(), 3, "unexpected output:\n{text}");
    assert!(
        (nums[0] - nums[1]).abs() < 1e-6 && nums[2].abs() < 1e-6,
        "expected exact match from dual-resident gpu.read check, got {nums:?}"
    );
}

fn gpu_read_borrowed_handle_guarded_to_direct_immutable_define() {
    const SRC: &str = r#"use std.console (Console, print)
use std.gpu

fn cond_and_non_binding_read(cond: bool) -> (f32, f32) <Gpu> {
  a_init: [4]f32 = for i { float(i + 1) }
  b_init: [4]f32 = for i { float(i + 1) * 2.0 }
  c_init: [4]f32 = for i { float(i + 1) * 100.0 }
  mut a_buf = gpu.upload(a_init)
  mut b_buf = gpu.upload(b_init)
  c_buf = gpu.upload(c_init)

  // Update `b_buf` on GPU so its device buffer diverges from `b_init`.
  _ = gpu.run(mut b_buf) { b ->
    next_b = for i { b[i] + 10.0 }
    (next_b, ())
  }

  // Conditional `gpu.read` is not a direct immutable `Stmt::Define` RHS, so
  // both branches must materialize via `<gpu_download>` rather than leaking a
  // borrowed handle for `c_buf` when `cond` is true.
  v_cond = gpu.run(mut a_buf) { a ->
    x = if cond { gpu.read(b_buf) } else { gpu.read(c_buf) }
    res = for i { a[i] + x[i] }
    (a, res[1])
  }

  // Non-binding `(a, gpu.read(b_buf))` must materialize `b_buf` rather than
  // returning stale host values.
  b_direct = gpu.run(mut a_buf) { a ->
    (a, gpu.read(b_buf))
  }

  _ = gpu.download(take a_buf)
  _ = gpu.download(take b_buf)
  _ = gpu.download(take c_buf)
  (v_cond, b_direct[1])
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  (t_cond, t_direct) = cond_and_non_binding_read(true)
  (f_cond, f_direct) = cond_and_non_binding_read(false)
  print("{t_cond} {t_direct} {f_cond} {f_direct}")
}
"#;
    let prog = lower(SRC.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let helper = prog
        .functions
        .iter()
        .find(|f| f.name.contains("cond_and_non_binding_read"))
        .expect("cond_and_non_binding_read function in scalar IR");
    let mut downloads = 0usize;
    for blk in &helper.blocks {
        for inst in &blk.instructions {
            if let scalar::Op::Call { function, .. } = &inst.op
                && prog.functions[*function].name == "<gpu_download>"
            {
                downloads += 1;
            }
        }
    }
    // 3 final `gpu.download(take ...)` + 2 conditional `gpu.read` peeks +
    // 1 non-binding `(a, gpu.read(b_buf))` peek + 1 `res[1]` readback +
    // cold cpu_blk fallbacks for the 2 GPU dispatches.
    assert!(
        downloads >= 7,
        "expected conditional and non-binding gpu.read calls to emit <gpu_download>, got {downloads}"
    );

    let run = scalar::run(&prog);
    assert_eq!(run.status, 0, "cond_and_non_binding_read failed");
    let text = String::from_utf8(run.stdout).expect("utf8");
    let nums: Vec<f32> = text
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("float"))
        .collect();
    // a[1] = 2.0, updated b[1] = 4.0 + 10.0 = 14.0, c[1] = 200.0
    assert_close(
        &nums,
        &[16.0, 14.0, 202.0, 14.0],
        1e-5,
        "conditional and non-binding gpu.read",
    );
}

fn gpu_run_f16_materializes_borrowed_gpu_read_as_next() {
    const SRC: &str = r#"use std.console (Console, print)
use std.gpu

fn copy_borrowed_into_f16() -> (f32, f32) <Gpu> {
  a_init: [4]f32 = for i { float(i + 1) }
  b_init: [4]f32 = for i { float(i + 1) * 2.0 }
  mut a_buf = gpu.upload_f16(a_init)
  mut b_buf = gpu.upload(b_init)

  // Update `b_buf` on GPU so its device buffer diverges from `b_init`.
  _ = gpu.run(mut b_buf) { b ->
    next_b = for i { b[i] + 10.0 }
    (next_b, ())
  }

  // Returning a borrowed `gpu.read(b_buf)` binding as `next` in `gpu.run_f16`
  // must materialize `b_buf` from device memory and upload into `a_buf` without
  // aliasing or freeing `b_buf`.
  _ = gpu.run_f16(mut a_buf) { _a ->
    b = gpu.read(b_buf)
    (b, 0.0)
  }

  a_final = gpu.download_f16(take a_buf)
  b_final = gpu.download(take b_buf)
  (a_final[1], b_final[1])
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  (a1, b1) = copy_borrowed_into_f16()
  print("{a1} {b1}")
}
"#;
    let prog = lower(SRC.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let helper = prog
        .functions
        .iter()
        .find(|f| f.name.contains("copy_borrowed_into_f16"))
        .expect("copy_borrowed_into_f16 function in scalar IR");
    let mut downloads = 0usize;
    for blk in &helper.blocks {
        for inst in &blk.instructions {
            if let scalar::Op::Call { function, .. } = &inst.op
                && prog.functions[*function].name == "<gpu_download>"
            {
                downloads += 1;
            }
        }
    }
    // 2 final downloads (`download_f16` + `download`) + 1 materialization peek
    // in `gpu_run_f16` + 1 cold cpu_blk fallback for the `gpu.run` dispatch.
    assert!(
        downloads >= 4,
        "expected gpu.run_f16 returning borrowed gpu.read to materialize via <gpu_download>, got {downloads}"
    );

    let run = scalar::run(&prog);
    assert_eq!(run.status, 0, "copy_borrowed_into_f16 failed");
    let text = String::from_utf8(run.stdout).expect("utf8");
    let nums: Vec<f32> = text
        .split_whitespace()
        .map(|s| s.parse::<f32>().expect("float"))
        .collect();
    assert_close(
        &nums,
        &[14.0, 14.0],
        1e-3,
        "gpu.run_f16 returning borrowed gpu.read as next",
    );
}

fn cpu_gemm(
    (batch, m, n, k): (usize, usize, usize, usize),
    a: &[f32],
    b: &[f32],
    b_trans: bool,
    bias: Option<&[f32]>,
) -> Vec<f32> {
    let mut out = vec![0.0f32; batch * m * n];
    for bi in 0..batch {
        let a_base = bi * m * k;
        let b_base = bi * k * n;
        let c_base = bi * m * n;
        for i in 0..m {
            for j in 0..n {
                let mut acc = 0.0f32;
                for kk in 0..k {
                    let av = a[a_base + i * k + kk];
                    let bv = if b_trans {
                        b[b_base + j * k + kk]
                    } else {
                        b[b_base + kk * n + j]
                    };
                    acc += av * bv;
                }
                if let Some(bs) = bias {
                    acc += bs[j];
                }
                out[c_base + i * n + j] = acc;
            }
        }
    }
    out
}

fn gpu_tiled_gemm_aligned_and_non_aligned_match_cpu() {
    const LIVE_SOURCE: &str = r#"fn gemm_32(a: [32, 32]f32, b: [32, 32]f32) -> [32, 32]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_64(a: [64, 64]f32, b: [64, 64]f32) -> [64, 64]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_non_aligned(a: [13, 29]f32, b: [29, 17]f32) -> [13, 17]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_thin(a: [1, 16]f32, b: [16, 8]f32) -> [1, 8]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { a[i, k] * b[k, j] }) }
}

fn gemm_linear_bt_bias(x: [13, 29]f32, w: [17, 29]f32, bias: [17]f32) -> [13, 17]f32 <Gpu> {
  with device(gpu)
  for i, j { sum(for k { x[i, k] * w[j, k] }) + bias[j] }
}

fn gemm_batched(a: [2, 5, 19]f32, b: [2, 19, 7]f32) -> [2, 5, 7]f32 <Gpu> {
  with device(gpu)
  for bi, i, j { sum(for k { a[bi, i, k] * b[bi, k, j] }) }
}

fn main() <Gpu> {
  a32: [32, 32]f32 = for i, j { float(i + j) * 0.01 }
  b32: [32, 32]f32 = for i, j { float(i - j) * 0.01 }
  a64: [64, 64]f32 = for i, j { float(i + j) * 0.005 }
  b64: [64, 64]f32 = for i, j { float(i - j) * 0.005 }
  a13: [13, 29]f32 = for i, j { float(i + j) * 0.02 }
  b29: [29, 17]f32 = for i, j { float(i - j) * 0.02 }
  a1: [1, 16]f32 = for i, j { float(i + j) * 0.1 }
  b16: [16, 8]f32 = for i, j { float(i - j) * 0.1 }
  w17: [17, 29]f32 = for i, j { float(i + j) * 0.01 }
  bias17: [17]f32 = for j { float(j) * 0.1 - 0.5 }
  ab: [2, 5, 19]f32 = for bi, i, j { float(bi + i + j) * 0.03 }
  bb: [2, 19, 7]f32 = for bi, i, j { float(bi + i - j) * 0.03 }
  _ = gemm_32(a32, b32)
  _ = gemm_64(a64, b64)
  _ = gemm_non_aligned(a13, b29)
  _ = gemm_thin(a1, b16)
  _ = gemm_linear_bt_bias(a13, w17, bias17)
  _ = gemm_batched(ab, bb)
}
"#;

    let make_mat = |len: usize, seed: f32| -> Vec<f32> {
        (0..len)
            .map(|i| (((i * 37 + 11) % 23) as f32 - 11.0) * 0.05 + seed)
            .collect()
    };

    let a32 = make_mat(32 * 32, 0.01);
    let b32 = make_mat(32 * 32, -0.02);
    let exp32 = cpu_gemm((1, 32, 32, 32), &a32, &b32, false, None);

    let a64 = make_mat(64 * 64, 0.005);
    let b64 = make_mat(64 * 64, -0.01);
    let exp64 = cpu_gemm((1, 64, 64, 64), &a64, &b64, false, None);

    let a13 = make_mat(13 * 29, 0.02);
    let b29 = make_mat(29 * 17, -0.015);
    let exp_na = cpu_gemm((1, 13, 17, 29), &a13, &b29, false, None);

    let a1 = make_mat(16, 0.03);
    let b16 = make_mat(16 * 8, -0.02);
    let exp_thin = cpu_gemm((1, 1, 8, 16), &a1, &b16, false, None);

    let w17 = make_mat(17 * 29, 0.01);
    let bias17: Vec<f32> = (0..17).map(|j| j as f32 * 0.1 - 0.5).collect();
    let exp_bt = cpu_gemm((1, 13, 17, 29), &a13, &w17, true, Some(&bias17));

    let ab = make_mat(2 * 5 * 19, 0.01);
    let bb = make_mat(2 * 19 * 7, -0.01);
    let exp_batch = cpu_gemm((2, 5, 7, 19), &ab, &bb, false, None);

    // 1. Live Vulkan execution (Mesa Lavapipe or hardware Vulkan).
    if let Some(mut vk) = VulkanContext::new() {
        let spv_kernels =
            emit_gpu_kernels(LIVE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(spv_kernels.len(), 6);

        let got32 = bytes_to_f32_vec(
            &vk.run_kernel(
                &spv_kernels[0],
                &[&f32_slice_to_bytes(&a32), &f32_slice_to_bytes(&b32)],
            )
            .expect("vulkan tiled gemm 32x32"),
        );
        assert_close(&got32, &exp32, 1e-3, "vulkan gemm 32x32");

        let got64 = bytes_to_f32_vec(
            &vk.run_kernel(
                &spv_kernels[1],
                &[&f32_slice_to_bytes(&a64), &f32_slice_to_bytes(&b64)],
            )
            .expect("vulkan tiled gemm 64x64"),
        );
        assert_close(&got64, &exp64, 1e-3, "vulkan gemm 64x64");

        let got_na = bytes_to_f32_vec(
            &vk.run_kernel(
                &spv_kernels[2],
                &[&f32_slice_to_bytes(&a13), &f32_slice_to_bytes(&b29)],
            )
            .expect("vulkan tiled gemm 13x29 @ 29x17"),
        );
        assert_close(&got_na, &exp_na, 1e-3, "vulkan gemm 13x29 @ 29x17");

        let got_thin = bytes_to_f32_vec(
            &vk.run_kernel(
                &spv_kernels[3],
                &[&f32_slice_to_bytes(&a1), &f32_slice_to_bytes(&b16)],
            )
            .expect("vulkan tiled gemm 1x16 @ 16x8"),
        );
        assert_close(&got_thin, &exp_thin, 1e-3, "vulkan gemm 1x16 @ 16x8");

        let got_bt = bytes_to_f32_vec(
            &vk.run_kernel(
                &spv_kernels[4],
                &[
                    &f32_slice_to_bytes(&a13),
                    &f32_slice_to_bytes(&w17),
                    &f32_slice_to_bytes(&bias17),
                ],
            )
            .expect("vulkan tiled gemm A @ B^T + bias"),
        );
        assert_close(&got_bt, &exp_bt, 1e-3, "vulkan gemm A @ B^T + bias");

        let got_batch = bytes_to_f32_vec(
            &vk.run_kernel(
                &spv_kernels[5],
                &[&f32_slice_to_bytes(&ab), &f32_slice_to_bytes(&bb)],
            )
            .expect("vulkan batched tiled gemm"),
        );
        assert_close(&got_batch, &exp_batch, 1e-3, "vulkan batched gemm");

        // Live f16 tiled GEMM with f32 accumulation when supported by Vulkan ICD.
        if vk.supports_f16() {
            let f16_spec = make_f16_gemm_spec(13, 17, 29, false);
            let f16_spv = spirv::emit_kernel(&f16_spec).expect("emit f16 SPIR-V");
            let got_f16 = bytes_to_f16_as_f32_vec(
                &vk.run_kernel(
                    &f16_spv,
                    &[&f16_slice_to_bytes(&a13), &f16_slice_to_bytes(&b29)],
                )
                .expect("vulkan f16 tiled gemm"),
            );
            assert_close(&got_f16, &exp_na, 5e-2, "vulkan f16 tiled gemm");
        }
    }

    // 2. Live Metal execution (Apple Silicon / macOS).
    if let Some(mut mtl) = MetalContext::new() {
        let msl_kernels =
            emit_gpu_msl_kernels(LIVE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(msl_kernels.len(), 6);

        let got32 = bytes_to_f32_vec(
            &mtl.run_kernel(
                &msl_kernels[0],
                &[&f32_slice_to_bytes(&a32), &f32_slice_to_bytes(&b32)],
            )
            .expect("metal tiled gemm 32x32"),
        );
        assert_close(&got32, &exp32, 1e-3, "metal gemm 32x32");

        let got64 = bytes_to_f32_vec(
            &mtl.run_kernel(
                &msl_kernels[1],
                &[&f32_slice_to_bytes(&a64), &f32_slice_to_bytes(&b64)],
            )
            .expect("metal tiled gemm 64x64"),
        );
        assert_close(&got64, &exp64, 1e-3, "metal gemm 64x64");

        let got_na = bytes_to_f32_vec(
            &mtl.run_kernel(
                &msl_kernels[2],
                &[&f32_slice_to_bytes(&a13), &f32_slice_to_bytes(&b29)],
            )
            .expect("metal tiled gemm 13x29 @ 29x17"),
        );
        assert_close(&got_na, &exp_na, 1e-3, "metal gemm 13x29 @ 29x17");

        let got_thin = bytes_to_f32_vec(
            &mtl.run_kernel(
                &msl_kernels[3],
                &[&f32_slice_to_bytes(&a1), &f32_slice_to_bytes(&b16)],
            )
            .expect("metal tiled gemm 1x16 @ 16x8"),
        );
        assert_close(&got_thin, &exp_thin, 1e-3, "metal gemm 1x16 @ 16x8");

        let got_bt = bytes_to_f32_vec(
            &mtl.run_kernel(
                &msl_kernels[4],
                &[
                    &f32_slice_to_bytes(&a13),
                    &f32_slice_to_bytes(&w17),
                    &f32_slice_to_bytes(&bias17),
                ],
            )
            .expect("metal tiled gemm A @ B^T + bias"),
        );
        assert_close(&got_bt, &exp_bt, 1e-3, "metal gemm A @ B^T + bias");

        let got_batch = bytes_to_f32_vec(
            &mtl.run_kernel(
                &msl_kernels[5],
                &[&f32_slice_to_bytes(&ab), &f32_slice_to_bytes(&bb)],
            )
            .expect("metal batched tiled gemm"),
        );
        assert_close(&got_batch, &exp_batch, 1e-3, "metal batched gemm");

        // Live f16 tiled GEMM on Metal with simdgroup_float8x8 f32 accumulation.
        let f16_spec = make_f16_gemm_spec(13, 17, 29, false);
        let f16_msl = msl::emit_kernel(&f16_spec).expect("emit f16 MSL");
        let got_f16 = bytes_to_f16_as_f32_vec(
            &mtl.run_kernel(
                &f16_msl,
                &[&f16_slice_to_bytes(&a13), &f16_slice_to_bytes(&b29)],
            )
            .expect("metal f16 tiled gemm"),
        );
        assert_close(&got_f16, &exp_na, 5e-2, "metal f16 tiled gemm");
    }
}

fn metal_tiered_gemm_tiles_and_batched_dispatch_match_cpu() {
    let Some(mut mtl) = MetalContext::new() else {
        eprintln!(
            "skipping metal_tiered_gemm_tiles_and_batched_dispatch_match_cpu: no Metal device"
        );
        return;
    };

    let make_mat = |len: usize, seed: f32| -> Vec<f32> {
        (0..len)
            .map(|i| (((i * 37 + 11) % 23) as f32 - 11.0) * 0.05 + seed)
            .collect()
    };

    // Live 32x32 and 64x64 tiled GEMM on Metal across unaligned shapes and NN/TN/NT/TT.
    let cpu_gemm_t = |m: usize,
                      n: usize,
                      k: usize,
                      a: &[f32],
                      b: &[f32],
                      a_trans: bool,
                      b_trans: bool|
     -> Vec<f32> {
        let mut out = vec![0.0f32; m * n];
        for i in 0..m {
            for j in 0..n {
                let mut acc = 0.0f32;
                for kk in 0..k {
                    let av = if a_trans {
                        a[kk * m + i]
                    } else {
                        a[i * k + kk]
                    };
                    let bv = if b_trans {
                        b[j * k + kk]
                    } else {
                        b[kk * n + j]
                    };
                    acc += av * bv;
                }
                out[i * n + j] = acc;
            }
        }
        out
    };

    for (label, m, n, k, a_trans, b_trans) in [
        (
            "metal 65x65x65 NN (32x32 edge)",
            65usize,
            65usize,
            65usize,
            false,
            false,
        ),
        (
            "metal 127x129x65 TN (32x32 rect edge)",
            127,
            129,
            65,
            true,
            false,
        ),
        ("metal 129x129x65 NT (64x64 edge)", 129, 129, 65, false, true),
        (
            "metal 128x128x64 TT (64x64 aligned)",
            128,
            128,
            64,
            true,
            true,
        ),
        (
            "metal 256x256x64 NN (64x64 swizzled aligned)",
            256,
            256,
            64,
            false,
            false,
        ),
        (
            "metal 320x256x64 NT (64x64 swizzled non-multiple grid)",
            320,
            256,
            64,
            false,
            true,
        ),
        (
            "metal 257x257x65 TN (64x64 swizzled edge)",
            257,
            257,
            65,
            true,
            false,
        ),
    ] {
        let ma = make_mat(m * k, 0.004);
        let mb = make_mat(k * n, -0.003);
        let expected = cpu_gemm_t(m, n, k, &ma, &mb, a_trans, b_trans);
        let spec = make_f32_gemm_spec(m as u32, n as u32, k as u32, a_trans, b_trans);
        let msl_k = msl::emit_kernel(&spec).expect("emit tiered MSL GEMM");
        let got = bytes_to_f32_vec(
            &mtl.run_kernel(
                &msl_k,
                &[&f32_slice_to_bytes(&ma), &f32_slice_to_bytes(&mb)],
            )
            .unwrap_or_else(|e| panic!("{label} failed: {e}")),
        );
        assert_close(&got, &expected, 2e-2, label);
    }

    // Live 64x64-tiled f16 GEMM (128x128x64) with f32 accumulation.
    let a128 = make_mat(128 * 64, 0.003);
    let b128 = make_mat(64 * 128, -0.002);
    let exp128_f16 = cpu_gemm_t(128, 128, 64, &a128, &b128, false, false);
    let f16_big = make_f16_gemm_spec(128, 128, 64, false);
    let f16_big_msl = msl::emit_kernel(&f16_big).expect("emit 128x128 f16 MSL");
    let got_f16_big = bytes_to_f16_as_f32_vec(
        &mtl.run_kernel(
            &f16_big_msl,
            &[&f16_slice_to_bytes(&a128), &f16_slice_to_bytes(&b128)],
        )
        .expect("metal 128x128 f16 tiled gemm"),
    );
    assert_close(&got_f16_big, &exp128_f16, 1e-1, "metal 128x128 f16 gemm");

    // Chained resident dispatch_batched (C = A @ B, D = C @ B) flushed by download.
    let chain_a = make_mat(128 * 128, 0.002);
    let chain_b = make_mat(128 * 128, -0.002);
    let chain_c = cpu_gemm_t(128, 128, 128, &chain_a, &chain_b, false, false);
    let chain_d = cpu_gemm_t(128, 128, 128, &chain_c, &chain_b, false, false);
    let chain_spec = make_f32_gemm_spec(128, 128, 128, false, false);
    let chain_msl = msl::emit_kernel(&chain_spec).expect("emit 128x128 chain MSL");
    let chain_pipe = mtl
        .compile_pipeline(&chain_msl)
        .expect("compile chain pipe");
    let buf_a = mtl.upload(&f32_slice_to_bytes(&chain_a)).expect("upload a");
    let buf_b = mtl.upload(&f32_slice_to_bytes(&chain_b)).expect("upload b");
    let mut buf_c = mtl.alloc_buffer(128 * 128 * 4).expect("alloc c");
    let mut buf_d = mtl.alloc_buffer(128 * 128 * 4).expect("alloc d");
    mtl.dispatch_batched(
        &chain_pipe,
        &[&buf_a, &buf_b],
        &mut buf_c,
        chain_msl.dispatch_groups(),
        chain_msl.threads_per_threadgroup(),
    )
    .expect("batched dispatch 1");
    mtl.dispatch_batched(
        &chain_pipe,
        &[&buf_c, &buf_b],
        &mut buf_d,
        chain_msl.dispatch_groups(),
        chain_msl.threads_per_threadgroup(),
    )
    .expect("batched dispatch 2");
    let got_chain_d = bytes_to_f32_vec(&mtl.download(&buf_d).expect("download chained d"));
    assert_close(&got_chain_d, &chain_d, 5e-2, "metal batched chained gemm");

    // Verify hazard-free MTLBuffer recycling across back-to-back batched dispatches:
    // freeing `buf_c` while a batched command buffer is open must defer recycling
    // until `download`/`flush` completes, and subsequent allocations reuse pooled buffers.
    let mut buf_e = mtl.alloc_buffer(128 * 128 * 4).expect("alloc e");
    mtl.dispatch_batched(
        &chain_pipe,
        &[&buf_c, &buf_b],
        &mut buf_e,
        chain_msl.dispatch_groups(),
        chain_msl.threads_per_threadgroup(),
    )
    .expect("batched dispatch 3");
    let pooled_before_defer = mtl.pooled_buffer_count();
    mtl.destroy_buffer(buf_c);
    assert_eq!(
        mtl.pooled_buffer_count(),
        pooled_before_defer,
        "buffer freed during an open Metal batch must not enter ready pool before flush"
    );
    let got_chain_e = bytes_to_f32_vec(&mtl.download(&buf_e).expect("download chained e"));
    assert_close(
        &got_chain_e,
        &chain_d,
        5e-2,
        "metal batched dispatch with deferred buffer free",
    );
    let pooled_after_flush = mtl.pooled_buffer_count();
    assert!(
        pooled_after_flush > pooled_before_defer,
        "flush must move deferred-free buffers into the ready pool"
    );
    // Reuse a recycled buffer for a fresh dispatch with different inputs.
    let reused_a = mtl
        .upload(&f32_slice_to_bytes(&chain_b))
        .expect("upload into recycled buffer");
    assert_eq!(
        mtl.pooled_buffer_count(),
        pooled_after_flush - 1,
        "upload of matching byte size should reuse a buffer from the ready pool"
    );
    let exp_bb = cpu_gemm_t(128, 128, 128, &chain_b, &chain_b, false, false);
    mtl.dispatch_batched(
        &chain_pipe,
        &[&reused_a, &buf_b],
        &mut buf_e,
        chain_msl.dispatch_groups(),
        chain_msl.threads_per_threadgroup(),
    )
    .expect("batched dispatch on recycled buffer");
    let got_bb = bytes_to_f32_vec(&mtl.download(&buf_e).expect("download recycled result"));
    assert_close(&got_bb, &exp_bb, 5e-2, "metal recycled buffer gemm");

    // Verify pipelined GPU output allocations reuse `pending_free` buffers
    // directly on the serial compute encoder without accumulating unboundedly
    // or requiring a mid-loop CPU sync.
    for _ in 0..4 {
        let mut tmp_out = mtl
            .alloc_gpu_output_buffer(128 * 128 * 4)
            .expect("alloc pipelined gpu output");
        mtl.dispatch_batched(
            &chain_pipe,
            &[&buf_a, &buf_b],
            &mut tmp_out,
            chain_msl.dispatch_groups(),
            chain_msl.threads_per_threadgroup(),
        )
        .expect("pipelined batched dispatch");
        mtl.destroy_buffer(tmp_out);
        assert!(
            mtl.pending_free_count() <= 1,
            "pipelined discarded outputs must recycle from pending_free, got {}",
            mtl.pending_free_count()
        );
    }
    let mut final_out = mtl
        .alloc_gpu_output_buffer(128 * 128 * 4)
        .expect("alloc final pipelined gpu output");
    mtl.dispatch_batched(
        &chain_pipe,
        &[&reused_a, &buf_b],
        &mut final_out,
        chain_msl.dispatch_groups(),
        chain_msl.threads_per_threadgroup(),
    )
    .expect("final pipelined batched dispatch");
    let got_pipelined =
        bytes_to_f32_vec(&mtl.download(&final_out).expect("download pipelined result"));
    assert_close(
        &got_pipelined,
        &exp_bb,
        5e-2,
        "metal pipelined pending_free recycled output gemm",
    );
    mtl.destroy_buffer(final_out);

    mtl.destroy_buffer(reused_a);
    mtl.destroy_buffer(buf_a);
    mtl.destroy_buffer(buf_b);
    mtl.destroy_buffer(buf_d);
    mtl.destroy_buffer(buf_e);
}

fn parse_result_checksum(stdout: &str) -> f32 {
    let line = stdout
        .lines()
        .find(|l| l.starts_with("RESULT benchmark=gemm_f16 "))
        .unwrap_or_else(|| panic!("missing RESULT line in stdout:\n{stdout}"));
    let token = line
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("checksum="))
        .unwrap_or_else(|| panic!("missing checksum= in RESULT line:\n{line}"));
    token
        .parse::<f32>()
        .unwrap_or_else(|e| panic!("invalid checksum float `{token}`: {e}"))
}

fn native_run_f16_half_buffer_gemm_matches_cpu() {
    let Some(host) = Target::host() else {
        eprintln!("skipping native_run_f16_half_buffer_gemm_matches_cpu: unknown host");
        return;
    };
    const NATIVE_F16_GEMM_SOURCE: &str = r#"use std.console (Console, print)
use std.gpu (HalfBuffer, available, cpu, download_f16, run_f16, upload_f16)

fn gemm_step(a_flat: [16384]f32, b: [128, 128]f32) -> ([16384]f32, f32) {
  a: [128, 128]f32 = for i, j { a_flat[i * 128 + j] }
  c: [128, 128]f32 = for i, j { sum(for k { a[i, k] * b[k, j] }) }
  out_flat: [16384]f32 = for idx { c[idx / 128, idx % 128] }
  (out_flat, c[0, 0])
}

fn run_bench() -> f32 <Gpu> {
  a_init: [16384]f32 = for idx {
    i = idx / 128
    j = idx % 128
    v: f32 = float((i * 17 + j * 31) % 97)
    (v - 48.0) * 0.01
  }
  b_init: [16384]f32 = for idx {
    i = idx / 128
    j = idx % 128
    v: f32 = float((i * 23 + j * 13) % 89)
    (v - 44.0) * 0.01
  }

  b_buf: HalfBuffer[[16384]u16] = upload_f16(b_init)
  b_f16_flat = download_f16(take b_buf)
  b: [128, 128]f32 = for i, j { b_f16_flat[i * 128 + j] }

  mut a_buf: HalfBuffer[[16384]u16] = upload_f16(a_init)
  warm_c0 = run_f16(mut a_buf) { a_flat ->
    (_, c0) = gemm_step(a_flat, b)
    (a_init, c0)
  }
  mut acc: f32 = warm_c0
  loop _ in 0..2 {
    c0 = run_f16(mut a_buf) { a_flat ->
      (_, v0) = gemm_step(a_flat, b)
      (a_init, v0)
    }
    acc = acc + c0
  }
  _ = download_f16(take a_buf)
  acc
}

fn main() <Gpu, Console, Alloc> {
  has_gpu = available()
  acc = if has_gpu {
    run_bench()
  } else {
    with cpu()
    run_bench()
  }
  backend = if has_gpu { "smith_gpu" } else { "smith_gpu_cpu" }
  print("RESULT benchmark=gemm_f16 backend={backend} checksum={acc}")
}
"#;

    let bytes = compile(NATIVE_F16_GEMM_SOURCE.as_bytes(), host)
        .unwrap_or_else(|e| panic!("failed to compile native f16 GEMM for {}: {e:?}", host.name()));
    let dir = std::env::temp_dir().join(format!("smith_gemm_f16_native_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let exe = dir.join(host.executable_name("gemm_f16_native"));
    std::fs::write(&exe, &bytes).expect("write native f16 GEMM executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod +x");
    }

    // 1. Run under explicit CPU fallback (`SMITH_GPU_DISABLE=1`).
    let mut cpu_cmd = std::process::Command::new(&exe);
    cpu_cmd.env("SMITH_GPU_DISABLE", "1");
    let cpu_out = crate::clock::output_within(&mut cpu_cmd, true).expect("run f16 GEMM on CPU");
    assert!(
        cpu_out.status.success(),
        "f16 GEMM CPU mode failed: status={:?}, stderr={}",
        cpu_out.status,
        String::from_utf8_lossy(&cpu_out.stderr)
    );
    let cpu_stdout = String::from_utf8(cpu_out.stdout).expect("UTF-8 stdout");
    assert!(
        cpu_stdout.contains("backend=smith_gpu_cpu"),
        "expected smith_gpu_cpu backend, got:\n{cpu_stdout}"
    );
    let cpu_checksum = parse_result_checksum(&cpu_stdout);

    // 2. Run on live GPU (Metal on macOS arm64 / Vulkan on Linux) without disabling GPU.
    let mut gpu_cmd = std::process::Command::new(&exe);
    gpu_cmd.env_remove("SMITH_GPU_DISABLE");
    let gpu_out = crate::clock::output_within(&mut gpu_cmd, true).expect("run f16 GEMM on GPU");
    assert!(
        gpu_out.status.success(),
        "f16 GEMM native GPU run failed: status={:?}, stderr={}",
        gpu_out.status,
        String::from_utf8_lossy(&gpu_out.stderr)
    );
    let gpu_stdout = String::from_utf8(gpu_out.stdout).expect("UTF-8 stdout");
    let gpu_checksum = parse_result_checksum(&gpu_stdout);
    assert_close(
        &[gpu_checksum],
        &[cpu_checksum],
        1e-2,
        "native run_f16 HalfBuffer GEMM GPU vs CPU checksum",
    );

    let _ = std::fs::remove_dir_all(&dir);
}

