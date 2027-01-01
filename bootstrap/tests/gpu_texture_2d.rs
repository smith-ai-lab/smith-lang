//! Typed 2D GPU textures (`std.gpu.Texture[h: Pos, w: Pos]`, `texture_rgb`,
//! `update_texture_rgb`, and `draw_texture`):
//! - compile-time ownership (`without Copy`), `Pos` dimension checks (`> 0`),
//!   and update dimension-mismatch rejection;
//! - deterministic software sampling in `gpu.offscreen` / `gpu.cpu()` with
//!   clamped RGB (`alpha = 1.0`), untouched outside pixels, and in-place
//!   updates;
//! - native 2D GPU texture (`VkImage` / `MTLTexture`) + 2-triangle textured
//!   quad rendering on Vulkan and Metal;
//! - standalone `smith build` executables and window-channel IPC round-trips.

use std::io::Cursor;

use smith::target::metal::{
    BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE, MAX_IN_FLIGHT_PRESENTS, MetalContext, MslFrameOp,
    MslTextureDraw, PresentPipeline, TEXTURED_QUAD_MSL_SOURCE, textured_quad_vertex_bytes,
};
use smith::target::spirv::{SPIRV_MAGIC, SPIRV_VERSION_1_3};
use smith::target::vulkan::{
    VulkanContext, VulkanFrameOp, VulkanTextureDraw, blit_rgb_f32_to_rgba8_spirv,
    textured_quad_spirv,
};
use smith::target::window::{SharedSurfaceCache, WindowConfig, WindowEvent};
use smith::target::window_runtime::{
    HostDraw, HostFrameOp, MAX_CACHED_MESH_BYTES, OP_WIN_BEGIN_FRAME,
    OP_WIN_BLIT_BUFFER_TO_TEXTURE, OP_WIN_BLIT_SHARED_SURFACE, OP_WIN_CLEAR, OP_WIN_CREATE,
    OP_WIN_DRAW, OP_WIN_DRAW_TEXTURE, OP_WIN_END_FRAME, OP_WIN_FREE_MESH, OP_WIN_UPDATE_TEXTURE,
    OP_WIN_UPLOAD_MESH, OP_WIN_UPLOAD_TEXTURE, SHARED_SURFACE_IOSURFACE, WINDOW_FD, WindowBackend,
    encode_graphics_pipeline_blob, rgb_f32_bytes_to_rgba8, serve_stream_with_backend,
};
use smith::target::Target;
use smith::{check, compile, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "gpu_texture_2d_api_and_compile_time_errors",
        gpu_texture_2d_api_and_compile_time_errors,
    ),
    (
        "gpu_texture_2d_offscreen_property_and_in_place_update",
        gpu_texture_2d_offscreen_property_and_in_place_update,
    ),
    (
        "gpu_texture_2d_shader_and_wire_protocol",
        gpu_texture_2d_shader_and_wire_protocol,
    ),
    (
        "blit_buffer_to_texture_api_and_cpu_offscreen_parity",
        blit_buffer_to_texture_api_and_cpu_offscreen_parity,
    ),
    (
        "gpu_buffer_auto_free_ir_and_semantics",
        gpu_buffer_auto_free_ir_and_semantics,
    ),
    (
        "blit_buffer_to_texture_native_ir_and_all_targets",
        blit_buffer_to_texture_native_ir_and_all_targets,
    ),
    (
        "blit_shared_surface_and_zero_cpu_rgba8_wire_protocol",
        blit_shared_surface_and_zero_cpu_rgba8_wire_protocol,
    ),
    (
        "window_mesh_free_and_lru_eviction_wire_protocol",
        window_mesh_free_and_lru_eviction_wire_protocol,
    ),
    (
        "double_buffered_shared_surface_ping_pong_cache_and_pipelining",
        double_buffered_shared_surface_ping_pong_cache_and_pipelining,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "gpu_texture_2d_vulkan_and_metal_native_quad",
        gpu_texture_2d_vulkan_and_metal_native_quad,
    ),
    (
        "gpu_texture_2d_standalone_build_and_window_ipc",
        gpu_texture_2d_standalone_build_and_window_ipc,
    ),
    (
        "blit_buffer_to_texture_native_gpu_zero_copy",
        blit_buffer_to_texture_native_gpu_zero_copy,
    ),
    (
        "gpu_buffer_auto_free_loop_stress_and_no_double_free",
        gpu_buffer_auto_free_loop_stress_and_no_double_free,
    ),
    (
        "blit_buffer_to_texture_smith_window_ipc_dispatch",
        blit_buffer_to_texture_smith_window_ipc_dispatch,
    ),
];

