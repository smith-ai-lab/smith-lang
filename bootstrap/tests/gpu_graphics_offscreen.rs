//! Typed GPU vertex/fragment shaders (`std.gpu.pipeline`), compile-time shader
//! interface and device-rule checking, SPIR-V 1.3 and MSL graphics emission,
//! and headless offscreen RGB triangle rendering on Vulkan (including Mesa
//! Lavapipe in CI) and Metal (macOS), with clean skip on runners without a GPU.

use std::io::Write as _;
use std::process::{Command, Stdio};

use smith::target::metal::{MetalContext, MslOffscreenDraw};
use smith::target::msl;
use smith::target::spirv::{self, ExecutionModel, SPIRV_MAGIC, SPIRV_VERSION_1_3};
use smith::target::vulkan::{OffscreenDraw, VulkanContext};
use smith::{check, emit_gpu_graphics_pipelines, emit_gpu_msl_graphics_pipelines, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "std_gpu_graphics_api_and_non_copy_handles",
        std_gpu_graphics_api_and_non_copy_handles,
    ),
    (
        "fixed_size_mesh_and_offscreen_zero_alloc_property",
        fixed_size_mesh_and_offscreen_zero_alloc_property,
    ),
    (
        "compile_time_shader_interface_and_device_rules_checked",
        compile_time_shader_interface_and_device_rules_checked,
    ),
    (
        "spirv_vertex_and_fragment_shaders_validate_structurally",
        spirv_vertex_and_fragment_shaders_validate_structurally,
    ),
    (
        "msl_vertex_and_fragment_shaders_validate_structurally",
        msl_vertex_and_fragment_shaders_validate_structurally,
    ),
    (
        "interpolant_named_position_does_not_collide_in_msl_or_spirv",
        interpolant_named_position_does_not_collide_in_msl_or_spirv,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "vulkan_offscreen_rgb_triangle_pixel_verified",
        vulkan_offscreen_rgb_triangle_pixel_verified,
    ),
    (
        "metal_offscreen_rgb_triangle_pixel_verified",
        metal_offscreen_rgb_triangle_pixel_verified,
    ),
    (
        "metal_batched_compute_then_offscreen_render_does_not_deadlock",
        metal_batched_compute_then_offscreen_render_does_not_deadlock,
    ),
];

const RGB_TRIANGLE_SOURCE: &str = r#"use std.gpu (Mesh, Pipeline, Vec2, Vec4)
use std.gpu

struct Vertex {
  pos: Vec2
  color: Vec4
}

struct Uniforms {
  scale: f32
}

struct Inter {
  color: Vec4
}

fn make_scene() -> (Mesh[Vertex], Pipeline[Vertex, Uniforms]) <Gpu> {
  verts: [3]Vertex = [
    Vertex(pos: Vec2(x: 0.0, y: 0.5), color: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: -0.5, y: -0.5), color: Vec4(x: 0.0, y: 1.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: 0.5, y: -0.5), color: Vec4(x: 0.0, y: 0.0, z: 1.0, w: 1.0)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      clip = Vec4(x: v.pos.x * u.scale, y: v.pos.y * u.scale, z: 0.0, w: 1.0)
      (clip, Inter(color: v.color))
    },
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 {
      inter.color
    },
  )
  (tri, pipe)
}

fn render_thumbnail() -> [64, 64]Vec4 <Gpu> {
  (tri, pipe) = make_scene()
  gpu.offscreen[64, 64] { frame: mut gpu.Frame ->
    gpu.clear(mut frame, Vec4(x: 0.1, y: 0.2, z: 0.3, w: 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0))
  }
}

fn main() <Gpu> {
  _ = render_thumbnail()
}
"#;

