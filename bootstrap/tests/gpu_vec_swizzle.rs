//! Tests for `std.gpu` `Vec3`, positional `vec2`/`vec3`/`vec4` constructors,
//! componentwise and scalar vector operators (`Add`, `Sub`, `Mul`, `Div`),
//! `Convert` impls into `Vec4`, and read-only GLSL/MSL-style vector swizzling
//! on CPU (evaluator + native), SPIR-V (`OpVectorShuffle`), and MSL.

use std::io::Write as _;
use std::process::{Command, Stdio};

use smith::scalar;
use smith::target::msl;
use smith::target::spirv::{self, ExecutionModel, ShaderType};
use smith::target::Target;
use smith::{check, emit_gpu_graphics_pipelines, emit_gpu_msl_graphics_pipelines, lower};

use crate::Test;
use crate::targets::{runnable, scalar_runs_as};

const OP_VECTOR_SHUFFLE: u16 = 79;

pub const ONCE: &[Test] = &[
    (
        "invalid_swizzles_and_swizzle_assignment_refused_at_compile_time",
        invalid_swizzles_and_swizzle_assignment_refused_at_compile_time,
    ),
    (
        "swizzles_emit_spirv_vector_shuffle_and_msl_native_swizzles",
        swizzles_emit_spirv_vector_shuffle_and_msl_native_swizzles,
    ),
    (
        "gpu_shader_with_vec3_constructors_operators_convert_and_swizzles",
        gpu_shader_with_vec3_constructors_operators_convert_and_swizzles,
    ),
    (
        "vec3_uniform_followed_by_f32_matches_std140_in_spirv_and_msl",
        vec3_uniform_followed_by_f32_matches_std140_in_spirv_and_msl,
    ),
    (
        "gpu_shader_with_vec4_xy_and_vec4_xyz_emits_valid_spirv_and_msl",
        gpu_shader_with_vec4_xy_and_vec4_xyz_emits_valid_spirv_and_msl,
    ),
];

pub const MACHINE: &[Test] = &[(
    "vec_constructors_operators_convert_and_swizzles_on_cpu",
    vec_constructors_operators_convert_and_swizzles_on_cpu,
)];

fn count_spirv_opcode(words: &[u32], target_op: u16) -> usize {
    let mut count = 0;
    let mut i = 5;
    while i < words.len() {
        let word = words[i];
        let op = (word & 0xffff) as u16;
        let len = (word >> 16) as usize;
        if len == 0 {
            break;
        }
        if op == target_op {
            count += 1;
        }
        i += len;
    }
    count
}