fn next_u64(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

fn clamp01(x: f32) -> f32 {
    if x > 0.0 {
        if x < 1.0 { x } else { 1.0 }
    } else {
        0.0
    }
}

fn fmt_rgb_literal(pixels: &[Vec<[f32; 3]>]) -> String {
    let mut s = String::from("[");
    for (r, row) in pixels.iter().enumerate() {
        if r > 0 {
            s.push_str(", ");
        }
        s.push('[');
        for (c, rgb) in row.iter().enumerate() {
            if c > 0 {
                s.push_str(", ");
            }
            s.push_str(&format!("[{:.4}, {:.4}, {:.4}]", rgb[0], rgb[1], rgb[2]));
        }
        s.push(']');
    }
    s.push(']');
    s
}

fn gpu_texture_2d_api_and_compile_time_errors() {
    let mut rng = crate::generate::run_seed().wrapping_add(0x51A7_2D01);
    let h = (next_u64(&mut rng) % 4 + 1) as usize;
    let w = (next_u64(&mut rng) % 4 + 1) as usize;
    let (h2, w2) = if next_u64(&mut rng).is_multiple_of(2) {
        (h + 1, w)
    } else {
        (h, w + 1)
    };

    // 1. Valid creation, lending to draw_texture, and in-place update type-check & lower.
    let valid = format!(
        r#"use std.gpu (Frame, Texture, Vec2, Vec4)
use std.gpu

fn main() <Gpu> {{
  p1: [{h}, {w}, 3]f32 = for _r, _c, _k {{ 0.5 }}
  p2: [{h}, {w}, 3]f32 = for _r, _c, _k {{ 0.25 }}
  mut tex: Texture[{h}, {w}] = gpu.texture_rgb(p1)
  _ = gpu.offscreen[4, 4] {{ frame: mut Frame ->
    gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
    gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
  }}
  gpu.update_texture_rgb(mut tex, p2)
  _ = gpu.offscreen[4, 4] {{ frame: mut Frame ->
    gpu.draw_texture(mut frame, tex, Vec2(x: -0.5, y: -0.5), Vec2(x: 0.5, y: 0.5))
  }}
}}
"#
    );
    check(valid.as_bytes()).unwrap_or_else(|e| panic!("valid texture program failed: {e:?}"));
    lower(valid.as_bytes()).unwrap_or_else(|e| panic!("valid texture lowering failed: {e:?}"));

    // 2. Duplicating `Texture[h, w]` is refused (`without Copy`).
    let dup = format!(
        r#"use std.gpu (Texture)
use std.gpu

fn main() <Gpu> {{
  p: [{h}, {w}, 3]f32 = for _r, _c, _k {{ 0.5 }}
  tex: Texture[{h}, {w}] = gpu.texture_rgb(p)
  _ = (tex, tex)
}}
"#
    );
    assert!(
        check(dup.as_bytes()).is_err(),
        "duplicating Texture[{h}, {w}] must fail at compile time"
    );

    // 3. `Texture[0, w]` and `Texture[h, 0]` are refused (`Pos` requires > 0).
    let zero_h = format!(
        r#"use std.gpu (Texture)

fn f(t: Texture[0, {w}]) {{
  ()
}}
"#
    );
    assert!(
        check(zero_h.as_bytes()).is_err(),
        "Texture[0, {w}] must fail at compile time"
    );

    let zero_w = format!(
        r#"use std.gpu (Texture)

fn f(t: Texture[{h}, 0]) {{
  ()
}}
"#
    );
    assert!(
        check(zero_w.as_bytes()).is_err(),
        "Texture[{h}, 0] must fail at compile time"
    );

    // 4. Mismatched dimensions in `update_texture_rgb` are refused.
    let mismatch = format!(
        r#"use std.gpu (Texture)
use std.gpu

fn main() <Gpu> {{
  p1: [{h}, {w}, 3]f32 = for _r, _c, _k {{ 0.5 }}
  p2: [{h2}, {w2}, 3]f32 = for _r, _c, _k {{ 0.25 }}
  mut tex: Texture[{h}, {w}] = gpu.texture_rgb(p1)
  gpu.update_texture_rgb(mut tex, p2)
}}
"#
    );
    assert!(
        check(mismatch.as_bytes()).is_err(),
        "mismatched update_texture_rgb ([{h}, {w}] vs [{h2}, {w2}]) must fail at compile time"
    );

    // 5. `knowledge/library/gpu.md` documents the new API and its `built:` frontmatter lists them.
    let doc = std::fs::read_to_string("../knowledge/library/gpu.md")
        .expect("read knowledge/library/gpu.md");
    let frontmatter = doc.split("---").nth(1).expect("gpu.md YAML frontmatter");
    for sym in [
        "Texture[h: Pos, w: Pos]",
        "texture_rgb",
        "update_texture_rgb",
        "draw_texture",
    ] {
        assert!(
            frontmatter.contains(sym),
            "knowledge/library/gpu.md frontmatter must list `{sym}`"
        );
        assert!(
            doc.contains(sym),
            "knowledge/library/gpu.md body must document `{sym}`"
        );
    }
}

fn gpu_texture_2d_offscreen_property_and_in_place_update() {
    let mut rng = crate::generate::run_seed().wrapping_add(0xC0DE_2D02);
    let th = (next_u64(&mut rng) % 3 + 1) as usize;
    let tw = (next_u64(&mut rng) % 3 + 1) as usize;
    let fh = (next_u64(&mut rng) % 4 + 3) as usize;
    let fw = (next_u64(&mut rng) % 4 + 3) as usize;

    // Pick a clip-space rectangle [min, max] with min < max covering part of the frame
    // so both inside and outside pixels are exercised.
    let x_choices: [f32; 5] = [-1.0, -0.5, 0.0, 0.5, 1.0];
    let ix0 = (next_u64(&mut rng) % 3) as usize;
    let ix1 = ix0 + 1 + (next_u64(&mut rng) % (4 - ix0) as u64) as usize;
    let iy0 = (next_u64(&mut rng) % 3) as usize;
    let iy1 = iy0 + 1 + (next_u64(&mut rng) % (4 - iy0) as u64) as usize;
    let min_x = x_choices[ix0];
    let max_x = x_choices[ix1];
    let min_y = x_choices[iy0];
    let max_y = x_choices[iy1];

    // Generate RGB pixels including out-of-range values (< 0.0 and > 1.0) to verify clamping.
    let gen_pixels = |rng: &mut u64| -> Vec<Vec<[f32; 3]>> {
        (0..th)
            .map(|_| {
                (0..tw)
                    .map(|_| {
                        let c0 = ((next_u64(rng) % 15) as f32 - 2.0) / 10.0; // -0.2 .. 1.2
                        let c1 = ((next_u64(rng) % 15) as f32 - 2.0) / 10.0;
                        let c2 = ((next_u64(rng) % 15) as f32 - 2.0) / 10.0;
                        [c0, c1, c2]
                    })
                    .collect()
            })
            .collect()
    };
    let p1 = gen_pixels(&mut rng);
    let p2 = gen_pixels(&mut rng);
    let clear = [0.125f32, 0.25f32, 0.375f32, 0.5f32];

    let p1_lit = fmt_rgb_literal(&p1);
    let p2_lit = fmt_rgb_literal(&p2);

    let source = format!(
        r#"use std.console (Console, print)
use std.gpu (Frame, Texture, Vec2, Vec4)
use std.gpu

fn dump(pixels: [{fh}, {fw}]Vec4) <Console, Alloc> {{
  loop r in 0..{fh} {{
    loop c in 0..{fw} {{
      p = pixels[r, c]
      print("{{p.x}},{{p.y}},{{p.z}},{{p.w}}")
    }}
  }}
}}

fn render() -> ([{fh}, {fw}]Vec4, [{fh}, {fw}]Vec4) <Gpu> {{
  p1: [{th}, {tw}, 3]f32 = {p1_lit}
  p2: [{th}, {tw}, 3]f32 = {p2_lit}
  mut tex: Texture[{th}, {tw}] = gpu.texture_rgb(p1)
  r1 = gpu.offscreen[{fh}, {fw}] {{ frame: mut Frame ->
    gpu.clear(mut frame, Vec4(x: {cr}, y: {cg}, z: {cb}, w: {ca}))
    gpu.draw_texture(mut frame, tex, Vec2(x: {min_x:.4}, y: {min_y:.4}), Vec2(x: {max_x:.4}, y: {max_y:.4}))
  }}
  gpu.update_texture_rgb(mut tex, p2)
  r2 = gpu.offscreen[{fh}, {fw}] {{ frame: mut Frame ->
    gpu.clear(mut frame, Vec4(x: {cr}, y: {cg}, z: {cb}, w: {ca}))
    gpu.draw_texture(mut frame, tex, Vec2(x: {min_x:.4}, y: {min_y:.4}), Vec2(x: {max_x:.4}, y: {max_y:.4}))
  }}
  (r1, r2)
}}

fn main() <Console, Alloc> {{
  (f1, f2) = gpu.cpu() {{ render() }}
  dump(f1)
  print("---")
  dump(f2)
}}
"#,
        cr = clear[0],
        cg = clear[1],
        cb = clear[2],
        ca = clear[3],
    );

    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    let outcome = scalar::run(&program);
    assert_eq!(outcome.status, 0, "scalar::run failed with status {}", outcome.status);
    let text = String::from_utf8(outcome.stdout).expect("utf8 stdout");
    let mut parts = text.split("---\n");
    let lines1: Vec<&str> = parts.next().unwrap().lines().collect();
    let lines2: Vec<&str> = parts.next().unwrap().lines().collect();
    assert_eq!(lines1.len(), fh * fw);
    assert_eq!(lines2.len(), fh * fw);

    let verify = |lines: &[&str], tex: &[Vec<[f32; 3]>], label: &str| {
        for r in 0..fh {
            let cy = 1.0f32 - ((r as f32 + 0.5) / fh as f32) * 2.0;
            for c in 0..fw {
                let cx = ((c as f32 + 0.5) / fw as f32) * 2.0 - 1.0;
                let vals: Vec<f32> = lines[r * fw + c]
                    .split(',')
                    .map(|v| v.parse::<f32>().expect("float"))
                    .collect();
                assert_eq!(vals.len(), 4);
                let expected = if cx >= min_x && cx <= max_x && cy >= min_y && cy <= max_y {
                    let u = (cx - min_x) / (max_x - min_x);
                    let v = (max_y - cy) / (max_y - min_y);
                    let tc = ((u * tw as f32).floor() as isize).clamp(0, (tw - 1) as isize) as usize;
                    let tr = ((v * th as f32).floor() as isize).clamp(0, (th - 1) as isize) as usize;
                    let rgb = tex[tr][tc];
                    [clamp01(rgb[0]), clamp01(rgb[1]), clamp01(rgb[2]), 1.0]
                } else {
                    clear
                };
                for k in 0..4 {
                    assert!(
                        (vals[k] - expected[k]).abs() < 1e-4,
                        "{label} pixel ({r},{c}) ch {k}: got {}, expected {}",
                        vals[k],
                        expected[k]
                    );
                }
            }
        }
    };
    verify(&lines1, &p1, "frame1");
    verify(&lines2, &p2, "frame2_after_update");
}

type DrawnTextureRecord = (u64, u32, u32, [f32; 2], [f32; 2], Vec<u8>);

struct WireTestBackend {
    uploaded: Vec<(u64, u32, u32, Vec<u8>)>,
    updated: Vec<(u64, u32, u32, Vec<u8>)>,
    blitted: Vec<(u64, u32, u32, Vec<u8>)>,
    drawn: Vec<DrawnTextureRecord>,
}

impl WireTestBackend {
    fn new() -> Self {
        Self {
            uploaded: Vec::new(),
            updated: Vec::new(),
            blitted: Vec::new(),
            drawn: Vec::new(),
        }
    }
}

impl WindowBackend for WireTestBackend {
    fn create(&mut self, _config: &WindowConfig) -> Result<u64, String> {
        Ok(1)
    }

    fn close(&mut self, _win_id: u64) {}

    fn next_event(&mut self, _win_id: u64) -> Result<WindowEvent, String> {
        Ok(WindowEvent::Close)
    }

    fn request_redraw(&mut self, _win_id: u64) {}

    fn window_size(&self, win_id: u64) -> Option<(u32, u32)> {
        (win_id == 1).then_some((64, 64))
    }

    fn upload_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgba8: &[u8],
    ) -> Result<(), String> {
        self.uploaded.push((tex_id, width, height, rgba8.to_vec()));
        Ok(())
    }

    fn update_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgba8: &[u8],
    ) -> Result<(), String> {
        self.updated.push((tex_id, width, height, rgba8.to_vec()));
        Ok(())
    }

    fn blit_buffer_to_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgb_f32: &[u8],
    ) -> Result<(), String> {
        self.blitted.push((tex_id, width, height, rgb_f32.to_vec()));
        Ok(())
    }

    fn present_frame(
        &mut self,
        _win_id: u64,
        _clear_color: [f32; 4],
        _draws: &[HostDraw<'_>],
    ) -> Result<(), String> {
        Ok(())
    }

    fn present_frame_ops(
        &mut self,
        _win_id: u64,
        _clear_color: [f32; 4],
        ops: &[HostFrameOp<'_>],
    ) -> Result<(), String> {
        for op in ops {
            if let HostFrameOp::Texture(td) = op {
                self.drawn.push((
                    td.tex_id,
                    td.width,
                    td.height,
                    td.min,
                    td.max,
                    td.rgba8.to_vec(),
                ));
            }
        }
        Ok(())
    }
}

struct ReadWriteBuf {
    reader: Cursor<Vec<u8>>,
    written: Vec<u8>,
}

impl std::io::Read for ReadWriteBuf {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reader.read(buf)
    }
}

impl std::io::Write for ReadWriteBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.written.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn gpu_texture_2d_shader_and_wire_protocol() {
    // 1. Validate SPIR-V 1.3 textured-quad shaders structurally.
    let (vs, fs) = textured_quad_spirv();
    assert_eq!(vs[0], SPIRV_MAGIC);
    assert_eq!(vs[1], SPIRV_VERSION_1_3);
    assert_eq!(fs[0], SPIRV_MAGIC);
    assert_eq!(fs[1], SPIRV_VERSION_1_3);
    // Fragment shader contains OpTypeImage (25), OpTypeSampledImage (27), OpImageSampleImplicitLod (87).
    let has_op = |words: &[u32], target_op: u16| -> bool {
        let mut i = 5usize;
        while i < words.len() {
            let op = (words[i] & 0xFFFF) as u16;
            let count = (words[i] >> 16) as usize;
            assert!(count >= 1 && i + count <= words.len());
            if op == target_op {
                return true;
            }
            i += count;
        }
        false
    };
    assert!(has_op(&fs, 25), "fragment SPIR-V must contain OpTypeImage");
    assert!(
        has_op(&fs, 27),
        "fragment SPIR-V must contain OpTypeSampledImage"
    );
    assert!(
        has_op(&fs, 87),
        "fragment SPIR-V must contain OpImageSampleImplicitLod"
    );

    // 2. Validate MSL textured-quad shader and 2-triangle (6-vertex, 96-byte) quad geometry.
    assert!(TEXTURED_QUAD_MSL_SOURCE.contains("texture2d<float>"));
    assert!(TEXTURED_QUAD_MSL_SOURCE.contains("tex.sample"));
    assert!(TEXTURED_QUAD_MSL_SOURCE.contains("smith_tex_quad_vs"));
    assert!(TEXTURED_QUAD_MSL_SOURCE.contains("smith_tex_quad_fs"));
    let quad = textured_quad_vertex_bytes([-0.5, -0.25], [0.75, 0.5]);
    assert_eq!(quad.len(), 96);

