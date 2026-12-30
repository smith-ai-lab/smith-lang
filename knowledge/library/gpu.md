---
type: specification
title: GPU
description: std.gpu, with persistent device buffers, vector types, typed vertex and fragment shaders, graphics pipelines, and offscreen rendering.
status: built
built:
  - "`Vec2`, `Vec3`, and `Vec4` float vector structs, positional constructors (`vec2`, `vec3`, `vec4`, `vec4_xy`, `vec4_xyz`), componentwise and scalar `Add`/`Sub`/`Mul`/`Div` impls, `Convert` impls into `Vec4`, and read-only 2- to 4-component `{x, y, z, w}` / `{r, g, b, a}` swizzling (lowering to SPIR-V `OpVectorShuffle` and native MSL swizzles)"
  - "`Buffer[T]` (`without Copy`), `upload`, `read`, `run`, and `download` for persistent fixed-size GPU compute buffers, plus `HalfBuffer[T]` (`without Copy`), `f32_to_f16`, `f16_to_f32`, `upload_f16`, `run_f16`, and `download_f16` for IEEE 754 binary16 (`f16`) storage with `f32` accumulation"
  - "`Mesh[V]`, `Pipeline[V, U]`, `Frame` (all `without Copy`), `mesh[n: Nat, V](vertices: [n]V) -> Mesh[V] <Gpu>`, `pipeline`, `clear`, `draw`, and `offscreen[h: Pos, w: Pos](body: fn(mut Frame) <Gpu>) -> [h, w]Vec4 <Gpu>` with compile-time vertex/uniform/interpolant interface checking and GPU device-rule checking on shader functions"
  - "SPIR-V 1.3 compute (elementwise, reduction, matmul/contraction, and 16x16 `Workgroup` shared-memory tiled GEMM with `OpControlBarrier` and `Float16`/`SPV_KHR_16bit_storage` support) and vertex/fragment shader emission (`smith::emit_gpu_kernels`, `smith::emit_gpu_graphics_pipelines` / `bootstrap/src/target/spirv.rs`), Vulkan compute and headless offscreen rendering (`VulkanContext` in `bootstrap/src/target/vulkan.rs`), and standalone `smith build` native in-process Vulkan compute dispatch on Linux (`libvulkan.so.1`) and Windows (`vulkan-1.dll`) with persistent `Buffer[T]` residency (`bootstrap/src/scalar/gpu.rs`)"
  - "MSL compute (elementwise, `threadgroup` reduction, matmul/contraction, and 16x16 tiled `simdgroup_float8x8` / `simdgroup_matrix` GEMM with `threadgroup` shared tiles and `half` storage with `float` accumulation) and vertex/fragment shader emission (`smith::emit_gpu_msl_kernels`, `smith::emit_gpu_msl_graphics_pipelines` / `bootstrap/src/target/msl.rs`), Metal compute and offscreen runtime (`MetalContext`, `MetalBuffer` in `bootstrap/src/target/metal.rs`), and standalone `smith build` native in-process Metal compute dispatch on macOS (`Metal.framework` and `libobjc.A.dylib`) with `MTLResourceStorageModeShared` unified memory and persistent `Buffer[T]` residency"
  - "`gpu.cpu()` explicit CPU handler discharging `<Gpu>` (in `smith build`, `smith run`, and `smith test`), `gpu.available() -> bool` hardware capability query, and loud runtime failure (non-zero exit + stderr message) when an unhandled `<Gpu>` binary runs without a GPU device"
  - "`Texture[h: Pos, w: Pos]` (`without Copy`), `texture_rgb`, `update_texture_rgb`, `blit_buffer_to_texture`, and `draw_texture` for persistent 2D RGB GPU textures backed by native `MTLTexture`/`VkImage` textured quads, zero-copy GPU-resident buffer-to-texture compute blits, and deterministic software sampling in `gpu.offscreen` and `gpu.cpu()`"
  - "Multi-output 1D/2D/3D parallel GPU tree reductions (`for outer... { sum/mean(for inner... { ... }) }`) emitting one workgroup/threadgroup per output element in both MSL (`threadgroup` + `threadgroup_barrier`) and SPIR-V (`Workgroup` + `OpControlBarrier`)"
---

# GPU