fn validate_with_spirv_val(words: &[u32], label: &str) {
    let Ok(mut child) = Command::new("spirv-val")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return;
    };
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&bytes);
    }
    let output = child.wait_with_output().expect("wait spirv-val");
    assert!(
        output.status.success(),
        "spirv-val rejected {label}:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn vec_constructors_operators_convert_and_swizzles_on_cpu() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.gpu (Vec2, Vec3, Vec4, vec2, vec3, vec4, vec4_xy, vec4_xyz)

fn main() <Console, Alloc> {
  s2: f32 = 2.0
  s3: f32 = 3.0
  s4: f32 = 4.0
  a2 = vec2(2.0, 4.0)
  b2 = vec2(1.0, 2.0)
  add2 = a2 + b2
  sub2 = a2 - b2
  mul2 = a2 * b2
  div2 = a2 / b2
  s2r = a2 * s3
  s2l = s3 * a2
  d2s = a2 / s2
  print("v2:{add2.x},{add2.y}|{sub2.x},{sub2.y}|{mul2.x},{mul2.y}|{div2.x},{div2.y}|{s2r.x},{s2r.y}|{s2l.x},{s2l.y}|{d2s.x},{d2s.y}")

  a3 = vec3(6.0, 9.0, 12.0)
  b3 = vec3(2.0, 3.0, 4.0)
  add3 = a3 + b3
  sub3 = a3 - b3
  mul3 = a3 * b3
  div3 = a3 / b3
  s3r = b3 * s2
  s3l = s2 * b3
  d3s = a3 / s3
  print("v3:{add3.x},{add3.y},{add3.z}|{sub3.x},{sub3.y},{sub3.z}|{mul3.x},{mul3.y},{mul3.z}|{div3.x},{div3.y},{div3.z}|{s3r.x},{s3r.y},{s3r.z}|{s3l.x},{s3l.y},{s3l.z}|{d3s.x},{d3s.y},{d3s.z}")

  a4 = vec4(4.0, 8.0, 12.0, 16.0)
  b4 = vec4(1.0, 2.0, 3.0, 4.0)
  add4 = a4 + b4
  sub4 = a4 - b4
  mul4 = a4 * b4
  div4 = a4 / b4
  s4r = b4 * s2
  s4l = s2 * b4
  d4s = a4 / s4
  print("v4:{add4.x},{add4.y},{add4.z},{add4.w}|{sub4.x},{sub4.y},{sub4.z},{sub4.w}|{mul4.x},{mul4.y},{mul4.z},{mul4.w}|{div4.x},{div4.y},{div4.z},{div4.w}|{s4r.x},{s4r.y},{s4r.z},{s4r.w}|{s4l.x},{s4l.y},{s4l.z},{s4l.w}|{d4s.x},{d4s.y},{d4s.z},{d4s.w}")

  c1: Vec4 = Convert.convert(vec2(1.0, 2.0))
  t2: (Vec2, f32, f32) = (vec2(3.0, 4.0), 5.0, 6.0)
  c2: Vec4 = Convert.convert(t2)
  t3: (Vec3, f32) = (vec3(7.0, 8.0, 9.0), 10.0)
  c3: Vec4 = Convert.convert(t3)
  print("conv:{c1.x},{c1.y},{c1.z},{c1.w}|{c2.x},{c2.y},{c2.z},{c2.w}|{c3.x},{c3.y},{c3.z},{c3.w}")

  e1 = gpu.vec4_xy(vec2(3.0, 4.0), 5.0, 6.0)
  e2 = vec4_xy(vec2(-1.0, 2.0), 0.0, 1.0)
  e3 = gpu.vec4_xyz(vec3(7.0, 8.0, 9.0), 10.0)
  e4 = vec4_xyz(vec3(0.25, 0.5, 0.75), 1.0)
  print("ext:{e1.x},{e1.y},{e1.z},{e1.w}|{e2.x},{e2.y},{e2.z},{e2.w}|{e3.x},{e3.y},{e3.z},{e3.w}|{e4.x},{e4.y},{e4.z},{e4.w}")

  p2 = vec2(1.0, 2.0)
  p3 = vec3(3.0, 4.0, 5.0)
  p4 = vec4(6.0, 7.0, 8.0, 9.0)
  sw2_yx = p2.yx
  sw2_xyx = p2.xyx
  sw2_xxxx = p2.xxxx
  sw3_bgr = p3.bgr
  sw3_chained = p3.zyx.xy
  sw4_rgb = p4.rgb
  sw4_wzyx = p4.wzyx
  xs: List[Vec4] = [p4]
  sw_idx = xs[0].rg
  print("swiz:{sw2_yx.x},{sw2_yx.y}|{sw2_xyx.x},{sw2_xyx.y},{sw2_xyx.z}|{sw2_xxxx.x},{sw2_xxxx.y},{sw2_xxxx.z},{sw2_xxxx.w}|{sw3_bgr.x},{sw3_bgr.y},{sw3_bgr.z}|{sw3_chained.x},{sw3_chained.y}|{sw4_rgb.x},{sw4_rgb.y},{sw4_rgb.z}|{sw4_wzyx.x},{sw4_wzyx.y},{sw4_wzyx.z},{sw4_wzyx.w}|{sw_idx.x},{sw_idx.y}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let eval_out = scalar::run(&program);
    assert_eq!(eval_out.status, 0);
    let expected = "\
v2:3.0,6.0|1.0,2.0|2.0,8.0|2.0,2.0|6.0,12.0|6.0,12.0|1.0,2.0
v3:8.0,12.0,16.0|4.0,6.0,8.0|12.0,27.0,48.0|3.0,3.0,3.0|4.0,6.0,8.0|4.0,6.0,8.0|2.0,3.0,4.0
v4:5.0,10.0,15.0,20.0|3.0,6.0,9.0,12.0|4.0,16.0,36.0,64.0|4.0,4.0,4.0,4.0|2.0,4.0,6.0,8.0|2.0,4.0,6.0,8.0|1.0,2.0,3.0,4.0
conv:1.0,2.0,0.0,1.0|3.0,4.0,5.0,6.0|7.0,8.0,9.0,10.0
ext:3.0,4.0,5.0,6.0|-1.0,2.0,0.0,1.0|7.0,8.0,9.0,10.0|0.25,0.5,0.75,1.0
swiz:2.0,1.0|1.0,2.0,1.0|1.0,1.0,1.0,1.0|5.0,4.0,3.0|5.0,4.0|6.0,7.0,8.0|9.0,8.0,7.0,6.0|6.0,7.0
";
    assert_eq!(std::str::from_utf8(&eval_out.stdout).unwrap(), expected);

    if let Some(host) = Target::host().filter(|h| runnable().contains(h)) {
        scalar_runs_as(&program, host, &eval_out);
    }
}

fn invalid_swizzles_and_swizzle_assignment_refused_at_compile_time() {
    let cases = [
        // Mixing xyzw and rgba sets
        (
            "mix_xr",
            "use std.gpu (vec4)\nfn f() { v = vec4(1.0, 2.0, 3.0, 4.0)\n  _ = v.xr }\nfn main() { f() }\n",
            "mix",
        ),
        (
            "mix_rgz",
            "use std.gpu (vec3)\nfn f() { v = vec3(1.0, 2.0, 3.0)\n  _ = v.rgz }\nfn main() { f() }\n",
            "mix",
        ),
        // Out-of-bounds components
        (
            "vec2_z",
            "use std.gpu (vec2)\nfn f() { v = vec2(1.0, 2.0)\n  _ = v.z }\nfn main() { f() }\n",
            "out of bounds",
        ),
        (
            "vec2_xyz",
            "use std.gpu (vec2)\nfn f() { v = vec2(1.0, 2.0)\n  _ = v.xyz }\nfn main() { f() }\n",
            "out of bounds",
        ),
        (
            "vec3_w",
            "use std.gpu (vec3)\nfn f() { v = vec3(1.0, 2.0, 3.0)\n  _ = v.w }\nfn main() { f() }\n",
            "out of bounds",
        ),
        (
            "vec3_rgba",
            "use std.gpu (vec3)\nfn f() { v = vec3(1.0, 2.0, 3.0)\n  _ = v.rgba }\nfn main() { f() }\n",
            "out of bounds",
        ),
        // Swizzle longer than 4 components
        (
            "too_long",
            "use std.gpu (vec4)\nfn f() { v = vec4(1.0, 2.0, 3.0, 4.0)\n  _ = v.xyzwx }\nfn main() { f() }\n",
            "2 to 4",
        ),
        // Assigning to a swizzle (read-only)
        (
            "assign_xy",
            "use std.gpu (vec2, vec4)\nfn f() { mut v = vec4(1.0, 2.0, 3.0, 4.0)\n  v.xy = vec2(5.0, 6.0) }\nfn main() { f() }\n",
            "read-only",
        ),
        (
            "assign_nested",
            "use std.gpu (vec4)\nfn f() { mut v = vec4(1.0, 2.0, 3.0, 4.0)\n  v.xy.x = 5.0 }\nfn main() { f() }\n",
            "read-only",
        ),
        (
            "assign_rgb",
            "use std.gpu (vec3)\nfn f() { mut v = vec3(1.0, 2.0, 3.0)\n  v.rgb = vec3(4.0, 5.0, 6.0) }\nfn main() { f() }\n",
            "read-only",
        ),
        // Swizzling on arbitrary user-defined structs is not allowed
        (
            "user_struct_swizzle",
            "struct MyVec {\n  x: f32\n  y: f32\n}\nfn f() { v = MyVec(x: 1.0, y: 2.0)\n  _ = v.xy }\nfn main() { f() }\n",
            "has no field named `xy`",
        ),
    ];

    for (label, source, must_mention) in cases {
        let errs = check(source.as_bytes())
            .err()
            .unwrap_or_else(|| panic!("expected compile error for case `{label}`"));
        assert!(
            errs.iter().any(|e| e.message.contains(must_mention)),
            "case `{label}` errors {errs:?} did not mention `{must_mention}`"
        );
    }
}

fn swizzles_emit_spirv_vector_shuffle_and_msl_native_swizzles() {
    let source = r#"use std.gpu (Vec2, Vec3, Vec4, vec2, vec3, vec4)
use std.gpu

struct Vertex {
  p2: Vec2
  p3: Vec3
  p4: Vec4
}

struct Uniforms {
  scale: f32
}

struct Inter {
  a: Vec2
  b: Vec3
  c: Vec4
}

fn main() <Gpu, Alloc> {
  verts: [1]Vertex = [
    Vertex(p2: vec2(1.0, 2.0), p3: vec3(3.0, 4.0, 5.0), p4: vec4(6.0, 7.0, 8.0, 9.0)),
  ]
  m = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      s2_2 = v.p2.yx
      s2_3 = v.p2.xyx
      s2_4 = v.p2.xxxx
      s3_2 = v.p3.zy
      s3_3 = v.p3.bgr
      s3_4 = v.p3.xyzz
      clip = (s2_4 + s3_4) * u.scale
      (clip, Inter(a: s2_2 + s3_2, b: s2_3 + s3_3, c: v.p4.wzyx))
    },
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 {
      s4_2 = inter.c.rg
      s4_3 = inter.c.rgb
      s4_4 = inter.c.abgr
      Convert.convert((s4_3 + inter.b, s4_2.x + s4_4.w))
    },
  )
  _px = gpu.offscreen(4, 4) { frame: mut gpu.Frame ->
    gpu.clear(mut frame, vec4(0.0, 0.0, 0.0, 1.0))
    gpu.draw(mut frame, pipe, m, Uniforms(scale: 1.0))
  }
}
"#;

    let spirv_pipes =
        emit_gpu_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(spirv_pipes.len(), 1);
    let pipe = &spirv_pipes[0];
    let vs_summary = spirv::validate_spirv(&pipe.vertex_words)
        .unwrap_or_else(|e| panic!("invalid vertex SPIR-V: {e}"));
    assert_eq!(vs_summary.execution_model, ExecutionModel::Vertex);
    let fs_summary = spirv::validate_spirv(&pipe.fragment_words)
        .unwrap_or_else(|e| panic!("invalid fragment SPIR-V: {e}"));
    assert_eq!(fs_summary.execution_model, ExecutionModel::Fragment);
    validate_with_spirv_val(&pipe.vertex_words, "swizzle vertex shader");
    validate_with_spirv_val(&pipe.fragment_words, "swizzle fragment shader");

    let vs_shuffles = count_spirv_opcode(&pipe.vertex_words, OP_VECTOR_SHUFFLE);
    let fs_shuffles = count_spirv_opcode(&pipe.fragment_words, OP_VECTOR_SHUFFLE);
    assert!(
        vs_shuffles >= 7,
        "expected >= 7 OpVectorShuffle in vertex shader, got {vs_shuffles}"
    );
    assert!(
        fs_shuffles >= 3,
        "expected >= 3 OpVectorShuffle in fragment shader, got {fs_shuffles}"
    );

    let msl_pipes =
        emit_gpu_msl_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(msl_pipes.len(), 1);
    let msl_src = &msl_pipes[0].source;
    msl::validate_msl_graphics(msl_src)
        .unwrap_or_else(|e| panic!("invalid MSL: {e}\n{msl_src}"));
    for expected_swiz in [
        ").yx;",
        ").xyx;",
        ").xxxx;",
        ").zy;",
        ").zyx;",
        ").xyzz;",
        ").wzyx;",
        ").xy;",
        ").xyz;",
    ] {
        assert!(
            msl_src.contains(expected_swiz),
            "expected native MSL swizzle `{expected_swiz}` in:\n{msl_src}"
        );
    }
}

