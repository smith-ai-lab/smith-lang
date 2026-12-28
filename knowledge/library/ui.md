---
type: specification
title: UI
description: std.ui, with the client Ui effect (render, swap, set_attr), the in-memory capture handler, SwapMode, AnchorSpace, and declarative hypermedia and spatial helpers built on std.html.
status: built
---

# UI

`std.ui` provides declarative hypermedia and spatial markup helpers built on [`std.html`](html.md), alongside the client `Ui` [effect](../language/effect-declarations.md) and its in-memory `capture` handler for unit tests.

## Types

```
enum SwapMode {
  inner
  outer
  before_end
  after_begin
  delete
}

enum AnchorSpace {
  hud
  world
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
}
```

## The `Ui` effect

`Ui` represents client-side DOM or shell mutations: full renders, targeted fragment swaps, and high-frequency attribute updates.

```
effect Ui {
  fn render(html: str)
  fn swap(target: str, mode: SwapMode, html: str)
  fn set_attr(target: str, name: str, value: str)
}
```

| Operation | Does |
| --- | --- |
| `render(html)` | Replaces the root view with `html` |
| `swap(target, mode, html)` | Updates `target` using `mode` (`.inner`, `.outer`, `.before_end`, `.after_begin`, or `.delete`) and `html` |
| `set_attr(target, name, value)` | Sets attribute `name` on `target` to `value` |

### Testing with `capture`

`capture` handles `Ui` in memory and returns every `UiOp` recorded in order, so client UI logic can be tested with `smith test` without a host runtime.

```
fn capture(body: fn() <Ui>) -> List[UiOp] <Alloc>
```

```
use std.test (Failed, expect)
use std.ui (SwapOp, Ui, UiOp, capture, render, set_attr, swap)

fn show_heading(deg: str) <Ui> {
  render("<main>Compass</main>")
  swap("#status", .inner, "<span>Ready</span>")
  set_attr("#arrow", "transform", deg)
}

fn test_hud() -> Result[(), Failed] <Alloc> {
  ops = capture { show_heading("rotate(45)") }
  try expect { ops.size == 3 }
  expect { ops[1] == UiOp.swap(SwapOp(target: "#status", mode: .inner, html: "<span>Ready</span>")) }
}
```

## Declarative hypermedia and spatial helpers

Each helper emits compile-time-validated `data-*` attributes onto the currently open [`std.html`](html.md) element through `put_attr` and `attr`, with every value HTML-escaped. Calls made after a child or text closes the opening tag have no effect.

```
fn on_click(action: str) <Markup>
fn post(url: str; swap: str = "", target: str = "") <Markup, Alloc>
fn get(url: str; swap: str = "", target: str = "") <Markup, Alloc>
fn sse(url: str; on: str = "", swap: str = "") <Markup>
fn anchor(space: AnchorSpace; x: f64 = 0.0, y: f64 = 0.0, z: f64 = -1.5) <Markup, Alloc>
```

| Helper | Attributes emitted |
| --- | --- |
| `on_click(action)` | `data-smith-click="<action>"` |
| `post(url; swap, target)` | `data-on-click="post:<url>"`, and `data-swap` / `data-target` when non-empty |
| `get(url; swap, target)` | `data-on-click="get:<url>"`, and `data-swap` / `data-target` when non-empty |
| `sse(url; on, swap)` | `data-sse="<url>"`, and `data-sse-event` / `data-swap` when non-empty |
| `anchor(space; x, y, z)` | `data-xr-anchor="hud"` or `"world"`, and `data-xr-pos="<x> <y> <z>"` |

```
use std.html (Html, button, div, render, text)
use std.ui

fn grocery_card() -> Html <Alloc> {
  render() {
    div(class: "card") {
      ui.anchor(.hud, x: 0.0, y: 0.2, z: -1.5)
      ui.sse("/events", on: "grocery", swap: "outer")
      button {
        ui.post("/groceries/toggle?id=7", swap: "outer", target: "#grocery-list")
        text("Milk")
      }
    }
  }
}
```