fn std_gpu_graphics_api_and_non_copy_handles() {
    // Full graphics API type-checks and lowers cleanly.
    check(RGB_TRIANGLE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    lower(RGB_TRIANGLE_SOURCE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));

    // Named shader functions (not just inline lambdas) also work.
    let named_shader_src = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct Vertex {
  pos: Vec2
  color: Vec4
}

struct Uniforms {
  scale: f32
}

struct Inter {
  color: Vec4
}

fn my_vs(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
  (Vec4(x: v.pos.x * u.scale, y: v.pos.y * u.scale, z: 0.0, w: 1.0), Inter(color: v.color))
}

fn my_fs(inter: Inter, _u: Uniforms) -> Vec4 {
  inter.color
}

fn main() <Gpu> {
  verts: [3]Vertex = [
    Vertex(pos: Vec2(x: 0.0, y: 0.5), color: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: -0.5, y: -0.5), color: Vec4(x: 0.0, y: 1.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: 0.5, y: -0.5), color: Vec4(x: 0.0, y: 0.0, z: 1.0, w: 1.0)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(vertex: my_vs, fragment: my_fs)
  _px = gpu.offscreen[8, 8] { frame: mut gpu.Frame ->
    gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0))
  }
}
"#;
    check(named_shader_src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let pipes =
        emit_gpu_graphics_pipelines(named_shader_src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(pipes.len(), 1);

    // Mesh, Pipeline, and Frame all have `without Copy`: duplicating them is refused.
    let dup_mesh = r#"use std.gpu (Mesh, Vec2)
use std.gpu

struct Vertex { pos: Vec2 }

fn dup() -> (Mesh[Vertex], Mesh[Vertex]) <Gpu> {
  verts: [1]Vertex = [Vertex(pos: Vec2(x: 0.0, y: 0.0))]
  m = gpu.mesh(verts)
  (m, m)
}

fn main() <Gpu> { _ = dup() }
"#;
    assert!(
        check(dup_mesh.as_bytes()).is_err(),
        "duplicating Mesh[V] must be refused because Mesh has without Copy"
    );

    let dup_pipe = r#"use std.gpu (Pipeline, Vec2, Vec4)
use std.gpu

struct Vertex { pos: Vec2 }
struct Uniforms { s: f32 }
struct Inter { c: Vec4 }

fn dup() -> (Pipeline[Vertex, Uniforms], Pipeline[Vertex, Uniforms]) <Gpu> {
  p = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      (Vec4(x: v.pos.x * u.s, y: v.pos.y * u.s, z: 0.0, w: 1.0), Inter(c: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0)))
    },
    fragment: fn(i: Inter, _u: Uniforms) -> Vec4 { i.c },
  )
  (p, p)
}

fn main() <Gpu> { _ = dup() }
"#;
    assert!(
        check(dup_pipe.as_bytes()).is_err(),
        "duplicating Pipeline[V, U] must be refused because Pipeline has without Copy"
    );
}

fn compile_time_shader_interface_and_device_rules_checked() {
    // 1. Mismatched vertex-output interpolant vs fragment-input interpolant.
    let bad_inter = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct Vertex { pos: Vec2 }
struct Uniforms { time: f32 }
struct OutA { uv: Vec2 }
struct OutB { color: Vec4 }

fn main() <Gpu> {
  _ = gpu.pipeline(
    vertex: fn(v: Vertex, _u: Uniforms) -> (Vec4, OutA) {
      (Vec4(x: v.pos.x, y: v.pos.y, z: 0.0, w: 1.0), OutA(uv: v.pos))
    },
    fragment: fn(inter: OutB, _u: Uniforms) -> Vec4 {
      inter.color
    },
  )
}
"#;
    assert!(
        check(bad_inter.as_bytes()).is_err(),
        "mismatched interpolant OutA vs OutB must be refused at compile time"
    );

    // 2. Mismatched Mesh vertex type vs Pipeline[V, U] in gpu.draw.
    let bad_mesh = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct VertexA { pos: Vec2 }
struct VertexB { pos: Vec2, extra: f32 }
struct Uniforms { scale: f32 }
struct Inter { c: Vec4 }

fn main() <Gpu> {
  vb: [1]VertexB = [VertexB(pos: Vec2(x: 0.0, y: 0.0), extra: 1.0)]
  mesh_b = gpu.mesh(vb)
  pipe_a = gpu.pipeline(
    vertex: fn(v: VertexA, u: Uniforms) -> (Vec4, Inter) {
      (Vec4(x: v.pos.x * u.scale, y: v.pos.y, z: 0.0, w: 1.0), Inter(c: Vec4(x: 1.0, y: 1.0, z: 1.0, w: 1.0)))
    },
    fragment: fn(i: Inter, _u: Uniforms) -> Vec4 { i.c },
  )
  _px = gpu.offscreen[4, 4] { frame: mut gpu.Frame ->
    gpu.draw(mut frame, pipe_a, mesh_b, Uniforms(scale: 1.0))
  }
}
"#;
    assert!(
        check(bad_mesh.as_bytes()).is_err(),
        "mismatched Mesh[VertexB] vs Pipeline[VertexA, Uniforms] must be refused at compile time"
    );

    // 3. Mismatched uniform type vs Pipeline[V, U] in gpu.draw.
    let bad_uniform = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct Vertex { pos: Vec2 }
struct UniformA { scale: f32 }
struct UniformB { offset: f32 }
struct Inter { c: Vec4 }

fn main() <Gpu> {
  vs: [1]Vertex = [Vertex(pos: Vec2(x: 0.0, y: 0.0))]
  m = gpu.mesh(vs)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: UniformA) -> (Vec4, Inter) {
      (Vec4(x: v.pos.x * u.scale, y: v.pos.y, z: 0.0, w: 1.0), Inter(c: Vec4(x: 1.0, y: 1.0, z: 1.0, w: 1.0)))
    },
    fragment: fn(i: Inter, _u: UniformA) -> Vec4 { i.c },
  )
  _px = gpu.offscreen[4, 4] { frame: mut gpu.Frame ->
    gpu.draw(mut frame, pipe, m, UniformB(offset: 1.0))
  }
}
"#;
    assert!(
        check(bad_uniform.as_bytes()).is_err(),
        "mismatched UniformB vs Pipeline[Vertex, UniformA] must be refused at compile time"
    );

    // 4. Shader function using I/O effect (`Console`) is refused at compile time.
    let io_shader = r#"use std.console (Console, print)