fn gpu_shader_with_vec3_constructors_operators_convert_and_swizzles() {
    let source = r#"use std.gpu (Vec2, Vec3, Vec4, vec2, vec3, vec4)
use std.gpu

struct Vertex {
  pos: Vec2
  color: Vec3
}

struct Uniforms {
  scale: f32
  tint: Vec3
}

struct Inter {
  rgb: Vec3
  uv: Vec2
}

fn main() <Gpu, Alloc> {
  verts: [3]Vertex = [
    Vertex(pos: vec2(0.0, 0.5), color: vec3(1.0, 0.0, 0.0)),
    Vertex(pos: vec2(-0.5, -0.5), color: vec3(0.0, 1.0, 0.0)),
    Vertex(pos: vec2(0.5, -0.5), color: vec3(0.0, 0.0, 1.0)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      scaled = v.pos * u.scale
      pos_args: (Vec2, f32, f32) = (scaled, 0.0, 1.0)
      clip: Vec4 = Convert.convert(pos_args)
      (clip, Inter(rgb: v.color * u.tint, uv: v.pos.yx))
    },
    fragment: fn(inter: Inter, u: Uniforms) -> Vec4 {
      boosted = u.scale * inter.rgb
      base: Vec4 = Convert.convert(inter.uv)
      color: Vec4 = Convert.convert((boosted.bgr, base.w))
      color
    },
  )
  _px = gpu.offscreen(16, 16) { frame: mut gpu.Frame ->
    gpu.clear(mut frame, vec4(0.05, 0.05, 0.08, 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0, tint: vec3(1.0, 1.0, 1.0)))
  }
}
"#;

    let spirv_pipes =
        emit_gpu_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(spirv_pipes.len(), 1);
    let pipe = &spirv_pipes[0];
    // Verify Vec3 vertex/uniform/interpolant layout.
    assert_eq!(pipe.spec.vertex_fields[1].ty, ShaderType::Vec3);
    assert_eq!(pipe.spec.vertex_fields[1].offset, 8);
    assert_eq!(pipe.spec.vertex_stride, 20);
    assert_eq!(pipe.spec.uniform_fields[1].ty, ShaderType::Vec3);
    assert_eq!(pipe.spec.uniform_fields[1].offset, 16); // std140 16-byte alignment for Vec3
    assert_eq!(pipe.spec.interpolant_fields[0].ty, ShaderType::Vec3);

    let vs_summary = spirv::validate_spirv(&pipe.vertex_words)
        .unwrap_or_else(|e| panic!("invalid vertex SPIR-V: {e}"));
    assert_eq!(vs_summary.execution_model, ExecutionModel::Vertex);
    let fs_summary = spirv::validate_spirv(&pipe.fragment_words)
        .unwrap_or_else(|e| panic!("invalid fragment SPIR-V: {e}"));
    assert_eq!(fs_summary.execution_model, ExecutionModel::Fragment);
    validate_with_spirv_val(&pipe.vertex_words, "vec3 shader vertex");
    validate_with_spirv_val(&pipe.fragment_words, "vec3 shader fragment");

    let msl_pipes =
        emit_gpu_msl_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(msl_pipes.len(), 1);
    let msl_src = &msl_pipes[0].source;
    msl::validate_msl_graphics(msl_src)
        .unwrap_or_else(|e| panic!("invalid MSL: {e}\n{msl_src}"));
    assert!(
        msl_src.contains("float3"),
        "expected float3 in MSL:\n{msl_src}"
    );
}

