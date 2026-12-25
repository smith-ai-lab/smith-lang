---
type: specification
title: Window
description: std.window, with the Window effect, scoped Win handles, pull-based next_event/request_redraw/render, and zero-FFI native windowing over Wayland, Win32, and Cocoa.
status: built
built:
  - "`Win` (`without Copy`, private fields), `Size`, `Point`, `Key`, `Button`, `PointerButton`, `Event`, `Window` effect (`create`, `close`, `next_event`, `request_redraw`, `render`), scoped `window.open`, and `window.handle` in `std/window.smith`, registered as a target-provided effect (`Window` in `project.smith` and `main`)"
  - "Compile-time checking, lowering, SPIR-V/MSL shader emission, and standalone native binary compilation (Linux, Windows, macOS) of pull-based programs using `std.window` and `std.gpu` with zero external dependencies and zero user FFI, plus custom `with Window` handler support for scripted `Event` sequences"
  - "Zero-FFI native windowing, blocking event wait, and GPU presentation runtime in `bootstrap/src/target/window.rs`, `bootstrap/src/target/window_runtime.rs`, `bootstrap/src/target/vulkan.rs`, and `bootstrap/src/target/metal.rs`: pure-Rust Wayland wire protocol over Unix sockets (`poll(POLLIN)` blocking wait + `wl_seat`/`wl_keyboard`/`wl_pointer` input + Vulkan offscreen presented via `wl_shm`) on Linux, Win32 `user32.dll`/`kernel32.dll` (`GetMessageW` blocking wait + `InvalidateRect` + `VK_KHR_win32_surface`/`VK_KHR_swapchain`) on Windows, and Cocoa `NSWindow` + `CAMetalLayer` via `libobjc.A.dylib` (`distantFuture` blocking wait + Metal drawable presentation) on macOS; `smith run` wires `std.window`'s default handlers and `std.gpu` graphics calls (`mesh`, `pipeline`, `clear`, `draw`) over Unix IPC on macOS and Linux (with clean `.close` headless fallback when no display server is attached and on Windows)"
---

# Window

The module `std.window` declares the `Window` [effect](../language/effect-declarations.md) for opening a native operating-system window, pulling input and lifecycle events on demand, and presenting frames drawn with [`std.gpu`](gpu.md).

## Opening a window and pulling events

`window.open(title, width, height) { win: mut Win -> ... }` opens a native window, lends its linear handle `win: mut Win` to the block, and releases OS and GPU resources when the block returns.

Inside the block, `window.next_event(mut win)` blocks cleanly on the OS event queue (0% CPU while idle) and returns the next `Event`. `window.render(mut win) { frame: mut gpu.Frame -> ... }` acquires a scoped `gpu.Frame`, runs the draw lambda, and presents the frame.

```
use std.gpu (Vec4)
use std.gpu
use std.window (Win, Window)
use std.window

fn main() <Window, Gpu, Diverge> {
  (tri, pipe) = make_scene()
  window.open("Triangle", 800, 600) { win: mut Win ->
    loop {
      ev = window.next_event(mut win)
      match ev {
        .close { break }
        .key_down(.escape) { break }
        .redraw {
          window.render(mut win) { frame: mut gpu.Frame ->
            gpu.clear(mut frame, Vec4(x: 0.05, y: 0.05, z: 0.08, w: 1.0))
            gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0))
          }
        }
        _ {}
      }
    }
  }
}
```

## Redraws and continuous animation

Apps that only redraw in response to input or resize sleep at 0% CPU between events. Calling `window.request_redraw(mut win)` schedules a `.redraw` event; calling it at the end of the `.redraw` arm drives continuous frame-by-frame animation:

```
window.open("Animated", 800, 600) { win: mut Win ->
  loop {
    ev = window.next_event(mut win)
    match ev {
      .close { break }
      .redraw {
        window.render(mut win) { frame: mut gpu.Frame ->
          gpu.clear(mut frame, Vec4(x: 0.05, y: 0.05, z: 0.08, w: 1.0))
        }
        window.request_redraw(mut win)
      }
      _ {}
    }
  }
}
```

## Linear handles and custom handlers

Both `Win` and `gpu.Frame` have [`without Copy`](../language/without.md) and private fields, so user code cannot duplicate or forge a window handle, present a frame twice, or leak a swapchain image. When the `window.open` block returns, `window.open` calls `close(take win)` before returning to the caller.

Because `Window` is an ordinary effect, tests can install a custom `with Window` handler using `window.handle(id)` to drive deterministic scripted `Event` sequences without a display server.

## Zero-FFI platform boundary

User code writes no FFI declarations, C headers, or platform-specific glue. The compiler's [platform layer](../compiler/platform-layer.md) provides small, compiler-owned OS runtime shims that connect `Window` to each operating system's native windowing and GPU surface interface:

| Platform | Windowing & event wait | GPU surface |
| --- | --- | --- |
| Linux | Wayland socket protocol (`poll(POLLIN)`, `wl_seat`/`wl_keyboard`/`wl_pointer`) | Vulkan offscreen + Wayland `wl_shm` |
| Windows | Win32 via system DLLs (`GetMessageW`, `InvalidateRect`) | Vulkan (`VK_KHR_win32_surface`) |
| macOS | Cocoa / AppKit through the Objective-C runtime (`distantFuture`) | Metal (`CAMetalLayer`) |

A program that does not carry `Window` links none of these windowing shims.

## What it holds

| Name | Signature | Does |
| --- | --- | --- |
| `Win` | `struct Win` (`without Copy`) | Scoped linear handle to an open native window |
| `Size` | `struct Size { pub width: u32, pub height: u32 }` | Window dimensions in pixels |
| `Point` | `struct Point { pub x: f32, pub y: f32 }` | Pointer position in window coordinates |
| `Key` | `enum Key { escape, enter, space, backspace, tab, left, right, up, down, char: u32, code: u32 }` | Keyboard key: portable digits (`'0'..'9'`) and lowercase letters (`'a'..'z'`) arrive as `.char`, unmapped hardware keys fall back to `.code` |
| `Button` | `enum Button { left, right, middle, other: u32 }` | Pointer button |
| `PointerButton` | `struct PointerButton { pub button: Button, pub pressed: bool }` | Pointer button press or release |
| `Event` | `enum Event { close, resize: Size, key_down: Key, key_up: Key, pointer_move: Point, pointer_button: PointerButton, redraw }` | OS window or input event |
| `Window` | `effect Window` | Permission to open a native window, pull events, request redraws, and present frames |
| `open` | `fn open(title: str, width: u32, height: u32, body: fn(mut Win)) <Window, Gpu>` | Opens a native window, lends `mut Win` to `body`, and closes it when `body` returns |
| `create` | `fn create(title: str, width: u32, height: u32) -> Win <Window, Gpu>` | Effect operation that creates a native window handle |
| `close` | `fn close(win: take Win) <Window>` | Effect operation that closes and releases a window handle |
| `next_event` | `fn next_event(win: mut Win) -> Event <Window, Diverge>` | Blocks until the next OS event or scheduled redraw and returns it |
| `request_redraw` | `fn request_redraw(win: mut Win) <Window>` | Schedules a `.redraw` event for the window |
| `render` | `fn render(win: mut Win, body: fn(mut Frame) <Gpu>) <Window, Gpu>` | Acquires a scoped `mut Frame`, runs `body`, and presents it |
| `handle` | `fn handle(id: u64) -> Win` | Builds a synthetic `Win` handle for custom `with Window` test handlers |