The module `std.gpu` provides persistent GPU memory buffers for compute and a typed graphics pipeline built on the [`Gpu` effect](../language/provided-effects.md). Compute kernels and graphics shaders are ordinary Smith functions compiled directly to SPIR-V (Vulkan on Linux and Windows) or MSL (Metal on macOS), with no GLSL, HLSL, or WGSL.

## Vectors and buffers

`Vec2`, `Vec3`, and `Vec4` are fixed-size 32-bit float vector structs used by shaders and render targets. Positional constructors `vec2`, `vec3`, and `vec4` build them without naming each field, and `vec4_xy(v, z, w)` and `vec4_xyz(v, w)` extend `Vec2` and `Vec3` into `Vec4`.

```
struct Vec2 {
  x: f32
  y: f32
}

struct Vec3 {
  x: f32
  y: f32
  z: f32
}

struct Vec4 {
  x: f32
  y: f32
  z: f32
  w: f32
}
```

Vector arithmetic uses the standard [operator traits](../language/operators.md):

- `Add`, `Sub`, `Mul`, and `Div` operate componentwise on pairs of `Vec2`, `Vec3`, or `Vec4`.
- `Mul` scales a vector by `f32` on either side (`v * s` and `s * v`), and `Div` divides a vector by `f32` (`v / s`).
- `Convert` lifts smaller vectors into `Vec4`: `Convert[Vec2, Vec4]` yields `(x, y, 0.0, 1.0)`, `Convert[(Vec2, f32, f32), Vec4]` appends `z` and `w`, and `Convert[(Vec3, f32), Vec4]` appends `w`.

`Vec2`, `Vec3`, and `Vec4` support read-only GLSL/MSL-style swizzling of length 2 to 4 using either `{x, y, z, w}` or `{r, g, b, a}` (for example `v.xy`, `v.yx`, `v.xyz`, `c.rgb`, `v.xxxx`), producing `Vec2`, `Vec3`, or `Vec4` respectively. Mixing `{x, y, z, w}` and `{r, g, b, a}` (such as `v.xr`), accessing out-of-bounds components (such as `Vec2.z` or `Vec3.w`), or assigning to a swizzle (`v.xy = ...`) is refused at compile time. Swizzles lower directly to `OpVectorShuffle` in SPIR-V and native vector swizzles in MSL.

`Buffer[T]` holds a fixed-size value of type `T` in device memory. It has [`without Copy`](../language/without.md), so device allocations are never duplicated implicitly, and its device handle is freed automatically when dropped (unless moved, such as into `download`). `upload` moves a value into GPU memory, `read` borrows a persistent buffer's device handle without copying inside `gpu.run` or `with device(gpu)` (and peeks without freeing outside device scopes), `run` executes a device kernel over a mutable buffer in place, and `download` reads a buffer back to host memory, as [Persistent device buffers](../language/devices.md#persistent-device-buffers) describes.

`HalfBuffer[T]` (`without Copy`) stores float data in IEEE 754 binary16 (`f16`, 2 bytes per element) to halve memory bandwidth while accumulating compute in `f32`, freeing its device handle automatically on drop when not moved. `upload_f16` packs an `[n]f32` array into a `HalfBuffer[[n]u16]`, `run_f16` executes a compute step in `f32` (dispatching `half`/`f16` tiled GEMM kernels with `f32` accumulation) and writes the updated buffer back in half precision, and `download_f16` unpacks it back to `[n]f32`. `f32_to_f16` and `f16_to_f32` convert individual values between `f32` and binary16 bit patterns (`u16`).