fn vec3_uniform_followed_by_f32_matches_std140_in_spirv_and_msl() {
    let source = r#"use std.gpu (Vec2, Vec3, Vec4, vec2, vec3, vec4)
use std.gpu

struct Vertex {
  pos: Vec2
}

struct Uniforms {
  tint: Vec3
  scale: f32
}

struct Inter {
  color: Vec3
}

fn main() <Gpu, Alloc> {
  verts: [3]Vertex = [
    Vertex(pos: vec2(0.0, 0.5)),
    Vertex(pos: vec2(-0.5, -0.5)),
    Vertex(pos: vec2(0.5, -0.5)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      scaled = v.pos * u.scale
      clip: Vec4 = Convert.convert(scaled)
      (clip, Inter(color: u.tint * u.scale))
    },
    fragment: fn(inter: Inter, u: Uniforms) -> Vec4 {
      Convert.convert((inter.color, u.scale))
    },
  )
  _px = gpu.offscreen(8, 8) { frame: mut gpu.Frame ->
    gpu.clear(mut frame, vec4(0.0, 0.0, 0.0, 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(tint: vec3(0.25, 0.5, 0.75), scale: 1.0))
  }
}
"#;

    let spirv_pipes =
        emit_gpu_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(spirv_pipes.len(), 1);
    let pipe = &spirv_pipes[0];
    assert_eq!(pipe.spec.uniform_fields.len(), 2);
    assert_eq!(pipe.spec.uniform_fields[0].ty, ShaderType::Vec3);
    assert_eq!(pipe.spec.uniform_fields[0].offset, 0);
    assert_eq!(pipe.spec.uniform_fields[1].ty, ShaderType::F32);
    assert_eq!(pipe.spec.uniform_fields[1].offset, 12);
    assert_eq!(pipe.spec.uniform_size, 16);

    let vs_summary = spirv::validate_spirv(&pipe.vertex_words)
        .unwrap_or_else(|e| panic!("invalid vertex SPIR-V: {e}"));
    assert_eq!(vs_summary.execution_model, ExecutionModel::Vertex);
    let fs_summary = spirv::validate_spirv(&pipe.fragment_words)
        .unwrap_or_else(|e| panic!("invalid fragment SPIR-V: {e}"));
    assert_eq!(fs_summary.execution_model, ExecutionModel::Fragment);
    validate_with_spirv_val(&pipe.vertex_words, "vec3+f32 uniform vertex");
    validate_with_spirv_val(&pipe.fragment_words, "vec3+f32 uniform fragment");

    let msl_pipes =
        emit_gpu_msl_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(msl_pipes.len(), 1);
    let msl_src = &msl_pipes[0].source;
    msl::validate_msl_graphics(msl_src)
        .unwrap_or_else(|e| panic!("invalid MSL: {e}\n{msl_src}"));
    assert!(
        msl_src.contains("alignas(16) packed_float3 smith_tint;\n    float smith_scale;"),
        "expected std140-compatible `alignas(16) packed_float3 smith_tint;` followed by `float smith_scale;` in MSL:\n{msl_src}"
    );
}

fn gpu_shader_with_vec4_xy_and_vec4_xyz_emits_valid_spirv_and_msl() {
    let source = r#"use std.gpu
use std.gpu (Vec2, Vec3, Vec4, vec2, vec3, vec4)

struct Vertex {
  pos: Vec2
  color: Vec3
}

struct Uniforms {
  scale: f32
}

struct Inter {
  color: Vec3
}

fn main() <Gpu, Alloc> {
  verts: [3]Vertex = [
    Vertex(pos: vec2(0.0, 0.5), color: vec3(1.0, 0.0, 0.0)),
    Vertex(pos: vec2(-0.5, -0.5), color: vec3(0.0, 1.0, 0.0)),
    Vertex(pos: vec2(0.5, -0.5), color: vec3(0.0, 0.0, 1.0)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      scaled = v.pos * u.scale
      (gpu.vec4_xy(scaled, 0.0, 1.0), Inter(color: v.color))
    },
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 {
      gpu.vec4_xyz(inter.color, 1.0)
    },
  )
  _px = gpu.offscreen(8, 8) { frame: mut gpu.Frame ->
    gpu.clear(mut frame, vec4(0.0, 0.0, 0.0, 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0))
  }
}
"#;

    let spirv_pipes =
        emit_gpu_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(spirv_pipes.len(), 1);
    let pipe = &spirv_pipes[0];
    let vs_summary = spirv::validate_spirv(&pipe.vertex_words)
        .unwrap_or_else(|e| panic!("invalid vertex SPIR-V: {e}"));
    assert_eq!(vs_summary.execution_model, ExecutionModel::Vertex);
    let fs_summary = spirv::validate_spirv(&pipe.fragment_words)
        .unwrap_or_else(|e| panic!("invalid fragment SPIR-V: {e}"));
    assert_eq!(fs_summary.execution_model, ExecutionModel::Fragment);
    validate_with_spirv_val(&pipe.vertex_words, "vec4_xy vertex shader");
    validate_with_spirv_val(&pipe.fragment_words, "vec4_xyz fragment shader");

    let msl_pipes =
        emit_gpu_msl_graphics_pipelines(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(msl_pipes.len(), 1);
    let msl_src = &msl_pipes[0].source;
    msl::validate_msl_graphics(msl_src)
        .unwrap_or_else(|e| panic!("invalid MSL: {e}\n{msl_src}"));
}