    // 3. Validate RGB f32 -> clamped RGBA8 conversion.
    let mut rgb_bytes = Vec::new();
    for &v in &[-0.5f32, 0.5, 1.5] {
        rgb_bytes.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(rgb_f32_bytes_to_rgba8(&rgb_bytes), vec![0, 128, 255, 255]);

    // 4. Validate window-channel wire protocol for upload, update, and draw_texture in-process.
    let mut req = Vec::new();
    // Create window
    req.extend_from_slice(&OP_WIN_CREATE.to_le_bytes());
    req.extend_from_slice(&64u32.to_le_bytes());
    req.extend_from_slice(&64u32.to_le_bytes());
    req.extend_from_slice(&1u32.to_le_bytes());
    req.push(b't');
    // Upload 1x1 red texture
    req.extend_from_slice(&OP_WIN_UPLOAD_TEXTURE.to_le_bytes());
    req.extend_from_slice(&1u32.to_le_bytes());
    req.extend_from_slice(&1u32.to_le_bytes());
    req.extend_from_slice(&12u32.to_le_bytes());
    for v in [1.0f32, 0.0, 0.0] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    // Update texture 1 to green
    req.extend_from_slice(&OP_WIN_UPDATE_TEXTURE.to_le_bytes());
    req.extend_from_slice(&1u64.to_le_bytes());
    req.extend_from_slice(&1u32.to_le_bytes());
    req.extend_from_slice(&1u32.to_le_bytes());
    req.extend_from_slice(&12u32.to_le_bytes());
    for v in [0.0f32, 1.0, 0.0] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    // Begin frame, clear, draw_texture, end frame
    req.extend_from_slice(&OP_WIN_BEGIN_FRAME.to_le_bytes());
    req.extend_from_slice(&1u64.to_le_bytes());
    req.extend_from_slice(&OP_WIN_CLEAR.to_le_bytes());
    for v in [0.0f32, 0.0, 0.0, 1.0] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    req.extend_from_slice(&OP_WIN_DRAW_TEXTURE.to_le_bytes());
    req.extend_from_slice(&1u64.to_le_bytes());
    for v in [-0.5f32, -0.5, 0.5, 0.5] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    req.extend_from_slice(&OP_WIN_END_FRAME.to_le_bytes());
    req.extend_from_slice(&1u64.to_le_bytes());

    let stream = ReadWriteBuf {
        reader: Cursor::new(req),
        written: Vec::new(),
    };
    let backend = serve_stream_with_backend(stream, WireTestBackend::new());
    assert_eq!(backend.uploaded.len(), 1);
    assert_eq!(backend.uploaded[0], (1, 1, 1, vec![255, 0, 0, 255]));
    assert_eq!(backend.updated.len(), 1);
    assert_eq!(backend.updated[0], (1, 1, 1, vec![0, 255, 0, 255]));
    assert_eq!(backend.drawn.len(), 1);
    assert_eq!(
        backend.drawn[0],
        (1, 1, 1, [-0.5, -0.5], [0.5, 0.5], vec![0, 255, 0, 255])
    );
}

fn verify_quad_rgba8(rgba: &[u8], w: u32, h: u32, expected_inside: [u8; 4], expected_outside: [u8; 4]) {
    let px = |r: u32, c: u32| -> [u8; 4] {
        let i = ((r * w + c) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    // Quad is placed in top-right quadrant [0.0, 0.0] .. [1.0, 1.0].
    // Center of top-right quadrant (row = h/4, col = 3*w/4) must be inside.
    let inside = px(h / 4, (3 * w) / 4);
    for k in 0..4 {
        assert!(
            (i16::from(inside[k]) - i16::from(expected_inside[k])).abs() <= 2,
            "inside pixel ch {k}: got {:?}, expected {:?}",
            inside,
            expected_inside
        );
    }
    // Center of bottom-left quadrant (row = 3*h/4, col = w/4) must be clear color.
    let outside = px((3 * h) / 4, w / 4);
    for k in 0..4 {
        assert!(
            (i16::from(outside[k]) - i16::from(expected_outside[k])).abs() <= 2,
            "outside pixel ch {k}: got {:?}, expected {:?}",
            outside,
            expected_outside
        );
    }
}

fn gpu_texture_2d_vulkan_and_metal_native_quad() {
    let initial_rgba: [u8; 16] = [
        255, 0, 0, 255, 255, 0, 0, 255, // row 0: red
        255, 0, 0, 255, 255, 0, 0, 255, // row 1: red
    ];
    let updated_rgba: [u8; 16] = [
        0, 255, 0, 255, 0, 255, 0, 255, // row 0: green
        0, 255, 0, 255, 0, 255, 0, 255, // row 1: green
    ];
    let clear = [0.0f32, 0.0, 1.0, 1.0];
    let clear_u8 = [0, 0, 255, 255];

    if let Some(mut vk) = VulkanContext::new() {
        let mut tex = vk
            .create_texture_rgba8(2, 2, &initial_rgba)
            .expect("Vulkan create_texture_rgba8");
        let frame1 = vk
            .render_offscreen_ops(
                16,
                16,
                clear,
                &[VulkanFrameOp::Texture(VulkanTextureDraw {
                    texture: &tex,
                    min: [0.0, 0.0],
                    max: [1.0, 1.0],
                })],
            )
            .expect("Vulkan render_offscreen_ops (initial)");
        verify_quad_rgba8(&frame1, 16, 16, [255, 0, 0, 255], clear_u8);

        vk.update_texture_rgba8(&mut tex, &updated_rgba)
            .expect("Vulkan update_texture_rgba8");
        let frame2 = vk
            .render_offscreen_ops(
                16,
                16,
                clear,
                &[VulkanFrameOp::Texture(VulkanTextureDraw {
                    texture: &tex,
                    min: [0.0, 0.0],
                    max: [1.0, 1.0],
                })],
            )
            .expect("Vulkan render_offscreen_ops (updated)");
        verify_quad_rgba8(&frame2, 16, 16, [0, 255, 0, 255], clear_u8);
        vk.destroy_texture(tex);
    } else {
        eprintln!("vulkan native 2D texture test skipped: no Vulkan device");
    }

    if let Some(mut mtl) = MetalContext::new() {
        let mut tex = mtl
            .create_texture_rgba8(2, 2, &initial_rgba)
            .expect("Metal create_texture_rgba8");
        let frame1 = mtl
            .render_offscreen_ops(
                16,
                16,
                clear,
                &[MslFrameOp::Texture(MslTextureDraw {
                    texture: &tex,
                    min: [0.0, 0.0],
                    max: [1.0, 1.0],
                })],
            )
            .expect("Metal render_offscreen_ops (initial)");
        verify_quad_rgba8(&frame1, 16, 16, [255, 0, 0, 255], clear_u8);

        mtl.update_texture_rgba8(&mut tex, &updated_rgba)
            .expect("Metal update_texture_rgba8");
        let frame2 = mtl
            .render_offscreen_ops(
                16,
                16,
                clear,
                &[MslFrameOp::Texture(MslTextureDraw {
                    texture: &tex,
                    min: [0.0, 0.0],
                    max: [1.0, 1.0],
                })],
            )
            .expect("Metal render_offscreen_ops (updated)");
        verify_quad_rgba8(&frame2, 16, 16, [0, 255, 0, 255], clear_u8);
    } else {
        eprintln!("metal native 2D texture test skipped: no Metal device");
    }
}

fn gpu_texture_2d_standalone_build_and_window_ipc() {
    let Some(host) = Target::host() else {
        eprintln!("skipping gpu_texture_2d_standalone_build_and_window_ipc: unknown host");
        return;
    };

    // 1. Standalone executable using `gpu.cpu()` + `gpu.offscreen` + `texture_rgb` + `update_texture_rgb` + `draw_texture`.
    let standalone_src = r#"use std.console (Console, print)
use std.gpu (Frame, Texture, Vec2, Vec4)
use std.gpu

fn main() <Console, Alloc> {
  (a, b) = gpu.cpu() {
    p1: [2, 2, 3]f32 = [
      [[1.5, -0.5, 0.25], [0.0, 1.0, 0.0]],
      [[0.0, 0.0, 1.0], [0.5, 0.5, 0.5]],
    ]
    p2: [2, 2, 3]f32 = [
      [[0.0, 0.5, 1.0], [1.0, 0.0, 0.0]],
      [[0.25, 0.75, 0.0], [1.0, 1.0, 1.0]],
    ]
    mut tex: Texture[2, 2] = gpu.texture_rgb(p1)
    f1 = gpu.offscreen[2, 2] { frame: mut Frame ->
      gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
      gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    gpu.update_texture_rgb(mut tex, p2)
    f2 = gpu.offscreen[2, 2] { frame: mut Frame ->
      gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
      gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    (f1, f2)
  }
  print("{a[0, 0].x},{a[0, 0].y},{a[0, 0].z},{a[0, 0].w}")
  print("{b[0, 0].x},{b[0, 0].y},{b[0, 0].z},{b[0, 0].w}")
}
"#;
    let eval_prog = lower(standalone_src.as_bytes()).expect("lower standalone texture program");
    let eval_outcome = scalar::run(&eval_prog);
    assert_eq!(eval_outcome.status, 0);
    let expected = eval_outcome.stdout;
    let exe_bytes = compile(standalone_src.as_bytes(), host).expect("compile standalone texture");
    let exe_path = crate::scratch::path(&host.executable_name("gpu_tex2d_standalone"));
    crate::executable::write(&exe_path, &exe_bytes);
    let mut cmd = std::process::Command::new(&exe_path);
    cmd.env_remove("SMITH_WINDOW_FD");
    let out = crate::clock::output_within(&mut cmd, true).expect("run standalone texture exe");
    assert!(
        out.status.success(),
        "standalone texture exe failed: {:?}",
        out.status
    );
    assert_eq!(out.stdout, expected);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "1.0,0.0,0.25,1.0\n0.0,0.5,1.0,1.0\n"
    );

    // 2. End-to-end native window IPC round-trip with both unboxed (2x2) and boxed (8x8) textures.
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::net::UnixStream;
        use std::os::unix::process::CommandExt;

        unsafe extern "C" {
            fn dup2(from: i32, to: i32) -> i32;
            fn fcntl(fd: i32, command: i32, argument: i32) -> i32;
        }
        const F_SETFD: i32 = 2;

        let win_src = r#"use std.gpu (Frame, Texture, Vec2, Vec4)
use std.gpu
use std.window (Event, Win, Window)
use std.window

fn main() <Window, Gpu, Diverge> {
  small1: [2, 2, 3]f32 = for _r, _c, k { if k == 0 { 1.0 } else { 0.0 } }
  small2: [2, 2, 3]f32 = for _r, _c, k { if k == 1 { 1.0 } else { 0.0 } }
  big1: [8, 8, 3]f32 = for _r, _c, k { if k == 2 { 1.0 } else { 0.0 } }
  mut t_small: Texture[2, 2] = gpu.texture_rgb(small1)
  t_big: Texture[8, 8] = gpu.texture_rgb(big1)
  gpu.update_texture_rgb(mut t_small, small2)
  window.open("TexIPC", 64, 64) { win: mut Win ->
    window.render(mut win) { frame: mut Frame ->
      gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
      gpu.draw_texture(mut frame, t_small, Vec2(x: -1.0, y: 0.0), Vec2(x: 0.0, y: 1.0))
      gpu.draw_texture(mut frame, t_big, Vec2(x: 0.0, y: -1.0), Vec2(x: 1.0, y: 0.0))
    }
    _ = window.next_event(mut win)
  }
}
"#;
        let win_bytes = compile(win_src.as_bytes(), host).expect("compile window texture ipc");
        let win_path = crate::scratch::path(&host.executable_name("gpu_tex2d_ipc"));
        crate::executable::write(&win_path, &win_bytes);

        let (client_sock, server_sock) = UnixStream::pair().expect("UnixStream::pair");
        let server_handle =
            std::thread::spawn(move || serve_stream_with_backend(server_sock, WireTestBackend::new()));

        let mut cmd = std::process::Command::new(&win_path);
        cmd.env("SMITH_WINDOW_FD", "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let from_fd = client_sock.as_raw_fd();
        unsafe {
            cmd.pre_exec(move || {
                if from_fd == WINDOW_FD {
                    fcntl(WINDOW_FD, F_SETFD, 0);
                } else if dup2(from_fd, WINDOW_FD) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().expect("spawn window texture ipc exe");
        drop(client_sock);
        let output = child.wait_with_output().expect("wait window texture ipc exe");
        let backend = server_handle.join().expect("join mock window server");
        assert!(
            output.status.success(),
            "window texture ipc exe failed: {:?}",
            output.status
        );
        assert_eq!(backend.uploaded.len(), 2);
        assert_eq!(backend.uploaded[0].1, 2);
        assert_eq!(backend.uploaded[0].2, 2);
        assert_eq!(&backend.uploaded[0].3[0..4], &[255, 0, 0, 255]);
        assert_eq!(backend.uploaded[1].1, 8);
        assert_eq!(backend.uploaded[1].2, 8);
        assert_eq!(&backend.uploaded[1].3[0..4], &[0, 0, 255, 255]);
        assert_eq!(backend.updated.len(), 1);
        assert_eq!(&backend.updated[0].3[0..4], &[0, 255, 0, 255]);
        assert_eq!(backend.drawn.len(), 2);
        assert_eq!(backend.drawn[0].3, [-1.0, 0.0]);
        assert_eq!(backend.drawn[0].4, [0.0, 1.0]);
        assert_eq!(&backend.drawn[0].5[0..4], &[0, 255, 0, 255]);
        assert_eq!(backend.drawn[1].3, [0.0, -1.0]);
        assert_eq!(backend.drawn[1].4, [1.0, 0.0]);
        assert_eq!(&backend.drawn[1].5[0..4], &[0, 0, 255, 255]);
    }
}

fn blit_buffer_to_texture_api_and_cpu_offscreen_parity() {
    // 1. Valid `blit_buffer_to_texture` with lent `Buffer` (reused across calls),
    //    `gpu.run` update, clamping (< 0.0, > 1.0), and NaN -> 0.0 parity.
    let src = r#"use std.console (Console, print)
use std.gpu (Buffer, Frame, Texture, Vec2, Vec4)
use std.gpu

fn main() <Console, Alloc> {
  frames = gpu.cpu {
    init: [2, 2, 3]f32 = [
      [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
      [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
    ]
    mut tex: Texture[2, 2] = gpu.texture_rgb(init)
    nan_val: f32 = 0.0 / 0.0
    raw: [2, 2, 3]f32 = [
      [[-0.5, 0.5, 1.5], [nan_val, 0.25, 0.75]],
      [[0.0, 1.0, -10.0], [0.5 / 255.0, 100.0, nan_val]],
    ]
    mut buf: Buffer[[2, 2, 3]f32] = gpu.upload(raw)
    // First blit (lends `buf` without consuming it).
    gpu.blit_buffer_to_texture(mut tex, buf)
    f1 = gpu.offscreen[2, 2] { frame: mut Frame ->
      gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
      gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    // Mutate `buf` via `gpu.run` and blit again.
    _ = gpu.run(mut buf) { cur ->
      next = for r, c, ch { cur[r, c, ch] * 0.5 }
      (next, 0.0)
    }
    gpu.blit_buffer_to_texture(mut tex, buf)
    f2 = gpu.offscreen[2, 2] { frame: mut Frame ->
      gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
      gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    (f1, f2)
  }
  (f1, f2) = frames
  loop r in 0..2 {
    loop c in 0..2 {
      p = f1[r, c]
      print("{p.x},{p.y},{p.z},{p.w}")
    }
  }
  loop r in 0..2 {
    loop c in 0..2 {
      p = f2[r, c]
      print("{p.x},{p.y},{p.z},{p.w}")
    }
  }
}
"#;
    check(src.as_bytes()).unwrap_or_else(|e| panic!("blit_buffer_to_texture check failed: {e:?}"));
    let prog =
        lower(src.as_bytes()).unwrap_or_else(|e| panic!("blit_buffer_to_texture lower failed: {e:?}"));
    let outcome = scalar::run(&prog);
    assert_eq!(outcome.status, 0);
    let stdout = String::from_utf8(outcome.stdout).expect("utf8 stdout");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 8, "expected 8 pixel lines, got {lines:?}");

    let raw_f32: [f32; 12] = [
        -0.5,
        0.5,
        1.5,
        f32::NAN,
        0.25,
        0.75,
        0.0,
        1.0,
        -10.0,
        0.5 / 255.0,
        100.0,
        f32::NAN,
    ];
    let mut raw_bytes = Vec::with_capacity(48);
    for v in raw_f32 {
        raw_bytes.extend_from_slice(&v.to_le_bytes());
    }
    let expected_f1_rgba = rgb_f32_bytes_to_rgba8(&raw_bytes);

    let mut scaled_bytes = Vec::with_capacity(48);
    for v in raw_f32 {
        scaled_bytes.extend_from_slice(&(v * 0.5).to_le_bytes());
    }
    let expected_f2_rgba = rgb_f32_bytes_to_rgba8(&scaled_bytes);

    let parse_rgba8 = |line: &str| -> [u8; 4] {
        let vals: Vec<f32> = line
            .split(',')
            .map(|s| s.parse::<f32>().expect("f32 pixel component"))
            .collect();
        assert_eq!(vals.len(), 4);
        [
            (vals[0] * 255.0 + 0.5) as u8,
            (vals[1] * 255.0 + 0.5) as u8,
            (vals[2] * 255.0 + 0.5) as u8,
            (vals[3] * 255.0 + 0.5) as u8,
        ]
    };

    for px in 0..4 {
        let got1 = parse_rgba8(lines[px]);
        let exp1 = &expected_f1_rgba[px * 4..(px + 1) * 4];
        assert_eq!(got1.as_slice(), exp1, "f1 pixel {px} mismatch");

        let got2 = parse_rgba8(lines[4 + px]);
        let exp2 = &expected_f2_rgba[px * 4..(px + 1) * 4];
        assert_eq!(got2.as_slice(), exp2, "f2 pixel {px} mismatch");
    }

    // 2. Compile-time dimension mismatch between Texture and Buffer is refused.
    let mismatch = r#"use std.gpu (Buffer, Texture)
use std.gpu

fn main() <Gpu> {
  p1: [2, 2, 3]f32 = for _r, _c, _k { 0.5 }
  p2: [2, 3, 3]f32 = for _r, _c, _k { 0.25 }
  mut tex: Texture[2, 2] = gpu.texture_rgb(p1)
  buf: Buffer[[2, 3, 3]f32] = gpu.upload(p2)
  gpu.blit_buffer_to_texture(mut tex, buf)
}
"#;
    assert!(
        check(mismatch.as_bytes()).is_err(),
        "mismatched blit_buffer_to_texture dimensions must fail at compile time"
    );

    // 3. Validate built-in MSL and SPIR-V blit compute shaders.
    assert!(BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE.contains("smith_blit_rgb_f32_to_rgba8"));
    assert!(BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE.contains("texture2d<float, access::write>"));
    assert!(BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE.contains("dst.write("));

    let cs = blit_rgb_f32_to_rgba8_spirv();
    assert_eq!(cs[0], SPIRV_MAGIC);
    assert_eq!(cs[1], SPIRV_VERSION_1_3);
    let mut i = 5usize;
    let mut has_type_image = false;
    let mut has_query_size = false;
    let mut has_image_write = false;
    while i < cs.len() {
        let op = (cs[i] & 0xFFFF) as u16;
        let count = (cs[i] >> 16) as usize;
        assert!(count >= 1 && i + count <= cs.len());
        match op {
            25 => has_type_image = true,
            104 => has_query_size = true,
            99 => has_image_write = true,
            _ => {}
        }
        i += count;
    }
    assert!(has_type_image, "blit SPIR-V must contain OpTypeImage");
    assert!(has_query_size, "blit SPIR-V must contain OpImageQuerySize");
    assert!(has_image_write, "blit SPIR-V must contain OpImageWrite");

    // 4. `knowledge/library/gpu.md` documents `blit_buffer_to_texture` in frontmatter & table.
    let doc = std::fs::read_to_string("../knowledge/library/gpu.md")
        .expect("read knowledge/library/gpu.md");
    let frontmatter = doc.split("---").nth(1).expect("gpu.md YAML frontmatter");
    assert!(
        frontmatter.contains("blit_buffer_to_texture"),
        "knowledge/library/gpu.md frontmatter must list `blit_buffer_to_texture`"
    );
    assert!(
        doc.contains("| `blit_buffer_to_texture` |"),
        "knowledge/library/gpu.md What it holds table must list `blit_buffer_to_texture`"
    );
}

fn blit_buffer_to_texture_native_gpu_zero_copy() {
    let initial_rgba: [u8; 16] = [
        255, 0, 0, 255, 255, 0, 0, 255, // row 0: red
        255, 0, 0, 255, 255, 0, 0, 255, // row 1: red
    ];
    let src_f32: [f32; 12] = [
        -0.5,
        0.5,
        1.5, // (0,0) -> [0, 128, 255, 255]
        f32::NAN,
        0.25,
        0.75, // (0,1) -> [0, 64, 191, 255]
        0.0,
        1.0,
        -10.0, // (1,0) -> [0, 255, 0, 255]
        0.5 / 255.0,
        100.0,
        f32::NAN, // (1,1) -> [1, 255, 0, 255]
    ];
    let mut src_bytes = Vec::with_capacity(48);
    for v in src_f32 {
        src_bytes.extend_from_slice(&v.to_le_bytes());
    }
    let expected_rgba = rgb_f32_bytes_to_rgba8(&src_bytes);
    let clear = [0.0f32, 0.0, 0.0, 1.0];

    let check_2x2_rendered_4x4 = |frame: &[u8], backend_name: &str| {
        // 4x4 frame with 2x2 nearest-sampled texture mapped to [-1, 1] x [-1, 1]:
        // centers of the 4 quadrants are (row 0, col 0) -> texel (0,0),
        // (row 0, col 3) -> texel (0,1), (row 3, col 0) -> texel (1,0),
        // (row 3, col 3) -> texel (1,1).
        let samples = [(0u32, 0u32, 0usize), (0, 3, 1), (3, 0, 2), (3, 3, 3)];
        for (r, c, tex_idx) in samples {
            let off = ((r * 4 + c) * 4) as usize;
            let got = &frame[off..off + 4];
            let exp = &expected_rgba[tex_idx * 4..(tex_idx + 1) * 4];
            assert_eq!(
                got, exp,
                "{backend_name} blit_buffer_to_texture pixel ({r},{c}) / texel {tex_idx} mismatch"
            );
        }
    };

    if let Some(mut vk) = VulkanContext::new() {
        let mut tex = vk
            .create_texture_rgba8(2, 2, &initial_rgba)
            .expect("Vulkan create_texture_rgba8");
        let buf = vk.upload(&src_bytes).expect("Vulkan upload rgb f32 buffer");
        let before = vk.stats();
        vk.blit_buffer_to_texture(&mut tex, &buf)
            .expect("Vulkan blit_buffer_to_texture");
        let after = vk.stats();
        assert_eq!(
            after.downloads - before.downloads,
            0,
            "Vulkan blit must do zero host downloads"
        );
        assert_eq!(
            after.uploads - before.uploads,
            0,
            "Vulkan blit must do zero host uploads"
        );
        assert_eq!(
            after.dispatches - before.dispatches,
            1,
            "Vulkan blit must dispatch 1 compute pass"
        );

        let frame = vk
            .render_offscreen_ops(
                4,
                4,
                clear,
                &[VulkanFrameOp::Texture(VulkanTextureDraw {
                    texture: &tex,
                    min: [-1.0, -1.0],
                    max: [1.0, 1.0],
                })],
            )
            .expect("Vulkan render_offscreen_ops after blit");
        check_2x2_rendered_4x4(&frame, "Vulkan");

        // Size mismatch must return an error.
        let bad_buf = vk.upload(&[0u8; 12]).expect("Vulkan upload small buffer");
        assert!(vk.blit_buffer_to_texture(&mut tex, &bad_buf).is_err());
        vk.destroy_buffer(bad_buf);
        vk.destroy_buffer(buf);
        vk.destroy_texture(tex);
    } else {
        eprintln!("vulkan zero-copy blit_buffer_to_texture test skipped: no Vulkan device");
    }

    if let Some(mut mtl) = MetalContext::new() {
        let mut tex = mtl
            .create_texture_rgba8(2, 2, &initial_rgba)
            .expect("Metal create_texture_rgba8");
        let buf = mtl.upload(&src_bytes).expect("Metal upload rgb f32 buffer");
        mtl.reset_stats();
        mtl.blit_buffer_to_texture(&mut tex, &buf)
            .expect("Metal blit_buffer_to_texture");
        let stats = mtl.stats();
        assert_eq!(stats.downloads, 0, "Metal blit must do zero host downloads");
        assert_eq!(stats.uploads, 0, "Metal blit must do zero host uploads");
        assert_eq!(stats.dispatches, 1, "Metal blit must dispatch 1 compute pass");

        let frame = mtl
            .render_offscreen_ops(
                4,
                4,
                clear,
                &[MslFrameOp::Texture(MslTextureDraw {
                    texture: &tex,
                    min: [-1.0, -1.0],
                    max: [1.0, 1.0],
                })],
            )
            .expect("Metal render_offscreen_ops after blit");
        check_2x2_rendered_4x4(&frame, "Metal");

        // Size mismatch must return an error.
        let bad_buf = mtl.upload(&[0u8; 12]).expect("Metal upload small buffer");
        assert!(mtl.blit_buffer_to_texture(&mut tex, &bad_buf).is_err());
        mtl.destroy_buffer(bad_buf);
        mtl.destroy_buffer(buf);
    } else {
        eprintln!("metal zero-copy blit_buffer_to_texture test skipped: no Metal device");
    }

    // Standalone executable end-to-end check on host target.
    if let Some(host) = Target::host() {
        let standalone_src = r#"use std.console (Console, print)
use std.gpu (Buffer, Frame, Texture, Vec2, Vec4)
use std.gpu

fn main() <Console, Alloc> {
  px = gpu.cpu {
    init: [1, 1, 3]f32 = [[[0.0, 0.0, 0.0]]]
    mut tex: Texture[1, 1] = gpu.texture_rgb(init)
    nan_val: f32 = 0.0 / 0.0
    p1: [1, 1, 3]f32 = [[[-0.25, 0.5, 2.0]]]
    buf: Buffer[[1, 1, 3]f32] = gpu.upload(p1)
    gpu.blit_buffer_to_texture(mut tex, buf)
    f1 = gpu.offscreen[1, 1] { frame: mut Frame ->
      gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    p2: [1, 1, 3]f32 = [[[nan_val, 0.25, 1.0]]]
    buf2: Buffer[[1, 1, 3]f32] = gpu.upload(p2)
    gpu.blit_buffer_to_texture(mut tex, buf2)
    f2 = gpu.offscreen[1, 1] { frame: mut Frame ->
      gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    (f1[0, 0], f2[0, 0])
  }
  (a, b) = px
  print("{a.x},{a.y},{a.z},{a.w}")
  print("{b.x},{b.y},{b.z},{b.w}")
}
"#;
        let eval_prog = lower(standalone_src.as_bytes()).expect("lower standalone blit");
        let eval_out = scalar::run(&eval_prog);
        assert_eq!(eval_out.status, 0);
        let exe_bytes = compile(standalone_src.as_bytes(), host).expect("compile standalone blit");
        let exe_path = crate::scratch::path(&host.executable_name("gpu_blit_standalone"));
        crate::executable::write(&exe_path, &exe_bytes);
        let mut cmd = std::process::Command::new(&exe_path);
        cmd.env_remove("SMITH_WINDOW_FD");
        let out = crate::clock::output_within(&mut cmd, true).expect("run standalone blit exe");
        assert!(out.status.success(), "standalone blit exe failed: {:?}", out.status);
        assert_eq!(out.stdout, eval_out.stdout);
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "0.0,0.5,1.0,1.0\n0.0,0.25,1.0,1.0\n"
        );
    }
}

fn program_calls_function(prog: &scalar::Program, target_name: &str) -> bool {
    prog.functions.iter().any(|f| {
        f.blocks.iter().any(|b| {
            b.instructions.iter().any(|inst| {
                matches!(
                    inst.op,
                    scalar::Op::Call { function, .. }
                        if prog.functions.get(function).is_some_and(|g| g.name == target_name)
                )
            })
        })
    })
}

fn start_calls_function(prog: &scalar::Program, target_name: &str) -> bool {
    let Some(start_fn) = prog.functions.get(prog.main) else {
        return false;
    };
    start_fn.blocks.iter().any(|b| {
        b.instructions.iter().any(|inst| {
            matches!(
                inst.op,
                scalar::Op::Call { function, .. }
                    if prog.functions.get(function).is_some_and(|g| g.name == target_name)
            )
        })
    })
}

fn gpu_buffer_auto_free_ir_and_semantics() {
    // 1. Dropping a `Buffer[T]` without `gpu.download` emits `<gpu_free>`.
    let drop_only = r#"use std.gpu (Buffer)
use std.gpu

fn main() <Gpu> {
  xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  buf: Buffer[[4]f32] = gpu.upload(xs)
  _ = gpu.read(buf)
}
"#;
    let prog_drop = lower(drop_only.as_bytes()).expect("lower drop-only Buffer program");
    assert!(
        program_calls_function(&prog_drop, "<gpu_free>"),
        "dropping std.gpu.Buffer[T] must emit <gpu_free>"
    );

    // 2. Taking a `Buffer[T]` into `gpu.download(take buf)` frees via `<gpu_download>`
    //    and must NOT emit a second `<gpu_free>` in `main`.
    let download_only = r#"use std.gpu (Buffer)
use std.gpu

fn main() <Gpu> {
  xs: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  buf: Buffer[[4]f32] = gpu.upload(xs)
  _ = gpu.download(take buf)
}
"#;
    let prog_dl = lower(download_only.as_bytes()).expect("lower download-only Buffer program");
    assert!(
        start_calls_function(&prog_dl, "<gpu_download>"),
        "gpu.download(take buf) must emit <gpu_download>"
    );
    assert!(
        !start_calls_function(&prog_dl, "<gpu_free>"),
        "gpu.download(take buf) must not double-free via <gpu_free>"
    );

    // 3. Overwritten `mut`, conditional branches, struct/tuple/enum-held `Buffer[T]`,
    //    and `HalfBuffer` all check, lower, evaluate cleanly, and compile on all targets.
    let complex_src = r#"use std.console (Console, print)
use std.gpu (Buffer, HalfBuffer)
use std.gpu

struct Holder {
  buf: Buffer[[4]f32]
}

enum MaybeBuf {
  none
  some: Buffer[[4]f32]
}

fn main() <Console, Alloc> {
  res = gpu.cpu {
    a: [4]f32 = [1.0, 2.0, 3.0, 4.0]
    b: [4]f32 = [5.0, 6.0, 7.0, 8.0]
    // Overwrite mut Buffer[T] (old handle freed before new is assigned).
    mut mb: Buffer[[4]f32] = gpu.upload(a)
    mb = gpu.upload(b)
    v1 = gpu.download(take mb)

    // Conditional branch: one branch downloads, one drops.
    mut acc: f32 = v1[0]
    loop i in 0..4 {
      tmp: Buffer[[4]f32] = gpu.upload(a)
      if i % 2 == 0 {
        dl = gpu.download(take tmp)
        acc = acc + dl[1]
      } else {
        peek = gpu.read(tmp)
        acc = acc + peek[2]
      }
    }

    // Struct, tuple, and enum holding Buffer[T] dropped at end of scope.
    h = Holder(buf: gpu.upload(a))
    pair = (gpu.upload(b), 1)
    eb: MaybeBuf = .some(gpu.upload(a))
    hb: HalfBuffer[[4]u16] = gpu.upload_f16(a)
    _ = gpu.read(h.buf)
    (pbuf, _tag) = pair
    _ = gpu.read(pbuf)
    e_val: f32 = match eb {
      .none { 0.0 }
      .some(inner) { gpu.read(inner)[0] }
    }
    _ = e_val
    _ = gpu.download_f16(take hb)
    acc
  }
  print("{res}")
}
"#;
    check(complex_src.as_bytes()).expect("check complex Buffer drop program");
    let prog = lower(complex_src.as_bytes()).expect("lower complex Buffer drop program");
    assert!(
        program_calls_function(&prog, "<gpu_free>"),
        "complex Buffer drop program must emit <gpu_free>"
    );
    let outcome = scalar::run(&prog);
    assert_eq!(outcome.status, 0);
    // 5.0 + 2.0 + 3.0 + 2.0 + 3.0 = 15.0
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "15.0\n");

    for &target in Target::ALL {
        compile(complex_src.as_bytes(), target)
            .unwrap_or_else(|e| panic!("complex Buffer drop failed to compile for {target:?}: {e:?}"));
    }
}

fn blit_buffer_to_texture_native_ir_and_all_targets() {
    // 1. Direct `gpu.blit_buffer_to_texture(mut tex, buf)` lowers to
    //    `<window_blit_buffer_to_texture>` (and not `<window_update_texture>`).
    let direct_src = r#"use std.gpu (Buffer, Texture)
use std.gpu

fn main() <Gpu> {
  p1: [2, 2, 3]f32 = for _r, _c, _k { 0.0 }
  p2: [2, 2, 3]f32 = for _r, _c, _k { 0.5 }
  mut tex: Texture[2, 2] = gpu.texture_rgb(p1)
  buf: Buffer[[2, 2, 3]f32] = gpu.upload(p2)
  gpu.blit_buffer_to_texture(mut tex, buf)
}
"#;
    let prog = lower(direct_src.as_bytes()).expect("lower direct blit_buffer_to_texture");
    assert!(
        program_calls_function(&prog, "<window_blit_buffer_to_texture>"),
        "gpu.blit_buffer_to_texture must lower to <window_blit_buffer_to_texture>"
    );
    assert!(
        !program_calls_function(&prog, "<window_update_texture>"),
        "direct gpu.blit_buffer_to_texture must not call <window_update_texture>"
    );

    // 2. Struct-field `mut state.tex` also works cleanly and matches offscreen pixels.
    let field_src = r#"use std.console (Console, print)
use std.gpu (Buffer, Frame, Texture, Vec2, Vec4)
use std.gpu

struct State {
  tex: Texture[1, 1]
}

fn main() <Console, Alloc> {
  px = gpu.cpu {
    init: [1, 1, 3]f32 = [[[0.0, 0.0, 0.0]]]
    mut state = State(tex: gpu.texture_rgb(init))
    rgb: [1, 1, 3]f32 = [[[0.25, 0.5, 0.75]]]
    buf: Buffer[[1, 1, 3]f32] = gpu.upload(rgb)
    gpu.blit_buffer_to_texture(mut state.tex, buf)
    frame = gpu.offscreen[1, 1] { f: mut Frame ->
      gpu.draw_texture(mut f, state.tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    frame[0, 0]
  }
  print("{px.x},{px.y},{px.z},{px.w}")
}
"#;
    let field_prog = lower(field_src.as_bytes()).expect("lower field blit_buffer_to_texture");
    assert!(
        program_calls_function(&field_prog, "<window_blit_buffer_to_texture>"),
        "struct-field blit_buffer_to_texture must emit <window_blit_buffer_to_texture>"
    );
    let out = scalar::run(&field_prog);
    assert_eq!(out.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "0.25,0.5,0.75,1.0\n"
    );

    for &target in Target::ALL {
        compile(direct_src.as_bytes(), target)
            .unwrap_or_else(|e| panic!("blit_buffer_to_texture failed to compile for {target:?}: {e:?}"));
    }
}

fn gpu_buffer_auto_free_loop_stress_and_no_double_free() {
    let Some(host) = Target::host() else {
        eprintln!("skipping gpu_buffer_auto_free_loop_stress_and_no_double_free: unknown host");
        return;
    };

    // Upload and drop 2100 Buffers in a loop (> 2x Vulkan's BUF_CAP = 1024),
    // exercising scope drop, mut overwrite, conditional download vs drop, and
    // struct-held Buffer drop without leaking or double-freeing.
    let stress_body = r#"
  data: [4]f32 = [1.0, 2.0, 3.0, 4.0]
  mut total: f32 = 0.0
  loop i in 0..2100 {
    b: Buffer[[4]f32] = gpu.upload(data)
    if i % 3 == 0 {
      dl = gpu.download(take b)
      total = total + dl[0]
    } else {
      mut m: Buffer[[4]f32] = gpu.upload(data)
      m = gpu.upload(data)
      h = Holder(buf: gpu.upload(data))
      _ = gpu.read(b)
      _ = gpu.read(m)
      _ = gpu.read(h.buf)
      total = total + 1.0
    }
  }
  total
"#;

    // 1. Under `gpu.cpu()` (always runs, even without a hardware GPU).
    let cpu_src = format!(
        r#"use std.console (Console, print)
use std.gpu (Buffer)
use std.gpu

struct Holder {{
  buf: Buffer[[4]f32]
}}

fn main() <Console, Alloc> {{
  res = gpu.cpu {{
{stress_body}
  }}
  print("{{res}}")
}}
"#
    );
    let cpu_bytes = compile(cpu_src.as_bytes(), host).expect("compile Buffer drop stress (cpu)");
    let cpu_path = crate::scratch::path(&host.executable_name("gpu_buf_drop_stress_cpu"));
    crate::executable::write(&cpu_path, &cpu_bytes);
    let mut cpu_cmd = std::process::Command::new(&cpu_path);
    let cpu_out = crate::clock::output_within(&mut cpu_cmd, true).expect("run Buffer drop stress (cpu)");
    assert!(
        cpu_out.status.success(),
        "Buffer drop stress (cpu) failed: {:?}\nstderr: {}",
        cpu_out.status,
        String::from_utf8_lossy(&cpu_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&cpu_out.stdout), "2100.0\n");

    // 2. Directly on native hardware GPU (Vulkan/Metal) when available,
    //    proving >2000 uploads/drops do not exhaust Vulkan's BUF_CAP = 1024 table.
    let has_gpu = VulkanContext::new().is_some() || MetalContext::new().is_some();
    if has_gpu {
        let gpu_src = format!(
            r#"use std.console (Console, print)
use std.gpu (Buffer)
use std.gpu

struct Holder {{
  buf: Buffer[[4]f32]
}}

fn run_stress() -> f32 <Gpu> {{
{stress_body}
}}

fn main() <Console, Alloc, Gpu> {{
  res = run_stress()
  print("{{res}}")
}}
"#
        );
        let gpu_bytes =
            compile(gpu_src.as_bytes(), host).expect("compile Buffer drop stress (native gpu)");
        let gpu_path = crate::scratch::path(&host.executable_name("gpu_buf_drop_stress_native"));
        crate::executable::write(&gpu_path, &gpu_bytes);
        let mut gpu_cmd = std::process::Command::new(&gpu_path);
        let gpu_out = crate::clock::output_within(&mut gpu_cmd, true)
            .expect("run Buffer drop stress (native gpu)");
        assert!(
            gpu_out.status.success(),
            "Buffer drop stress (native gpu) failed: {:?}\nstderr: {}",
            gpu_out.status,
            String::from_utf8_lossy(&gpu_out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&gpu_out.stdout), "2100.0\n");
    } else {
        eprintln!("native GPU Buffer drop stress skipped: no Vulkan/Metal device");
    }
}

fn blit_buffer_to_texture_smith_window_ipc_dispatch() {
    let Some(host) = Target::host() else {
        eprintln!("skipping blit_buffer_to_texture_smith_window_ipc_dispatch: unknown host");
        return;
    };

    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::net::UnixStream;
        use std::os::unix::process::CommandExt;

        unsafe extern "C" {
            fn dup2(from: i32, to: i32) -> i32;
            fn fcntl(fd: i32, command: i32, argument: i32) -> i32;
        }
        const F_SETFD: i32 = 2;

        let expected_f32: [f32; 12] = [
            1.0, 0.0, 0.5, 0.25, 0.75, 1.0, 0.0, 1.0, 0.0, 0.5, 0.5, 0.25,
        ];
        let mut expected_bytes = Vec::with_capacity(48);
        for v in expected_f32 {
            expected_bytes.extend_from_slice(&v.to_le_bytes());
        }
        let expected_rgba8 =
            smith::target::window_runtime::rgb_f32_bytes_to_rgba8(&expected_bytes);

        let run_blit_ipc = |exe_name: &str, src: &str| {
            let win_bytes = compile(src.as_bytes(), host).expect("compile blit window ipc");
            let win_path = crate::scratch::path(&host.executable_name(exe_name));
            crate::executable::write(&win_path, &win_bytes);

            let (client_sock, server_sock) = UnixStream::pair().expect("UnixStream::pair");
            let server_handle = std::thread::spawn(move || {
                serve_stream_with_backend(server_sock, WireTestBackend::new())
            });

            let client_fd = client_sock.as_raw_fd();
            let mut cmd = std::process::Command::new(&win_path);
            cmd.env("SMITH_WINDOW_FD", "1");
            unsafe {
                cmd.pre_exec(move || {
                    if client_fd == WINDOW_FD {
                        fcntl(WINDOW_FD, F_SETFD, 0);
                    } else if dup2(client_fd, WINDOW_FD) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child_out = crate::clock::output_within(&mut cmd, true).expect("run blit ipc exe");
            drop(client_sock);
            let backend = server_handle.join().expect("window server thread");

            assert!(
                child_out.status.success(),
                "{exe_name} failed: {:?}\nstderr: {}",
                child_out.status,
                String::from_utf8_lossy(&child_out.stderr)
            );
            assert_eq!(backend.uploaded.len(), 1, "expected 1 uploaded texture");
            assert!(
                backend.updated.is_empty(),
                "native blit must dispatch OP_WIN_BLIT_BUFFER_TO_TEXTURE, not OP_WIN_UPDATE_TEXTURE"
            );
            assert_eq!(
                backend.blitted.len(),
                1,
                "expected 1 native blit_buffer_to_texture IPC call"
            );
            let (tex_id, w, h, ref bytes) = backend.blitted[0];
            assert_eq!(tex_id, 1);
            assert_eq!((w, h), (2, 2));
            assert_eq!(bytes, &expected_bytes, "blitted RGB f32 payload mismatch");
            assert_eq!(backend.drawn.len(), 1, "expected 1 drawn texture");
            let (drawn_tex_id, drawn_w, drawn_h, _, _, ref drawn_rgba8) = backend.drawn[0];
            assert_eq!(drawn_tex_id, 1);
            assert_eq!((drawn_w, drawn_h), (2, 2));
            assert_eq!(
                drawn_rgba8, &expected_rgba8,
                "drawn texture pixels must reflect pre-open blit_buffer_to_texture update"
            );
        };

        // 1. Always runs (even on headless CI without Vulkan/Metal): exercises
        //    OP_WIN_BLIT_BUFFER_TO_TEXTURE over IPC via `host_ptr` under `gpu.cpu`.
        let cpu_win_src = r#"use std.gpu (Buffer, Frame, Texture, Vec2, Vec4)
use std.gpu
use std.window (Win, Window)
use std.window

fn main() <Window, Diverge> {
  gpu.cpu {
    init: [2, 2, 3]f32 = for _r, _c, _k { 0.0 }
    rgb: [2, 2, 3]f32 = [
      [[1.0, 0.0, 0.5], [0.25, 0.75, 1.0]],
      [[0.0, 1.0, 0.0], [0.5, 0.5, 0.25]],
    ]
    mut tex: Texture[2, 2] = gpu.texture_rgb(init)
    buf: Buffer[[2, 2, 3]f32] = gpu.upload(rgb)
    gpu.blit_buffer_to_texture(mut tex, buf)
    window.open("BlitIPC", 64, 64) { win: mut Win ->
      window.render(mut win) { frame: mut Frame ->
        gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
        gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
      }
      _ = window.next_event(mut win)
    }
  }
}
"#;
        run_blit_ipc("gpu_blit_ipc_cpu", cpu_win_src);

        // 2. When a hardware GPU (Vulkan/Metal) is present, also exercise the
        //    native `buf_handle != 0` staging download + IPC blit round-trip.
        let has_gpu = VulkanContext::new().is_some() || MetalContext::new().is_some();
        if has_gpu {
            let native_win_src = r#"use std.gpu (Buffer, Frame, Texture, Vec2, Vec4)
use std.gpu
use std.window (Win, Window)
use std.window

fn main() <Window, Gpu, Diverge> {
  init: [2, 2, 3]f32 = for _r, _c, _k { 0.0 }
  rgb: [2, 2, 3]f32 = [
    [[1.0, 0.0, 0.5], [0.25, 0.75, 1.0]],
    [[0.0, 1.0, 0.0], [0.5, 0.5, 0.25]],
  ]
  mut tex: Texture[2, 2] = gpu.texture_rgb(init)
  buf: Buffer[[2, 2, 3]f32] = gpu.upload(rgb)
  gpu.blit_buffer_to_texture(mut tex, buf)
  window.open("BlitIPC", 64, 64) { win: mut Win ->
    window.render(mut win) { frame: mut Frame ->
      gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
      gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
    }
    _ = window.next_event(mut win)
  }
}
"#;
            run_blit_ipc("gpu_blit_ipc_native", native_win_src);
        } else {
            eprintln!("native GPU blit IPC test skipped: no Vulkan/Metal device");
        }
    }
}

struct SharedSurfaceTestBackend {
    accept_shared: bool,
    skip_cpu_rgba8: bool,
    shared_blits: Vec<(u64, u32, u32, u32, u32)>,
    blitted: Vec<(u64, u32, u32, Vec<u8>)>,
    drawn_textures: Vec<(u64, Vec<u8>)>,
    drawn_meshes: Vec<Vec<u32>>,
}

impl SharedSurfaceTestBackend {
    fn new(accept_shared: bool, skip_cpu_rgba8: bool) -> Self {
        Self {
            accept_shared,
            skip_cpu_rgba8,
            shared_blits: Vec::new(),
            blitted: Vec::new(),
            drawn_textures: Vec::new(),
            drawn_meshes: Vec::new(),
        }
    }
}

impl WindowBackend for SharedSurfaceTestBackend {
    fn create(&mut self, _config: &WindowConfig) -> Result<u64, String> {
        Ok(1)
    }

    fn close(&mut self, _win_id: u64) {}

    fn next_event(&mut self, _win_id: u64) -> Result<WindowEvent, String> {
        Ok(WindowEvent::Close)
    }

    fn request_redraw(&mut self, _win_id: u64) {}

    fn window_size(&self, win_id: u64) -> Option<(u32, u32)> {
        (win_id == 1).then_some((64, 64))
    }

    fn blit_buffer_to_texture(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        rgb_f32: &[u8],
    ) -> Result<(), String> {
        self.blitted.push((tex_id, width, height, rgb_f32.to_vec()));
        Ok(())
    }

    fn blit_shared_surface(
        &mut self,
        tex_id: u64,
        width: u32,
        height: u32,
        surface_kind: u32,
        surface_id: u32,
    ) -> Result<bool, String> {
        if !self.accept_shared {
            return Ok(false);
        }
        self.shared_blits
            .push((tex_id, width, height, surface_kind, surface_id));
        Ok(true)
    }

    fn gpu_blit_skips_cpu_rgba8(&self) -> bool {
        self.skip_cpu_rgba8
    }

    fn present_frame(
        &mut self,
        _win_id: u64,
        _clear_color: [f32; 4],
        _draws: &[HostDraw<'_>],
    ) -> Result<(), String> {
        Ok(())
    }

    fn present_frame_ops(
        &mut self,
        _win_id: u64,
        _clear_color: [f32; 4],
        ops: &[HostFrameOp<'_>],
    ) -> Result<(), String> {
        let mut mesh_counts = Vec::new();
        for op in ops {
            match op {
                HostFrameOp::Mesh(d) => mesh_counts.push(d.vertex_count),
                HostFrameOp::Texture(td) => {
                    self.drawn_textures.push((td.tex_id, td.rgba8.to_vec()));
                }
            }
        }
        self.drawn_meshes.push(mesh_counts);
        Ok(())
    }
}

fn blit_shared_surface_and_zero_cpu_rgba8_wire_protocol() {
    let zeros_rgb = vec![0u8; 2 * 2 * 12];
    let mut ones_rgb = Vec::with_capacity(2 * 2 * 12);
    for _ in 0..12 {
        ones_rgb.extend_from_slice(&1.0f32.to_le_bytes());
    }

    // 1. Shared-surface GPU-to-GPU blit (0 pixel bytes over IPC) + dimension/id validation.
    let mut wire = Vec::new();
    // OP_WIN_UPLOAD_TEXTURE (2x2 zeros) -> tex_id = 1
    wire.extend_from_slice(&OP_WIN_UPLOAD_TEXTURE.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&(zeros_rgb.len() as u32).to_le_bytes());
    wire.extend_from_slice(&zeros_rgb);
    // OP_WIN_BLIT_SHARED_SURFACE (valid: tex_id=1, 2x2, IOSurface, id=42) -> ok=1
    wire.extend_from_slice(&OP_WIN_BLIT_SHARED_SURFACE.to_le_bytes());
    wire.extend_from_slice(&1u64.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&SHARED_SURFACE_IOSURFACE.to_le_bytes());
    wire.extend_from_slice(&42u32.to_le_bytes());
    // OP_WIN_BLIT_SHARED_SURFACE (mismatched dims: 3x2) -> ok=0
    wire.extend_from_slice(&OP_WIN_BLIT_SHARED_SURFACE.to_le_bytes());
    wire.extend_from_slice(&1u64.to_le_bytes());
    wire.extend_from_slice(&3u32.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&SHARED_SURFACE_IOSURFACE.to_le_bytes());
    wire.extend_from_slice(&42u32.to_le_bytes());
    // OP_WIN_BLIT_SHARED_SURFACE (unknown tex_id=99) -> ok=0
    wire.extend_from_slice(&OP_WIN_BLIT_SHARED_SURFACE.to_le_bytes());
    wire.extend_from_slice(&99u64.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&SHARED_SURFACE_IOSURFACE.to_le_bytes());
    wire.extend_from_slice(&42u32.to_le_bytes());

    let mut stream = ReadWriteBuf {
        reader: Cursor::new(wire),
        written: Vec::new(),
    };
    let backend = serve_stream_with_backend(&mut stream, SharedSurfaceTestBackend::new(true, true));
    assert_eq!(backend.shared_blits, vec![(1, 2, 2, SHARED_SURFACE_IOSURFACE, 42)]);
    assert!(backend.blitted.is_empty());
    // Responses: upload(u32 + u64 = 12B), valid(4B=1), bad_dims(4B=0), bad_id(4B=0).
    assert_eq!(stream.written.len(), 24);
    assert_eq!(u32::from_le_bytes(stream.written[12..16].try_into().unwrap()), 1);
    assert_eq!(u32::from_le_bytes(stream.written[16..20].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(stream.written[20..24].try_into().unwrap()), 0);

    // 2. When `gpu_blit_skips_cpu_rgba8()` is true, `OP_WIN_BLIT_BUFFER_TO_TEXTURE`
    //    must NOT overwrite `StoredTexture::rgba8` via CPU `rgb_f32_bytes_to_rgba8`.
    let mut wire2 = Vec::new();
    wire2.extend_from_slice(&OP_WIN_CREATE.to_le_bytes());
    wire2.extend_from_slice(&64u32.to_le_bytes());
    wire2.extend_from_slice(&64u32.to_le_bytes());
    wire2.extend_from_slice(&1u32.to_le_bytes());
    wire2.extend_from_slice(b"W");
    wire2.extend_from_slice(&OP_WIN_UPLOAD_TEXTURE.to_le_bytes());
    wire2.extend_from_slice(&2u32.to_le_bytes());
    wire2.extend_from_slice(&2u32.to_le_bytes());
    wire2.extend_from_slice(&(zeros_rgb.len() as u32).to_le_bytes());
    wire2.extend_from_slice(&zeros_rgb);
    wire2.extend_from_slice(&OP_WIN_BLIT_BUFFER_TO_TEXTURE.to_le_bytes());
    wire2.extend_from_slice(&1u64.to_le_bytes());
    wire2.extend_from_slice(&2u32.to_le_bytes());
    wire2.extend_from_slice(&2u32.to_le_bytes());
    wire2.extend_from_slice(&(ones_rgb.len() as u32).to_le_bytes());
    wire2.extend_from_slice(&ones_rgb);
    wire2.extend_from_slice(&OP_WIN_BEGIN_FRAME.to_le_bytes());
    wire2.extend_from_slice(&1u64.to_le_bytes());
    wire2.extend_from_slice(&OP_WIN_DRAW_TEXTURE.to_le_bytes());
    wire2.extend_from_slice(&1u64.to_le_bytes());
    for v in [-1.0f32, -1.0, 1.0, 1.0] {
        wire2.extend_from_slice(&v.to_le_bytes());
    }
    wire2.extend_from_slice(&OP_WIN_END_FRAME.to_le_bytes());
    wire2.extend_from_slice(&1u64.to_le_bytes());

    let mut stream2 = ReadWriteBuf {
        reader: Cursor::new(wire2),
        written: Vec::new(),
    };
    let backend2 =
        serve_stream_with_backend(&mut stream2, SharedSurfaceTestBackend::new(false, true));
    assert_eq!(backend2.blitted.len(), 1);
    assert_eq!(backend2.drawn_textures.len(), 1);
    let expected_initial_rgba8 = rgb_f32_bytes_to_rgba8(&zeros_rgb);
    assert_eq!(
        backend2.drawn_textures[0].1, expected_initial_rgba8,
        "GPU-blit backend must skip CPU rgb_f32_bytes_to_rgba8 conversion"
    );
}

fn window_mesh_free_and_lru_eviction_wire_protocol() {
    // 1. Compiler IR lowering: `std.gpu.Mesh` dropped at loop iteration end emits `<window_free_mesh>`.
    let mesh_loop_src = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct V {
  pos: Vec2
  col: Vec4
}

fn main() <Gpu> {
  loop _i in 0..3 {
    v = V(pos: Vec2(x: 0.0, y: 0.0), col: Vec4(x: 1.0, y: 1.0, z: 1.0, w: 1.0))
    verts: [3]V = [v, v, v]
    _m = gpu.mesh(verts)
  }
}
"#;
    let prog = lower(mesh_loop_src.as_bytes()).expect("lower mesh loop");
    assert!(
        program_calls_function(&prog, "<window_free_mesh>"),
        "dropping std.gpu.Mesh must emit <window_free_mesh>"
    );

    // 2. Wire protocol: immediate OP_WIN_FREE_MESH, deferred OP_WIN_FREE_MESH during active frame,
    //    and bounded LRU eviction when total mesh bytes exceed MAX_CACHED_MESH_BYTES.
    let pipe_src = r#"use std.gpu (Vec2, Vec4)
use std.gpu

struct V {
  pos: Vec2
}

struct U {
  dummy: f32
}

struct I {
  dummy: f32
}

fn vs(v: V, u: U) -> (Vec4, I) {
  (Vec4(x: v.pos.x, y: v.pos.y, z: 0.0, w: 1.0), I(dummy: u.dummy))
}

fn fs(i: I, _u: U) -> Vec4 {
  Vec4(x: i.dummy, y: 0.0, z: 0.0, w: 1.0)
}

fn main() <Gpu> {
  _p = gpu.pipeline(vertex: vs, fragment: fs)
}
"#;
    let specs = smith::emit_gpu_graphics_pipelines(pipe_src.as_bytes())
        .expect("emit graphics pipeline spec");
    let pipe_blob =
        encode_graphics_pipeline_blob(&specs[0].spec, false).expect("encode pipeline blob");

    let mut wire = Vec::new();
    // Create window (id = 1) and register pipeline (id = 1).
    wire.extend_from_slice(&OP_WIN_CREATE.to_le_bytes());
    wire.extend_from_slice(&64u32.to_le_bytes());
    wire.extend_from_slice(&64u32.to_le_bytes());
    wire.extend_from_slice(&1u32.to_le_bytes());
    wire.extend_from_slice(b"M");
    wire.extend_from_slice(&pipe_blob);

    let push_upload = |w: &mut Vec<u8>, vcount: u32, bytes: &[u8]| {
        w.extend_from_slice(&OP_WIN_UPLOAD_MESH.to_le_bytes());
        w.extend_from_slice(&vcount.to_le_bytes());
        w.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        w.extend_from_slice(bytes);
    };
    let push_draw = |w: &mut Vec<u8>, mesh_id: u64| {
        w.extend_from_slice(&OP_WIN_DRAW.to_le_bytes());
        w.extend_from_slice(&1u64.to_le_bytes());
        w.extend_from_slice(&mesh_id.to_le_bytes());
        w.extend_from_slice(&4u32.to_le_bytes());
        w.extend_from_slice(&0.0f32.to_le_bytes());
    };
    let push_free = |w: &mut Vec<u8>, mesh_id: u64| {
        w.extend_from_slice(&OP_WIN_FREE_MESH.to_le_bytes());
        w.extend_from_slice(&mesh_id.to_le_bytes());
    };
    let push_begin = |w: &mut Vec<u8>| {
        w.extend_from_slice(&OP_WIN_BEGIN_FRAME.to_le_bytes());
        w.extend_from_slice(&1u64.to_le_bytes());
    };
    let push_end = |w: &mut Vec<u8>| {
        w.extend_from_slice(&OP_WIN_END_FRAME.to_le_bytes());
        w.extend_from_slice(&1u64.to_le_bytes());
    };

    // Mesh 1 (3 verts): upload and immediately free -> Frame 0 draws nothing.
    push_upload(&mut wire, 3, &[0u8; 24]);
    push_free(&mut wire, 1);
    push_begin(&mut wire);
    push_draw(&mut wire, 1);
    push_end(&mut wire);

    // Mesh 2 (6 verts): upload, draw in Frame 1, free BEFORE end_frame -> Frame 1 draws it, Frame 2 does not.
    push_upload(&mut wire, 6, &[0u8; 48]);
    push_begin(&mut wire);
    push_draw(&mut wire, 2);
    push_free(&mut wire, 2);
    push_end(&mut wire);

    push_begin(&mut wire);
    push_draw(&mut wire, 2);
    push_end(&mut wire);

    // Safety-net LRU eviction: upload 4 meshes of 10 MiB each (> 32 MiB MAX_CACHED_MESH_BYTES)
    // without calling OP_WIN_FREE_MESH -> oldest mesh (id 3) is evicted while newest (id 6) survives.
    let chunk_len = (MAX_CACHED_MESH_BYTES / 3) + 1024;
    let big = vec![0u8; chunk_len];
    push_upload(&mut wire, 10, &big); // id = 3
    push_begin(&mut wire);
    push_end(&mut wire);
    push_upload(&mut wire, 20, &big); // id = 4
    push_begin(&mut wire);
    push_end(&mut wire);
    push_upload(&mut wire, 30, &big); // id = 5
    push_begin(&mut wire);
    push_end(&mut wire);
    push_upload(&mut wire, 40, &big); // id = 6 (evicts id = 3)
    push_begin(&mut wire);
    push_draw(&mut wire, 3);
    push_draw(&mut wire, 6);
    push_end(&mut wire);

    let mut stream = ReadWriteBuf {
        reader: Cursor::new(wire),
        written: Vec::new(),
    };
    let backend = serve_stream_with_backend(&mut stream, SharedSurfaceTestBackend::new(false, false));
    assert_eq!(backend.drawn_meshes[0], Vec::<u32>::new(), "freed mesh 1 must not draw");
    assert_eq!(backend.drawn_meshes[1], vec![6], "deferred-free mesh 2 must still draw in active frame");
    assert_eq!(backend.drawn_meshes[2], Vec::<u32>::new(), "deferred-free mesh 2 must be gone next frame");
    assert_eq!(
        *backend.drawn_meshes.last().unwrap(),
        vec![40],
        "LRU cache must evict oldest mesh 3 while keeping newest mesh 6"
    );
}

fn double_buffered_shared_surface_ping_pong_cache_and_pipelining() {
    // 1. Double-buffered per-`tex_id` SharedSurfaceCache: O(1) A/B ping-pong
    //    reuse with zero re-imports after initial warm-up, active-preserving
    //    eviction on a 3rd surface ID, and clean invalidation on resize.
    let mut cache: SharedSurfaceCache<String> = SharedSurfaceCache::new();
    let mut imports = 0usize;

    let hit0 = cache
        .bind(1, 64, 64, 101, || {
            imports += 1;
            Ok::<_, String>("tex1_surf101".to_string())
        })
        .expect("bind surface A");
    assert!(!hit0, "first surface A bind must import");
    assert_eq!(imports, 1);
    assert_eq!(cache.cached_slots(1), 1);
    assert_eq!(cache.active_surface_id(1), Some(101));
    assert_eq!(cache.active_texture(1).map(String::as_str), Some("tex1_surf101"));

    let hit1 = cache
        .bind(1, 64, 64, 102, || {
            imports += 1;
            Ok::<_, String>("tex1_surf102".to_string())
        })
        .expect("bind surface B");
    assert!(!hit1, "first surface B bind must import");
    assert_eq!(imports, 2);
    assert_eq!(cache.cached_slots(1), 2);
    assert_eq!(cache.active_surface_id(1), Some(102));
    assert_eq!(cache.active_texture(1).map(String::as_str), Some("tex1_surf102"));

    // 20 alternating ping-pong flips between surface A (101) and surface B (102):
    // every flip must be an O(1) cache hit with zero additional imports.
    for step in 0..20 {
        let sid = if step % 2 == 0 { 101 } else { 102 };
        let expected_name = if sid == 101 {
            "tex1_surf101"
        } else {
            "tex1_surf102"
        };
        let hit = cache
            .bind(1, 64, 64, sid, || -> Result<String, String> {
                imports += 1;
                panic!("unexpected re-import on ping-pong step {step} for surface {sid}");
            })
            .expect("ping-pong bind");
        assert!(hit, "step {step} for surface {sid} must hit cache");
        assert_eq!(cache.active_surface_id(1), Some(sid));
        assert_eq!(
            cache.active_texture(1).map(String::as_str),
            Some(expected_name)
        );
    }
    assert_eq!(imports, 2, "ping-pong must perform zero extra imports");

    // Currently active is 102 (step 19). Binding a 3rd surface 103 must evict
    // inactive slot 101 while keeping 102 cached.
    let hit_c = cache
        .bind(1, 64, 64, 103, || {
            imports += 1;
            Ok::<_, String>("tex1_surf103".to_string())
        })
        .expect("bind surface C");
    assert!(!hit_c);
    assert_eq!(imports, 3);
    assert_eq!(cache.cached_slots(1), 2);
    assert_eq!(cache.active_surface_id(1), Some(103));
    let hit_b_again = cache
        .bind(1, 64, 64, 102, || -> Result<String, String> {
            panic!("previously active surface 102 should remain cached");
        })
        .expect("rebind 102");
    assert!(hit_b_again);

    // Dimension change clears both stale slots and re-imports cleanly.
    let hit_resize = cache
        .bind(1, 128, 128, 102, || {
            imports += 1;
            Ok::<_, String>("tex1_128_surf102".to_string())
        })
        .expect("bind resized surface");
    assert!(!hit_resize);
    assert_eq!(cache.cached_slots(1), 1);
    assert_eq!(
        cache.active_texture(1).map(String::as_str),
        Some("tex1_128_surf102")
    );

    // Independent tex_id does not collide.
    let _ = cache
        .bind(2, 32, 32, 201, || Ok::<_, String>("tex2_surf201".to_string()))
        .expect("bind tex 2");
    assert_eq!(cache.active_surface_id(1), Some(102));
    assert_eq!(cache.active_surface_id(2), Some(201));
    cache.remove(1);
    assert!(!cache.contains_key(1));
    assert!(cache.contains_key(2));

    // 2. Triple-buffered PresentPipeline: allows up to MAX_IN_FLIGHT_PRESENTS (3)
    //    concurrent frames without blocking, reaps completed frames non-blockingly,
    //    only pops the oldest frame when full, and drains in FIFO order.
    assert_eq!(MAX_IN_FLIGHT_PRESENTS, 3);
    let mut pipe: PresentPipeline<(u64, bool)> = PresentPipeline::new(MAX_IN_FLIGHT_PRESENTS);
    assert_eq!(pipe.max_in_flight(), 3);
    assert!(pipe.is_empty());

    // Push 3 in-flight frames without any blocking pops.
    for id in 1..=3u64 {
        assert_eq!(
            pipe.pop_if_full(),
            None,
            "frame {id} must not block before capacity 3"
        );
        pipe.push((id, false));
    }
    assert_eq!(pipe.len(), 3);

    // 4th frame arrives while all 3 are still in flight -> only oldest (frame 1) popped.
    let waited = pipe.pop_if_full();
    assert_eq!(waited, Some((1, false)));
    pipe.push((4, false));
    assert_eq!(pipe.len(), 3);

    // Non-blocking reap stops at the first incomplete frame (frame 4).
    let mut completed_ids = std::collections::HashSet::from([2u64, 3u64]);
    let mut reaped = Vec::new();
    pipe.reap_completed(
        |(id, _)| completed_ids.contains(id),
        |(id, _)| reaped.push(id),
    );
    assert_eq!(reaped, vec![2, 3]);
    assert_eq!(pipe.len(), 1);
    assert_eq!(pipe.pop_if_full(), None);

    // Push frame 5, mark nothing else complete, and verify FIFO drain_all.
    completed_ids.clear();
    pipe.push((5, false));
    let mut drained = Vec::new();
    pipe.drain_all(|(id, _)| drained.push(id));
    assert_eq!(drained, vec![4, 5]);
    assert!(pipe.is_empty());

    // 3. Wire-protocol alternating A/B OP_WIN_BLIT_SHARED_SURFACE across frames.
    let mut wire = Vec::new();
    let title = b"pingpong";
    wire.extend_from_slice(&OP_WIN_CREATE.to_le_bytes());
    wire.extend_from_slice(&64u32.to_le_bytes());
    wire.extend_from_slice(&64u32.to_le_bytes());
    wire.extend_from_slice(&(title.len() as u32).to_le_bytes());
    wire.extend_from_slice(title);

    // Upload initial 2x2 RGB f32 texture (tex_id = 1).
    let init_rgb = [0u8; 2 * 2 * 12];
    wire.extend_from_slice(&OP_WIN_UPLOAD_TEXTURE.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&2u32.to_le_bytes());
    wire.extend_from_slice(&(init_rgb.len() as u32).to_le_bytes());
    wire.extend_from_slice(&init_rgb);

    // Alternate surface A (501) and surface B (502) across 4 frames.
    for sid in [501u32, 502, 501, 502] {
        wire.extend_from_slice(&OP_WIN_BLIT_SHARED_SURFACE.to_le_bytes());
        wire.extend_from_slice(&1u64.to_le_bytes());
        wire.extend_from_slice(&2u32.to_le_bytes());
        wire.extend_from_slice(&2u32.to_le_bytes());
        wire.extend_from_slice(&SHARED_SURFACE_IOSURFACE.to_le_bytes());
        wire.extend_from_slice(&sid.to_le_bytes());
    }

    let mut stream = ReadWriteBuf {
        reader: Cursor::new(wire),
        written: Vec::new(),
    };
    let backend = serve_stream_with_backend(&mut stream, SharedSurfaceTestBackend::new(true, true));
    assert_eq!(
        backend.shared_blits,
        vec![
            (1, 2, 2, SHARED_SURFACE_IOSURFACE, 501),
            (1, 2, 2, SHARED_SURFACE_IOSURFACE, 502),
            (1, 2, 2, SHARED_SURFACE_IOSURFACE, 501),
            (1, 2, 2, SHARED_SURFACE_IOSURFACE, 502),
        ],
        "window server must receive alternating double-buffered surface IDs"
    );
    assert!(
        backend.blitted.is_empty(),
        "shared surface ping-pong must never fall back to CPU blit"
    );
}