Code inside `gpu.run` and `gpu.run_f16` follows the same [device rules](../language/devices.md#what-the-scope-may-hold) as `with device(gpu)`: GPU lowering propagates into called functions, and any expression or callee that cannot be compiled to GPU code (MSL and SPIR-V) is always a compile error naming the unsupported construct, never silently emitting CPU-only code.

## Tiled matrix multiplication

Inside `with device(gpu)`, 2D and batched 3D matrix-multiply contractions (`for i, j { sum(for k { a[i, k] * b[k, j] }) }`, transposed operands `a[k, i]` or `b[j, k]`, and optional fused `+ bias[j]`) lower automatically to 16×16 tiled shared-memory GEMM kernels:

- On Metal (MSL), kernels use `#include <metal_simdgroup_matrix>` with `threadgroup float` tiles and four 8×8 `simdgroup_float8x8` accumulators per 128-thread threadgroup, accumulating `half` or `float` inputs in `float`.
- On Vulkan (SPIR-V 1.3), kernels use 16×16 `Workgroup` shared tiles synchronized with `OpControlBarrier`, accumulating `f16` or `f32` inputs in `f32`.
- Both backends zero-pad out-of-bounds tile loads and guard output stores so arbitrary non-tile-multiple shapes produce exact results without out-of-bounds accesses.

## Meshes and pipelines

A `Mesh[V]` is a GPU vertex buffer whose elements have user-defined struct type `V`, and a `Pipeline[V, U]` is a compiled graphics pipeline parameterized by its vertex type `V` and uniform type `U`. Both have `without Copy`.

`pipeline` takes two pure Smith functions by name, `vertex` and `fragment`:

- `vertex: fn(V, U) -> (Vec4, I)` transforms each vertex `V` and uniform `U` into a clip-space position `Vec4` and an interpolant `I`.
- `fragment: fn(I, U) -> Vec4` turns the rasterizer-interpolated `I` and uniform `U` into an RGBA color `Vec4`.

Both shader functions follow the rules of [device code](../language/devices.md#what-the-scope-may-hold): no `Alloc` or I/O effects, no recursion other than a tail call, and only fixed-size data.

```
use std.gpu (Mesh, Pipeline, Vec2, Vec4)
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
  tri = gpu.mesh([
    Vertex(pos: Vec2(x: 0.0, y: 0.5), color: Vec4(x: 1.0, y: 0.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: -0.5, y: -0.5), color: Vec4(x: 0.0, y: 1.0, z: 0.0, w: 1.0)),
    Vertex(pos: Vec2(x: 0.5, y: -0.5), color: Vec4(x: 0.0, y: 0.0, z: 1.0, w: 1.0)),
  ])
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
```

## Compile-time shader interface checking

The interpolant type `I` is shared between `vertex` and `fragment` in the signature of `gpu.pipeline`, and `V` and `U` are carried in the type `Pipeline[V, U]`. The compiler checks every shader boundary before emitting SPIR-V or MSL:

- If `vertex` produces an interpolant type that differs from what `fragment` expects, the `gpu.pipeline` call is refused at compile time.
- If `gpu.draw` is given a `Mesh` whose vertex type does not match `V`, or uniforms whose type does not match `U`, the call is refused at compile time.
- Vertex attribute layouts, uniform layouts, and interpolant locations are derived from the Smith struct types themselves, so there are no manual binding indices or layout strings to keep in sync.

```
use std.gpu (Vec2, Vec4)
use std.gpu

struct Vertex { pos: Vec2 }
struct Uniforms { time: f32 }
struct OutA { uv: Vec2 }
struct OutB { color: Vec4 }

fn bad_pipeline() <Gpu> {
  _ = gpu.pipeline(
    vertex: fn(v: Vertex, _u: Uniforms) -> (Vec4, OutA) {
      (Vec4(x: v.pos.x, y: v.pos.y, z: 0.0, w: 1.0), OutA(uv: v.pos))
    },
    fragment: fn(inter: OutB, _u: Uniforms) -> Vec4 {
      inter.color
    },
  )
}
```

This is refused at compile time because `vertex` returns `OutA` where `fragment` expects `OutB`.

## Drawing and offscreen rendering

A `Frame` (`without Copy`) represents a render target for one frame. `gpu.clear` clears it to a solid color, and `gpu.draw` draws a `Mesh[V]` through a `Pipeline[V, U]` with uniforms `U`.

For interactive applications, [`window.render`](window.md) acquires and presents a `Frame` on demand inside a [`window.open`](window.md) event loop. For headless rendering and deterministic tests, `gpu.offscreen` renders into an offscreen target of fixed dimensions and returns the resulting pixels as a host array.

```
use std.gpu (Vec4)
use std.gpu

fn render_thumbnail() -> [64, 64]Vec4 <Gpu> {
  (tri, pipe) = make_scene()
  gpu.offscreen[64, 64] { frame: mut gpu.Frame ->
    gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0))
  }
}
```

## 2D textures

A `Texture[h: Pos, w: Pos]` (`without Copy`) is a persistent 2D RGB texture on the GPU with compile-time positive height `h` and width `w`. Because `h` and `w` have type `Pos`, zero-sized textures such as `Texture[0, w]` or `Texture[h, 0]` are refused at compile time.

- `gpu.texture_rgb` uploads an `[h, w, 3]f32` row-major RGB image and returns a `Texture[h, w]`.
- `gpu.update_texture_rgb` replaces the contents of a `mut Texture[h, w]` in place from an `[h, w, 3]f32` array; passing an array of different dimensions is refused at compile time.
- `gpu.blit_buffer_to_texture` updates a `mut Texture[h, w]` directly from a lent `Buffer[[h, w, 3]f32]` via a GPU-resident compute pass on Metal (`MTLBuffer` → `MTLTexture`) and Vulkan (`VkBuffer` → `VkImage`) with zero host readback, and falls back to identical clamped RGB sampling in `gpu.offscreen` and `gpu.cpu()`.
- `gpu.draw_texture` draws a lent `Texture[h, w]` into the clip-space rectangle `[min, max]` (`min.x < max.x`, `min.y < max.y`) of a `mut Frame`, writing RGB values clamped to `[0.0, 1.0]` with `alpha = 1.0` while leaving pixels outside `[min, max]` untouched.

On Metal and Vulkan, textures reside in native 2D GPU textures (`MTLTexture` / `VkImage`) and `draw_texture` renders a single 2-triangle textured quad. Inside `gpu.offscreen` and `gpu.cpu()`, `draw_texture` performs deterministic nearest-neighbor software sampling without requiring a GPU device.

```
use std.gpu (Texture, Vec2, Vec4)
use std.gpu

fn render_tex() -> [4, 4]Vec4 <Gpu> {
  pixels: [2, 2, 3]f32 = [
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    [[0.0, 0.0, 1.0], [1.0, 1.0, 0.0]],
  ]
  mut tex: Texture[2, 2] = gpu.texture_rgb(pixels)
  gpu.offscreen[4, 4] { frame: mut gpu.Frame ->
    gpu.clear(mut frame, Vec4(x: 0.0, y: 0.0, z: 0.0, w: 1.0))
    gpu.draw_texture(mut frame, tex, Vec2(x: -1.0, y: -1.0), Vec2(x: 1.0, y: 1.0))
  }
}
```

## What it holds

| Name | Signature | Does |
| --- | --- | --- |
| `Vec2` | `struct Vec2 { x: f32, y: f32 }` | Two-component `f32` vector |
| `Vec3` | `struct Vec3 { x: f32, y: f32, z: f32 }` | Three-component `f32` vector |
| `Vec4` | `struct Vec4 { x: f32, y: f32, z: f32, w: f32 }` | Four-component `f32` vector (clip position or RGBA color) |
| `vec2` | `fn vec2(x: f32, y: f32) -> Vec2` | Constructs a `Vec2` with positional arguments |
| `vec3` | `fn vec3(x: f32, y: f32, z: f32) -> Vec3` | Constructs a `Vec3` with positional arguments |
| `vec4` | `fn vec4(x: f32, y: f32, z: f32, w: f32) -> Vec4` | Constructs a `Vec4` with positional arguments |
| `vec4_xy` | `fn vec4_xy(v: Vec2, z: f32, w: f32) -> Vec4` | Extends a `Vec2` with `z` and `w` into a `Vec4` |
| `vec4_xyz` | `fn vec4_xyz(v: Vec3, w: f32) -> Vec4` | Extends a `Vec3` with `w` into a `Vec4` |
| `Buffer[T]` | `struct Buffer[T]` (`without Copy`) | Persistent fixed-size value in GPU memory |
| `HalfBuffer[T]` | `struct HalfBuffer[T]` (`without Copy`) | Persistent half-precision (`f16`) storage buffer in GPU memory |
| `Mesh[V]` | `struct Mesh[V]` (`without Copy`) | Vertex buffer on the GPU holding vertices of type `V` |
| `Pipeline[V, U]` | `struct Pipeline[V, U]` (`without Copy`) | Compiled vertex/fragment pipeline for vertex `V` and uniform `U` |
| `Texture[h: Pos, w: Pos]` | `struct Texture[h: Pos, w: Pos]` (`without Copy`) | Persistent 2D RGB texture on the GPU with positive dimensions |
| `Frame` | `struct Frame` (`without Copy`) | Scoped render target for a single frame |
| `cpu` | `fn cpu[T](body: fn() -> T <Gpu>) -> T` | Handles `Gpu` explicitly on the host CPU without requiring a GPU device |
| `available` | `fn available() -> bool` | Reports whether a hardware Metal or Vulkan GPU device is available |
| `upload` | `fn upload[T](value: T) -> Buffer[T] <Gpu>` | Places a fixed-size value in GPU memory |
| `download` | `fn download[T](buf: take Buffer[T]) -> T <Gpu>` | Reads a GPU buffer back to host memory |
| `read` | `fn read[T: Copy](buf: Buffer[T]) -> T` | Borrows a GPU buffer's resident handle inside device scopes without copying |
| `run` | `fn run[T, R](buf: mut Buffer[T], body: fn(T) -> (T, R)) -> R <Gpu>` | Runs a GPU kernel over a persistent buffer in place |
| `f32_to_f16` | `fn f32_to_f16(x: f32) -> u16` | Encodes an `f32` as an IEEE 754 binary16 bit pattern |
| `f16_to_f32` | `fn f16_to_f32(bits: u16) -> f32` | Decodes an IEEE 754 binary16 bit pattern to `f32` |
| `upload_f16` | `fn upload_f16[n: Nat](values: [n]f32) -> HalfBuffer[[n]u16] <Gpu>` | Packs `[n]f32` into half-precision GPU memory |
| `download_f16` | `fn download_f16[n: Nat](buf: take HalfBuffer[[n]u16]) -> [n]f32 <Gpu>` | Reads a half-precision GPU buffer back to `[n]f32` |
| `run_f16` | `fn run_f16[n: Nat](buf: mut HalfBuffer[[n]u16], body: fn([n]f32) -> ([n]f32, f32)) -> f32 <Gpu>` | Runs a GPU step in `f32` over a `HalfBuffer[[n]u16]` |
| `mesh` | `fn mesh[n: Nat, V](vertices: [n]V) -> Mesh[V] <Gpu>` | Uploads a fixed-size array of vertices as a GPU mesh |
| `pipeline` | `fn pipeline[V, U, I](; vertex: fn(V, U) -> (Vec4, I), fragment: fn(I, U) -> Vec4) -> Pipeline[V, U] <Gpu>` | Compiles typed vertex and fragment shaders into a pipeline |
| `texture_rgb` | `fn texture_rgb[h: Pos, w: Pos](pixels: [h, w, 3]f32) -> Texture[h, w] <Gpu>` | Uploads an `[h, w, 3]f32` RGB image as a persistent 2D GPU texture |
| `update_texture_rgb` | `fn update_texture_rgb[h: Pos, w: Pos](tex: mut Texture[h, w], pixels: [h, w, 3]f32) <Gpu>` | Replaces the pixels of a 2D GPU texture in place |
| `blit_buffer_to_texture` | `fn blit_buffer_to_texture[h: Pos, w: Pos](tex: mut Texture[h, w], buf: Buffer[[h, w, 3]f32]) <Gpu>` | Updates a 2D GPU texture directly from a GPU-resident RGB float buffer |
| `clear` | `fn clear(frame: mut Frame, color: Vec4) <Gpu>` | Clears a frame to `color` |
| `draw` | `fn draw[V, U](frame: mut Frame, pipeline: Pipeline[V, U], mesh: Mesh[V], uniforms: U) <Gpu>` | Draws `mesh` into `frame` using `pipeline` and `uniforms` |
| `draw_texture` | `fn draw_texture[h: Pos, w: Pos](frame: mut Frame, tex: Texture[h, w], min: Vec2, max: Vec2) <Gpu>` | Draws `tex` into clip-space rectangle `[min, max]` of `frame` |
| `offscreen` | `fn offscreen[h: Pos, w: Pos](body: fn(mut Frame) <Gpu>) -> [h, w]Vec4 <Gpu>` | Renders into an offscreen frame and returns the pixels |