use std.gpu (Vec2, Vec4)
use std.gpu

struct Vertex { pos: Vec2 }
struct Uniforms { scale: f32 }
struct Inter { c: Vec4 }

fn main() <Gpu, Console> {
  _ = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      print("nope")
      (Vec4(x: v.pos.x * u.scale, y: v.pos.y, z: 0.0, w: 1.0), Inter(c: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0)))
    },
    fragment: fn(i: Inter, _u: Uniforms) -> Vec4 { i.c },
  )
}
"#;
    assert!(
        check(io_shader.as_bytes()).is_err(),
        "shader performing Console I/O must be refused at compile time"
    );

    // 5. Shader interface struct containing dynamic data (`str`) is refused at compile time.
    let dynamic_shader = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct Vertex { pos: Vec2, label: str }
struct Uniforms { scale: f32 }
struct Inter { c: Vec4 }

fn main() <Gpu> {
  _ = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      (Vec4(x: v.pos.x * u.scale, y: v.pos.y, z: 0.0, w: 1.0), Inter(c: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0)))
    },
    fragment: fn(i: Inter, _u: Uniforms) -> Vec4 { i.c },
  )
}
"#;
    assert!(
        check(dynamic_shader.as_bytes()).is_err(),
        "shader with non-fixed-size `str` field must be refused at compile time"
    );
}

