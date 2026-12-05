---
type: specification
title: Window
description: std.window, with the Window effect, scoped frame rendering via window.open, and zero-FFI native windowing over Wayland, Win32, and Cocoa.
status: planned
---

# Window

The module `std.window` declares the `Window` [effect](../language/effect-declarations.md) for opening a native operating-system window and presenting frames drawn with [`std.gpu`](gpu.md).

## Opening a window

`window.open(title, width, height) { frame: mut gpu.Frame -> ... }` creates a native window with a GPU surface, runs the lambda once for each frame, and closes the window when the user dismisses it.

```
use std.gpu (Vec4)
use std.gpu
use std.window (Window)
use std.window

fn main() <Window, Gpu, Diverge> {
  (tri, pipe) = make_scene()
  window.open("Triangle", 800, 600) { frame: mut gpu.Frame ->
    gpu.clear(mut frame, Vec4(x: 0.05, y: 0.05, z: 0.08, w: 1.0))
    gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0))
  }
}
```

## Frame lifecycle

`window.open` owns the window, swapchain, and presentation loop:

- Before each call of the lambda, it pumps OS window events and acquires the next swapchain image as a `gpu.Frame`.
- It lends the frame as `mut Frame` to the lambda, which records draw calls with `gpu.clear` and `gpu.draw`.
- When the lambda returns, `window.open` submits the command buffer and presents the image to the window surface.
- When the window is closed, the loop exits and `window.open` releases the swapchain and native window before returning.

Because `gpu.Frame` has [`without Copy`](../language/without.md) and is lent to the lambda, user code cannot store or return a `Frame`, present a frame twice, or leak an unpresented swapchain image.

## Zero-FFI platform boundary

User code writes no FFI declarations, C headers, or platform-specific glue. The compiler's [platform layer](../compiler.md#platform-layer) provides small, compiler-owned OS runtime shims that connect `Window` to each operating system's native windowing and GPU surface interface:

| Platform | Windowing shim | GPU surface |
| --- | --- | --- |
| Linux | Wayland socket protocol | Vulkan (`VK_KHR_wayland_surface`) |
| Windows | Win32 via system DLLs | Vulkan (`VK_KHR_win32_surface`) |
| macOS | Cocoa / AppKit through the Objective-C runtime | Metal (`CAMetalLayer`) |

A program that does not carry `Window` links none of these windowing shims.

## What it holds

| Name | Signature | Does |
| --- | --- | --- |
| `Window` | `effect Window` | Permission to open a native window and present frames |
| `open` | `fn open(title: str, width: u32, height: u32, body: fn(mut Frame) <Gpu>) <Window, Gpu, Diverge>` | Opens a native window and runs `body` for each acquired frame until closed |
