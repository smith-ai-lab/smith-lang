---
type: specification
title: UI
description: std.ui, with the client Ui effect (render, swap, set_attr, measure), Rect, the in-memory capture handler, SwapMode, declarative hypermedia and client lifecycle helpers built on std.html, and typed event dispatch.
status: built
---

# UI

`std.ui` provides declarative hypermedia and client lifecycle markup helpers built on [`std.html`](html.md), alongside the client `Ui` [effect](../language/effect-declarations.md), its in-memory `capture` handler for unit tests, and typed JSON event dispatch for `--target wasm_component` clients.

## Types

```
enum SwapMode {
  inner
  outer
  before_end
  after_begin
  delete
}

struct Rect {
  x: f32
  y: f32
  width: f32
  height: f32
}

struct SwapOp {
  target: str
  mode: SwapMode
  html: str
}

struct SetAttrOp {
  target: str
  name: str
  value: str
}

enum UiOp {
  render: str
  swap: SwapOp
  set_attr: SetAttrOp
  measure: str
}
```

## The `Ui` effect

`Ui` represents client-side DOM or shell mutations and layout measurements: full renders, targeted fragment swaps, high-frequency attribute updates, and bounding-box reads. Under `--target wasm_component`, unhandled `Ui` operations lower 1:1 to typed WIT imports on `interface ui` (including `measure: func(target: string) -> rect`).

```
effect Ui {
  fn render(html: str)
  fn swap(target: str, mode: SwapMode, html: str)
  fn set_attr(target: str, name: str, value: str)
  fn measure(target: str) -> Rect
}
```

| Operation | Does |
| --- | --- |
| `render(html)` | Replaces the root view with `html` |
| `swap(target, mode, html)` | Updates `target` using `mode` (`.inner`, `.outer`, `.before_end`, `.after_begin`, or `.delete`) and `html` |
| `set_attr(target, name, value)` | Sets attribute `name` on `target` to `value` |
| `measure(target)` | Returns the current bounding `Rect` (`x`, `y`, `width`, `height`) of `target` |

### Testing with `capture`

`capture` handles `Ui` in memory and returns every `UiOp` recorded in order, so client UI logic can be tested with `smith test` without a host runtime. Optional `rects` supplies mocked `Rect` measurements by selector; unmapped targets return a zero `Rect`.

```
fn capture(body: fn() <Ui>; rects: List[(str, Rect)] = []) -> List[UiOp] <Alloc>
```

```
use std.test (Failed, expect)
use std.ui (Rect, SwapOp, Ui, UiOp, capture, measure, render, set_attr, swap)

fn show_heading(deg: str) <Ui> {
  render("<main>Compass</main>")
  swap("#status", .inner, "<span>Ready</span>")
  set_attr("#arrow", "transform", deg)
  _ = measure("#card")
}

fn test_hud() -> Result[(), Failed] <Alloc> {
  ops = capture(rects: [("#card", Rect(x: 0.0, y: 0.0, width: 320.0, height: 180.0))]) {
    show_heading("rotate(45)")
  }
  try expect { ops.size == 4 }
  expect { ops[1] == UiOp.swap(SwapOp(target: "#status", mode: .inner, html: "<span>Ready</span>")) }
}
```

## Client lifecycle and hypermedia helpers

Each helper emits compile-time-validated, strict-CSP `data-*` attributes onto the currently open [`std.html`](html.md) element through `put_attr` and `attr`, with every value HTML-escaped and zero inline JavaScript. Calls made after a child or text closes the opening tag have no effect.

The `on_*_with` helpers serialize a typed payload to JSON into `data-smith-arg` and require [`Serialize`](serialize.md), [`Deserialize`](deserialize.md), and `Discard` at compile time, refusing non-serializable server-only handles (such as `Sql` transactions or file handles).

```
fn on_mount(action: str) <Markup>
fn on_mount_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_click(action: str) <Markup>
fn on_click_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_unmount(action: str) <Markup>
fn on_unmount_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_pointer_move(action: str) <Markup>
fn on_pointer_move_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn post(url: str; swap: str = "", target: str = "") <Markup, Alloc>
fn get(url: str; swap: str = "", target: str = "") <Markup, Alloc>
fn sse(url: str; on: str = "", swap: str = "") <Markup>
```

| Helper | Attributes emitted |
| --- | --- |
| `on_mount(action)` | `data-smith-mount="<action>"` |
| `on_mount_with(action, payload)` | `data-smith-mount="<action>"` and `data-smith-arg="<json>"` |
| `on_click(action)` | `data-smith-click="<action>"` |
| `on_click_with(action, payload)` | `data-smith-click="<action>"` and `data-smith-arg="<json>"` |
| `on_unmount(action)` | `data-smith-unmount="<action>"` |
| `on_unmount_with(action, payload)` | `data-smith-unmount="<action>"` and `data-smith-arg="<json>"` |
| `on_pointer_move(action)` | `data-smith-pointer-move="<action>"` |
| `on_pointer_move_with(action, payload)` | `data-smith-pointer-move="<action>"` and `data-smith-arg="<json>"` |
| `post(url; swap, target)` | `data-on-click="post:<url>"`, and `data-swap` / `data-target` when non-empty |
| `get(url; swap, target)` | `data-on-click="get:<url>"`, and `data-swap` / `data-target` when non-empty |
| `sse(url; on, swap)` | `data-sse="<url>"`, and `data-sse-event` / `data-swap` when non-empty |

## Dispatching client events

`dispatch_event` decodes a JSON `data-smith-arg` payload string into a typed value `T` and invokes `handler`. Inside a `--target wasm_component` module, an exported `pub fn on_event(id: str, payload: str) <Ui, Alloc>` matches on `id` and delegates each case to `dispatch_event`.

```
fn dispatch_event[T](payload: str, handler: fn(T) <Ui, Alloc>) -> Result[(), ReadError] <Alloc>
  requires Deserialize[T]
  requires Discard[T]
```

```
use std.ui (Ui, dispatch_event, measure, set_attr, swap)

struct DragArg {
  target: str
  dx: Int
}

pub fn on_event(id: str, payload: str) <Ui, Alloc> {
  match id {
    "drag" {
      _ = dispatch_event(payload) { arg: DragArg ->
        r = measure(arg.target)
        set_attr(arg.target, "data-width", "{r.width}")
        swap(arg.target, .inner, "<span>Moved</span>")
      }
    }
    _ { }
  }
}
```

## The forms

| Written | Is |
| --- | --- |
| `render(html)` / `swap(target, mode, html)` / `set_attr(target, name, value)` | Client DOM mutation operations on `Ui` |
| `measure(target)` | Reads the bounding `Rect` of `target` on `Ui` |
| `capture(rects: [...]) { ... }` | Runs `Ui` in memory, returning recorded `UiOp`s |
| `on_mount(action)` / `on_click(action)` / `on_unmount(action)` / `on_pointer_move(action)` | Strict-CSP `data-smith-*` lifecycle attributes |
| `on_*_with(action, payload)` | Strict-CSP `data-smith-*` plus JSON `data-smith-arg` checked for `Serialize` + `Deserialize` |
| `dispatch_event(payload) { arg: T -> ... }` | Decodes a JSON payload into `T` and runs a `Ui` handler |
| `post(url; swap, target)` / `get(url; swap, target)` / `sse(url; on, swap)` | Declarative hypermedia attributes on `Markup` |