fn run_external_spirv_val(words: &[u32], label: &str) {
    let Ok(mut child) = Command::new("spirv-val")
        .args(["--target-env", "vulkan1.1", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        // `spirv-val` not installed on this runner; built-in validate_spirv already ran.
        return;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for &w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let _ = stdin.write_all(&bytes);
    }
    let out = child.wait_with_output().expect("wait spirv-val");
    assert!(
        out.status.success(),
        "spirv-val --target-env vulkan1.1 failed for {label}:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn spirv_vertex_and_fragment_shaders_validate_structurally() {
    let pipes = emit_gpu_graphics_pipelines(RGB_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(pipes.len(), 1, "expected 1 graphics pipeline");
    let pipe = &pipes[0];

    // Vertex shader header + structural validation.
    assert_eq!(pipe.vertex_words[0], SPIRV_MAGIC);
    assert_eq!(pipe.vertex_words[1], SPIRV_VERSION_1_3);
    let vs_sum = spirv::validate_spirv(&pipe.vertex_words)
        .unwrap_or_else(|e| panic!("vertex SPIR-V validation failed: {e}"));
    assert_eq!(vs_sum.execution_model, ExecutionModel::Vertex);
    assert_eq!(vs_sum.entry_point, "main");
    assert!(vs_sum.has_position_builtin);
    assert_eq!(vs_sum.input_locations, vec![0, 1]);
    assert_eq!(vs_sum.output_locations, vec![0]);
    assert_eq!(vs_sum.uniform_bindings, vec![(0, 0)]);

    // Fragment shader header + structural validation.
    assert_eq!(pipe.fragment_words[0], SPIRV_MAGIC);
    assert_eq!(pipe.fragment_words[1], SPIRV_VERSION_1_3);
    let fs_sum = spirv::validate_spirv(&pipe.fragment_words)
        .unwrap_or_else(|e| panic!("fragment SPIR-V validation failed: {e}"));
    assert_eq!(fs_sum.execution_model, ExecutionModel::Fragment);
    assert_eq!(fs_sum.entry_point, "main");
    assert!(fs_sum.has_origin_upper_left);
    assert_eq!(fs_sum.input_locations, vec![0]);
    assert_eq!(fs_sum.output_locations, vec![0]);
    assert_eq!(fs_sum.uniform_bindings, vec![(0, 0)]);

    // Validate with external `spirv-val --target-env vulkan1.1` when installed.
    run_external_spirv_val(&pipe.vertex_words, "rgb_triangle_vs");
    run_external_spirv_val(&pipe.fragment_words, "rgb_triangle_fs");
}

fn msl_vertex_and_fragment_shaders_validate_structurally() {
    let pipes = emit_gpu_msl_graphics_pipelines(RGB_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(pipes.len(), 1, "expected 1 MSL graphics pipeline");
    let pipe = &pipes[0];

    let summary = msl::validate_msl_graphics(pipe.source())
        .unwrap_or_else(|e| panic!("MSL graphics validation failed: {e}\n{}", pipe.source()));
    assert_eq!(summary.vertex_entry, pipe.vertex_entry());
    assert_eq!(summary.fragment_entry, pipe.fragment_entry());
    assert_eq!(summary.vertex_attributes, vec![0, 1]);
    assert!(summary.has_uniforms);
    assert!(summary.has_position);
}

fn interpolant_named_position_does_not_collide_in_msl_or_spirv() {
    let source = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct Vertex {
  pos: Vec2
}

struct Varying {
  position: Vec2
}

struct Empty {
  pad: f32
}

fn vs(v: Vertex, _u: Empty) -> (Vec4, Varying) {
  clip = Vec4(x: v.pos.x, y: v.pos.y, z: 0.0, w: 1.0)
  (clip, Varying(position: v.pos))
}

fn fs(inter: Varying, _u: Empty) -> Vec4 {
  Vec4(x: inter.position.x, y: inter.position.y, z: 0.0, w: 1.0)
}

fn main() <Gpu> {
  _ = gpu.pipeline(vertex: vs, fragment: fs)
}
"#;

    // SPIR-V validation (structural + spirv-val if installed).
    let spv_pipes = emit_gpu_graphics_pipelines(source.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V emission failed: {e:?}"));
    assert_eq!(spv_pipes.len(), 1);
    let vs_summary = spirv::validate_spirv(&spv_pipes[0].vertex_words)
        .unwrap_or_else(|e| panic!("vertex SPIR-V invalid: {e}"));
    assert_eq!(vs_summary.execution_model, ExecutionModel::Vertex);
    let fs_summary = spirv::validate_spirv(&spv_pipes[0].fragment_words)
        .unwrap_or_else(|e| panic!("fragment SPIR-V invalid: {e}"));
    assert_eq!(fs_summary.execution_model, ExecutionModel::Fragment);
    run_external_spirv_val(&spv_pipes[0].vertex_words, "position_interpolant_vs");
    run_external_spirv_val(&spv_pipes[0].fragment_words, "position_interpolant_fs");

    // MSL validation: built-in `[[position]]` uses `_smith_position`, leaving `position` free for the interpolant.
    let msl_pipes = emit_gpu_msl_graphics_pipelines(source.as_bytes())
        .unwrap_or_else(|e| panic!("MSL emission failed: {e:?}"));
    assert_eq!(msl_pipes.len(), 1);
    let src = msl_pipes[0].source();
    let summary = msl::validate_msl_graphics(src)
        .unwrap_or_else(|e| panic!("MSL graphics validation failed: {e}\n{src}"));
    assert!(summary.has_position);
    assert!(
        src.contains("float4 _smith_position [[position]];"),
        "expected built-in `_smith_position [[position]]` in VertexOut:\n{src}"
    );
    assert!(
        src.contains("float2 smith_position;"),
        "expected user interpolant `float2 smith_position;` in VertexOut:\n{src}"
    );
    assert!(
        src.contains("out._smith_position ="),
        "expected vertex shader to assign `out._smith_position`:\n{src}"
    );
    assert!(
        src.contains("out.smith_position ="),
        "expected vertex shader to assign user interpolant `out.smith_position`:\n{src}"
    );
}

fn rgb_triangle_vertex_bytes() -> Vec<u8> {
    // Matches `struct Vertex { pos: Vec2, color: Vec4 }` (6 f32s = 24 bytes per vertex).
    let verts: [f32; 18] = [
        // Top apex: RED
        0.0, 0.5, 1.0, 0.0, 0.0, 1.0,
        // Bottom-left: GREEN
        -0.5, -0.5, 0.0, 1.0, 0.0, 1.0,
        // Bottom-right: BLUE
        0.5, -0.5, 0.0, 0.0, 1.0, 1.0,
    ];
    let mut out = Vec::with_capacity(verts.len() * 4);
    for v in verts {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
}

fn verify_rgb_triangle_pixels(rgba: &[u8], rgba_half: &[u8], width: u32, height: u32, backend: &str) {
    assert_eq!(rgba.len(), (width * height * 4) as usize);

    // Expected clear color: (0.1, 0.2, 0.3, 1.0) -> ~(26, 51, 77, 255).
    for (cx, cy) in [(0, 0), (width - 1, 0), (0, height - 1), (width - 1, height - 1)] {
        let px = pixel_at(rgba, width, cx, cy);
        assert!(
            px[0].abs_diff(26) <= 2
                && px[1].abs_diff(51) <= 2
                && px[2].abs_diff(77) <= 2
                && px[3] == 255,
            "{backend}: corner ({cx},{cy}) got {px:?}, expected clear color ~(26, 51, 77, 255)"
        );
    }

    // Near top apex (32, 20): strongly RED.
    let top = pixel_at(rgba, width, 32, 20);
    assert!(
        top[0] > 160 && top[0] > top[1] + 40 && top[0] > top[2] + 40 && top[3] == 255,
        "{backend}: top apex pixel (32,20) got {top:?}, expected strongly RED"
    );

    // Near bottom-left (22, 44): strongly GREEN.
    let bl = pixel_at(rgba, width, 22, 44);
    assert!(
        bl[1] > 140 && bl[1] > bl[0] + 40 && bl[1] > bl[2] + 40 && bl[3] == 255,
        "{backend}: bottom-left pixel (22,44) got {bl:?}, expected strongly GREEN"
    );

    // Near bottom-right (42, 44): strongly BLUE.
    let br = pixel_at(rgba, width, 42, 44);
    assert!(
        br[2] > 140 && br[2] > br[0] + 40 && br[2] > br[1] + 40 && br[3] == 255,
        "{backend}: bottom-right pixel (42,44) got {br:?}, expected strongly BLUE"
    );

    // Center of triangle (32, 36): interpolated RGB mix.
    let mid = pixel_at(rgba, width, 32, 36);
    assert!(
        mid[0] > 50 && mid[1] > 50 && mid[2] > 50 && mid[3] == 255,
        "{backend}: center pixel (32,36) got {mid:?}, expected interpolated RGB mix"
    );

    // With uniform `scale = 0.5`, the triangle shrinks to y in [-0.25, +0.25] (rows 24..40),
    // so (32, 20) must now be the clear color!
    let top_half = pixel_at(rgba_half, width, 32, 20);
    assert!(
        top_half[0].abs_diff(26) <= 2
            && top_half[1].abs_diff(51) <= 2
            && top_half[2].abs_diff(77) <= 2
            && top_half[3] == 255,
        "{backend}: scaled=0.5 pixel (32,20) got {top_half:?}, expected clear color ~(26, 51, 77, 255)"
    );
}

fn vulkan_offscreen_rgb_triangle_pixel_verified() {
    let Some(mut ctx) = VulkanContext::new() else {
        eprintln!("skipping vulkan_offscreen_rgb_triangle_pixel_verified: no Vulkan device");
        return;
    };
    if !ctx.supports_graphics() {
        eprintln!("skipping vulkan_offscreen_rgb_triangle_pixel_verified: Vulkan device has no graphics queue");
        return;
    }

    let pipes = emit_gpu_graphics_pipelines(RGB_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let verts = rgb_triangle_vertex_bytes();
    let clear = [0.1, 0.2, 0.3, 1.0];

    let rgba = ctx
        .render_offscreen(
            64,
            64,
            clear,
            &[OffscreenDraw {
                pipeline: &pipes[0],
                vertex_bytes: &verts,
                vertex_count: 3,
                uniform_bytes: &1.0f32.to_le_bytes(),
            }],
        )
        .unwrap_or_else(|e| panic!("Vulkan offscreen render failed: {e}"));

    let rgba_half = ctx
        .render_offscreen(
            64,
            64,
            clear,
            &[OffscreenDraw {
                pipeline: &pipes[0],
                vertex_bytes: &verts,
                vertex_count: 3,
                uniform_bytes: &0.5f32.to_le_bytes(),
            }],
        )
        .unwrap_or_else(|e| panic!("Vulkan offscreen render (scale=0.5) failed: {e}"));

    verify_rgb_triangle_pixels(&rgba, &rgba_half, 64, 64, "Vulkan");
    assert_eq!(
        ctx.render_pipeline_compiles(),
        1,
        "Vulkan offscreen draws with the same pipeline must compile it only once"
    );
}

fn metal_offscreen_rgb_triangle_pixel_verified() {
    let Some(mut ctx) = MetalContext::new() else {
        eprintln!("skipping metal_offscreen_rgb_triangle_pixel_verified: no Metal device");
        return;
    };

    let pipes = emit_gpu_msl_graphics_pipelines(RGB_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let verts = rgb_triangle_vertex_bytes();
    let clear = [0.1, 0.2, 0.3, 1.0];

    let rgba = ctx
        .render_offscreen(
            64,
            64,
            clear,
            &[MslOffscreenDraw {
                pipeline: &pipes[0],
                vertex_bytes: &verts,
                vertex_count: 3,
                uniform_bytes: &1.0f32.to_le_bytes(),
            }],
        )
        .unwrap_or_else(|e| panic!("Metal offscreen render failed: {e}"));

    let rgba_half = ctx
        .render_offscreen(
            64,
            64,
            clear,
            &[MslOffscreenDraw {
                pipeline: &pipes[0],
                vertex_bytes: &verts,
                vertex_count: 3,
                uniform_bytes: &0.5f32.to_le_bytes(),
            }],
        )
        .unwrap_or_else(|e| panic!("Metal offscreen render (scale=0.5) failed: {e}"));

    verify_rgb_triangle_pixels(&rgba, &rgba_half, 64, 64, "Metal");
    assert_eq!(
        ctx.render_pipeline_compiles(),
        1,
        "Metal offscreen draws with the same pipeline must compile it only once"
    );
}

fn metal_batched_compute_then_offscreen_render_does_not_deadlock() {
    let Some(mut ctx) = MetalContext::new() else {
        eprintln!(
            "skipping metal_batched_compute_then_offscreen_render_does_not_deadlock: no Metal device"
        );
        return;
    };

    const ADD_ONE_MSL: &str = r#"#include <metal_stdlib>
using namespace metal;
kernel void add_one(
    device const float* a [[buffer(0)]],
    device float* out [[buffer(1)]],
    uint gid [[thread_position_in_grid]]
) {
    out[gid] = a[gid] + 1.0f;
}
"#;
    let compute_pipe = ctx
        .compile_pipeline_raw(ADD_ONE_MSL, "add_one", 2)
        .unwrap_or_else(|e| panic!("Metal compute pipeline compile failed: {e}"));
    let input_vals: [f32; 4] = [1.0, 2.0, 3.0, 4.0];
    let mut input_bytes = Vec::with_capacity(16);
    for v in input_vals {
        input_bytes.extend_from_slice(&v.to_le_bytes());
    }
    let in_buf = ctx
        .upload(&input_bytes)
        .unwrap_or_else(|e| panic!("Metal upload failed: {e}"));
    let mut out_buf = ctx
        .alloc_gpu_output_buffer(16)
        .unwrap_or_else(|e| panic!("Metal alloc_gpu_output_buffer failed: {e}"));

    let pipes = emit_gpu_msl_graphics_pipelines(RGB_TRIANGLE_SOURCE.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let verts = rgb_triangle_vertex_bytes();
    let clear = [0.1, 0.2, 0.3, 1.0];

    // Queue a batched compute dispatch WITHOUT calling `flush()` or `download()`,
    // then immediately submit an offscreen render pass on the same `MTLCommandQueue`.
    // Without flushing the open compute batch first, Metal's FIFO queue deadlocks.
    ctx.dispatch_batched(&compute_pipe, &[&in_buf], &mut out_buf, (1, 1, 1), (4, 1, 1))
        .unwrap_or_else(|e| panic!("Metal dispatch_batched (1) failed: {e}"));

    let rgba = ctx
        .render_offscreen(
            64,
            64,
            clear,
            &[MslOffscreenDraw {
                pipeline: &pipes[0],
                vertex_bytes: &verts,
                vertex_count: 3,
                uniform_bytes: &1.0f32.to_le_bytes(),
            }],
        )
        .unwrap_or_else(|e| panic!("Metal offscreen render after batched compute failed: {e}"));

    // Repeat a second batched compute dispatch followed immediately by render_offscreen.
    ctx.dispatch_batched(&compute_pipe, &[&in_buf], &mut out_buf, (1, 1, 1), (4, 1, 1))
        .unwrap_or_else(|e| panic!("Metal dispatch_batched (2) failed: {e}"));

    let rgba_half = ctx
        .render_offscreen(
            64,
            64,
            clear,
            &[MslOffscreenDraw {
                pipeline: &pipes[0],
                vertex_bytes: &verts,
                vertex_count: 3,
                uniform_bytes: &0.5f32.to_le_bytes(),
            }],
        )
        .unwrap_or_else(|e| {
            panic!("Metal offscreen render (scale=0.5) after batched compute failed: {e}")
        });

    verify_rgb_triangle_pixels(&rgba, &rgba_half, 64, 64, "Metal (after batched compute)");

    let out_bytes = ctx
        .download(&out_buf)
        .unwrap_or_else(|e| panic!("Metal download failed: {e}"));
    assert_eq!(out_bytes.len(), 16);
    for (i, expected) in [2.0f32, 3.0, 4.0, 5.0].iter().enumerate() {
        let got = f32::from_le_bytes(out_bytes[i * 4..(i + 1) * 4].try_into().unwrap());
        assert!(
            (got - expected).abs() < 1e-6,
            "compute output[{i}] got {got}, expected {expected}"
        );
    }

    ctx.destroy_buffer(in_buf);
    ctx.destroy_buffer(out_buf);
    ctx.destroy_pipeline(compute_pipe);
}

fn fixed_size_mesh_and_offscreen_zero_alloc_property() {
    let mut state = crate::generate::run_seed().wrapping_add(0x1828_BEEF);
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state
    };

    let n = (next() % 5 + 1) as usize;
    let h = (next() % 5 + 1) as usize;
    let w = (next() % 5 + 1) as usize;
    let cr = ((next() % 9) as f32) * 0.125;
    let cg = ((next() % 9) as f32) * 0.125;
    let cb = ((next() % 9) as f32) * 0.125;
    let tr = ((next() % 9) as f32) * 0.125;
    let tg = ((next() % 9) as f32) * 0.125;
    let tb = ((next() % 9) as f32) * 0.125;

    // 1. Fixed-size `[n]Vertex` + `gpu.offscreen[h, w]` with `clear`, `draw`,
    //    and `draw_texture` works with zero `<Alloc>` on both `<Gpu>` and `gpu.cpu()`
    //    and returns exact `[h, w]Vec4` pixels.
    let mut verts_lit = String::from("[");
    for i in 0..n {
        if i > 0 {
            verts_lit.push_str(", ");
        }
        let x = ((i as f32) - 1.0) * 0.25;
        verts_lit.push_str(&format!(
            "Vertex(pos: Vec2(x: {x:.2}, y: 0.25), color: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0))"
        ));
    }
    verts_lit.push(']');

    let gpu_only_src = format!(
        r#"use std.gpu (Frame, Texture, Vec2, Vec4)
use std.gpu

struct Vertex {{
  pos: Vec2
  color: Vec4
}}
struct Uniforms {{ scale: f32 }}
struct Inter {{ color: Vec4 }}

fn render() -> [{h}, {w}]Vec4 <Gpu> {{
  verts: [{n}]Vertex = {verts_lit}
  empty_verts: [0]Vertex = []
  m = gpu.mesh(verts)
  _empty = gpu.mesh(empty_verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {{
      (Vec4(x: v.pos.x * u.scale, y: v.pos.y * u.scale, z: 0.0, w: 1.0), Inter(color: v.color))
    }},
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 {{
      inter.color
    }},
  )
  tex_rgb: [1, 1, 3]f32 = [[[{tr:.4}, {tg:.4}, {tb:.4}]]]
  tex: Texture[1, 1] = gpu.texture_rgb(tex_rgb)
  gpu.offscreen[{h}, {w}] {{ frame: mut Frame ->
    gpu.clear(mut frame, Vec4(x: {cr:.4}, y: {cg:.4}, z: {cb:.4}, w: 1.0))
    gpu.draw(mut frame, pipe, m, Uniforms(scale: 1.0))
    gpu.draw_texture(mut frame, tex, Vec2(x: 0.0, y: 0.0), Vec2(x: 1.0, y: 1.0))
  }}
}}

fn main() <Gpu> {{
  _ = render()
}}
"#
    );
    check(gpu_only_src.as_bytes()).unwrap_or_else(|e| panic!("zero-alloc gpu check failed: {e:?}"));
    let spirv_pipes = emit_gpu_graphics_pipelines(gpu_only_src.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V pipeline emission failed: {e:?}"));
    assert_eq!(spirv_pipes.len(), 1);
    let msl_pipes = emit_gpu_msl_graphics_pipelines(gpu_only_src.as_bytes())
        .unwrap_or_else(|e| panic!("MSL pipeline emission failed: {e:?}"));
    assert_eq!(msl_pipes.len(), 1);

    // Run `render()` under `gpu.cpu()` and verify every `[h, w]Vec4` pixel.
    let cpu_src = format!(
        r#"use std.console (Console, print)
use std.gpu (Frame, Texture, Vec2, Vec4)
use std.gpu

struct Vertex {{
  pos: Vec2
  color: Vec4
}}
struct Uniforms {{ scale: f32 }}
struct Inter {{ color: Vec4 }}

fn render() -> [{h}, {w}]Vec4 <Gpu> {{
  verts: [{n}]Vertex = {verts_lit}
  m = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {{
      (Vec4(x: v.pos.x * u.scale, y: v.pos.y * u.scale, z: 0.0, w: 1.0), Inter(color: v.color))
    }},
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 {{
      inter.color
    }},
  )
  tex_rgb: [1, 1, 3]f32 = [[[{tr:.4}, {tg:.4}, {tb:.4}]]]
  tex: Texture[1, 1] = gpu.texture_rgb(tex_rgb)
  gpu.offscreen[{h}, {w}] {{ frame: mut Frame ->
    gpu.clear(mut frame, Vec4(x: {cr:.4}, y: {cg:.4}, z: {cb:.4}, w: 1.0))
    gpu.draw(mut frame, pipe, m, Uniforms(scale: 1.0))
    gpu.draw_texture(mut frame, tex, Vec2(x: 0.0, y: 0.0), Vec2(x: 1.0, y: 1.0))
  }}
}}

fn main() <Console, Alloc> {{
  px: [{h}, {w}]Vec4 = gpu.cpu() {{ render() }}
  loop r in 0..{h} {{
    loop c in 0..{w} {{
      p = px[r, c]
      print("{{p.x}},{{p.y}},{{p.z}},{{p.w}}")
    }}
  }}
}}
"#
    );
    let prog = lower(cpu_src.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    let out = scalar::run(&prog);
    assert_eq!(out.status, 0);
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), h * w);
    for r in 0..h {
        let cy = 1.0f32 - ((r as f32 + 0.5) / h as f32) * 2.0;
        for c in 0..w {
            let cx = ((c as f32 + 0.5) / w as f32) * 2.0 - 1.0;
            let vals: Vec<f32> = lines[r * w + c]
                .split(',')
                .map(|v| v.parse::<f32>().expect("float"))
                .collect();
            let expected = if (0.0..=1.0).contains(&cx) && (0.0..=1.0).contains(&cy) {
                [tr, tg, tb, 1.0]
            } else {
                [cr, cg, cb, 1.0]
            };
            for k in 0..4 {
                assert!(
                    (vals[k] - expected[k]).abs() < 1e-4,
                    "pixel ({r},{c}) ch {k}: got {}, expected {}",
                    vals[k],
                    expected[k]
                );
            }
        }
    }

    // 2. Passing a dynamic `List[V]` to `gpu.mesh` is refused at compile time.
    let list_mesh = r#"use std.gpu (Vec2)
use std.gpu

struct Vertex { pos: Vec2 }

fn main() <Gpu, Alloc> {
  verts: List[Vertex] = [Vertex(pos: Vec2(x: 0.0, y: 0.0))]
  _ = gpu.mesh(verts)
}
"#;
    assert!(
        check(list_mesh.as_bytes()).is_err(),
        "passing List[V] to gpu.mesh must be refused"
    );

    // 3. Zero offscreen dimensions are refused at compile time (`Pos` requires > 0).
    let zero_h = format!(
        r#"use std.gpu (Frame)
use std.gpu

fn main() <Gpu> {{
  _ = gpu.offscreen[0, {w}] {{ _frame: mut Frame -> () }}
}}
"#
    );
    assert!(
        check(zero_h.as_bytes()).is_err(),
        "gpu.offscreen[0, {w}] must be refused"
    );

    let zero_w = format!(
        r#"use std.gpu (Frame)
use std.gpu

fn main() <Gpu> {{
  _ = gpu.offscreen[{h}, 0] {{ _frame: mut Frame -> () }}
}}
"#
    );
    assert!(
        check(zero_w.as_bytes()).is_err(),
        "gpu.offscreen[{h}, 0] must be refused"
    );
}
