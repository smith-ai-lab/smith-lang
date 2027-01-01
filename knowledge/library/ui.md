---
type: specification
title: UI
description: std.ui, with the client Ui effect (render, swap, set_attr, measure, get_value, set_value, get_checked, set_checked), Rect, SwapMode (including morph and outer_morph), the in-memory capture handler, declarative hypermedia and client event helpers built on std.html, typed event dispatch, and the strict-CSP browser runtime script.
status: built
---

# UI

`std.ui` provides declarative hypermedia and client event markup helpers built on [`std.html`](html.md), alongside the client `Ui` [effect](../language/effect-declarations.md), its in-memory `capture` handler for unit tests, typed JSON event dispatch for `--target wasm_component` clients, and the strict-CSP browser runtime (`runtime_js`).

## Types

```
enum SwapMode {
  inner
  outer
  before_end
  after_begin
  delete
  morph
  outer_morph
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

struct SetValueOp {
  target: str
  value: str
}

struct SetCheckedOp {
  target: str
  checked: bool
}

enum UiOp {
  render: str
  swap: SwapOp
  set_attr: SetAttrOp
  measure: str
  get_value: str
  set_value: SetValueOp
  get_checked: str
  set_checked: SetCheckedOp
}

struct KeyEvent {
  key: str
  meta: bool
  ctrl: bool
  shift: bool
  alt: bool
  repeat: bool
}

struct InputEvent {
  value: str
  checked: bool
  name: str
}

struct FormField {
  name: str
  value: str
}

struct SubmitEvent {
  fields: List[FormField]
  query: str
}
```

`form_field(ev: SubmitEvent, name: str) -> Option[str]` returns the first field value matching `name` in a `SubmitEvent`.

## The `Ui` effect

`Ui` represents client-side DOM or shell mutations, layout measurements, and live form control state: full renders, targeted fragment swaps (including Idiomorph-style DOM morphing), attribute updates, bounding-box reads, and reading/writing live `value` and `checked` properties. Under `--target wasm_component`, unhandled `Ui` operations lower 1:1 to typed WIT imports on `interface ui`.

```
effect Ui {
  fn render(html: str)
  fn swap(target: str, mode: SwapMode, html: str)
  fn set_attr(target: str, name: str, value: str)
  fn measure(target: str) -> Rect
  fn get_value(target: str) -> str
  fn set_value(target: str, value: str)
  fn get_checked(target: str) -> bool
  fn set_checked(target: str, checked: bool)
}
```

| Operation | Does |
| --- | --- |
| `render(html)` | Replaces the root view with `html` |
| `swap(target, mode, html)` | Updates `target` using `mode` (`.inner`, `.outer`, `.before_end`, `.after_begin`, `.delete`, `.morph`, or `.outer_morph`) and `html` |
| `set_attr(target, name, value)` | Sets attribute `name` on `target` to `value` |
| `measure(target)` | Returns the current bounding `Rect` (`x`, `y`, `width`, `height`) of `target` |
| `get_value(target)` | Reads the live `value` property of a form control matching `target` (empty string when absent) |
| `set_value(target, value)` | Sets the live `value` property of a form control matching `target` |
| `get_checked(target)` | Reads the live `checked` property of a checkbox or radio matching `target` |
| `set_checked(target, checked)` | Sets the live `checked` property of a checkbox or radio matching `target` |

### Testing with `capture`

`capture` handles `Ui` in memory and returns every `UiOp` recorded in order, so client UI logic can be tested with `smith test` without a host runtime. Optional `rects`, `values`, and `checked` seed initial selector state for `measure`, `get_value`, and `get_checked`; `set_value` and `set_checked` update the in-memory state for subsequent reads.

```
fn capture(
  body: fn() <Ui>;
  rects: List[(str, Rect)] = [],
  values: List[(str, str)] = [],
  checked: List[(str, bool)] = [],
) -> List[UiOp] <Alloc>
```

```
use std.test (Failed, expect)
use std.ui (Rect, SwapOp, Ui, UiOp, capture, measure, render, set_attr, swap)

fn show_heading(deg: str) <Ui> {
  render("<main>Compass</main>")
  swap("#status", .morph, "<span>Ready</span>")
  set_attr("#arrow", "transform", deg)
  _ = measure("#card")
}

fn test_hud() -> Result[(), Failed] <Alloc> {
  ops = capture(rects: [("#card", Rect(x: 0.0, y: 0.0, width: 320.0, height: 180.0))]) {
    show_heading("rotate(45)")
  }
  try expect { ops.size == 4 }
  expect { ops[1] == UiOp.swap(SwapOp(target: "#status", mode: .morph, html: "<span>Ready</span>")) }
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

fn on_submit(action: str) <Markup>
fn on_submit_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_input(action: str; debounce_ms: Nat = 0) <Markup, Alloc>
fn on_input_with[T](action: str, payload: T; debounce_ms: Nat = 0) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_change(action: str) <Markup>
fn on_change_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_keydown(action: str; prevent_default: bool = false, prevent_keys: str = "") <Markup>
fn on_keydown_with[T](action: str, payload: T; prevent_default: bool = false, prevent_keys: str = "") <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_focus(action: str) <Markup>
fn on_focus_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_blur(action: str) <Markup>
fn on_blur_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn post(url: str; swap: str = "", target: str = "", on: str = "click") <Markup, Alloc>
fn get(url: str; swap: str = "", target: str = "", on: str = "click") <Markup, Alloc>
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
| `on_submit(action)` | `data-smith-submit="<action>"` |
| `on_submit_with(action, payload)` | `data-smith-submit="<action>"` and `data-smith-arg="<json>"` |
| `on_input(action; debounce_ms)` | `data-smith-input="<action>"`, and `data-smith-debounce="<ms>"` when `debounce_ms > 0` |
| `on_input_with(action, payload; debounce_ms)` | `data-smith-input="<action>"`, `data-smith-arg="<json>"`, and optional `data-smith-debounce` |
| `on_change(action)` | `data-smith-change="<action>"` |
| `on_change_with(action, payload)` | `data-smith-change="<action>"` and `data-smith-arg="<json>"` |
| `on_keydown(action; prevent_default, prevent_keys)` | `data-smith-keydown="<action>"`, and `data-smith-prevent-default="true"` or `data-smith-prevent-keys="<keys>"` |
| `on_keydown_with(action, payload; ...)` | `data-smith-keydown="<action>"`, `data-smith-arg="<json>"`, and optional prevent-default attribute |
| `on_focus(action)` / `on_focus_with(action, payload)` | `data-smith-focus="<action>"` (and optional `data-smith-arg`) |
| `on_blur(action)` / `on_blur_with(action, payload)` | `data-smith-blur="<action>"` (and optional `data-smith-arg`) |
| `post(url; swap, target, on)` | `data-on-<on>="post:<url>"` (`click`, `submit`, `change`, or `input`), and `data-swap` / `data-target` when non-empty |
| `get(url; swap, target, on)` | `data-on-<on>="get:<url>"` (`click`, `submit`, `change`, or `input`), and `data-swap` / `data-target` when non-empty |
| `sse(url; on, swap)` | `data-sse="<url>"`, and `data-sse-event` / `data-swap` when non-empty |

## Dispatching client events and browser runtime

`dispatch_event` decodes a JSON `data-smith-arg` or event payload string (`SubmitEvent`, `InputEvent`, `KeyEvent`, or any `Deserialize` struct) into `T` and invokes `handler`. Inside a `--target wasm_component` module, an exported `pub fn on_event(id: str, payload: str) <Ui, Alloc>` matches on `id` and delegates each case to `dispatch_event`.

`runtime_js() -> str` returns the self-contained strict-CSP browser script exposing `globalThis.SmithUi` (`morphInner`, `morphOuter`, `applySwap`, `createUiImports`, `attachRuntime`, `serializeForm`, `serializeInput`, `serializeKey`, `matchesPreventKeys`). It intercepts `<form>` submit (`preventDefault()`), debounces `on_input`, checks `data-smith-prevent-default` / `data-smith-prevent-keys` on `on_keydown`, delegates `focusin`/`focusout` for `on_focus`/`on_blur`, bridges all `Ui` WIT imports (`render`, `swap`, `set-attr`, `measure`, `get-value`, `set-value`, `get-checked`, `set-checked`), and implements Idiomorph-style `morph` / `outer_morph` preserving active input focus and caret selection, scroll position, `<details>`/`<dialog>` `open` state, and keyed `id` elements.

```
fn dispatch_event[T](payload: str, handler: fn(T) <Ui, Alloc>) -> Result[(), ReadError] <Alloc>
  requires Deserialize[T]
  requires Discard[T]

fn runtime_js() -> str
```

```
use std.ui (KeyEvent, SubmitEvent, Ui, dispatch_event, form_field, get_value, set_value, swap)

pub fn on_event(id: str, payload: str) <Ui, Alloc> {
  match id {
    "save_form" {
      _ = dispatch_event(payload) { ev: SubmitEvent ->
        title = match form_field(ev, "title") {
          .some(v) { v }
          .none { get_value("#title") }
        }
        set_value("#title", "")
        swap("#list", .morph, "<li>{title}</li>")
      }
    }
    "shortcut" {
      _ = dispatch_event(payload) { ev: KeyEvent ->
        if (ev.meta or ev.ctrl) and ev.key == "k" {
          swap("#palette", .outer_morph, "<dialog id=\"palette\" open>Search</dialog>")
        }
      }
    }
    _ { }
  }
}
```

## The forms

| Written | Is |
| --- | --- |
| `render(html)` / `swap(target, mode, html)` / `set_attr(target, name, value)` | Client DOM mutation operations on `Ui` (including `.morph` and `.outer_morph`) |
| `measure(target)` | Reads the bounding `Rect` of `target` on `Ui` |
| `get_value(target)` / `set_value(target, value)` | Reads or writes the live `value` property of a form control on `Ui` |
| `get_checked(target)` / `set_checked(target, checked)` | Reads or writes the live `checked` property of a checkbox or radio on `Ui` |
| `capture(rects: [...], values: [...], checked: [...]) { ... }` | Runs `Ui` in memory, returning recorded `UiOp`s |
| `on_mount` / `on_click` / `on_unmount` / `on_pointer_move` / `on_submit` / `on_input` / `on_change` / `on_keydown` / `on_focus` / `on_blur` | Strict-CSP `data-smith-*` event and lifecycle attributes |
| `on_*_with(action, payload)` | Strict-CSP `data-smith-*` plus JSON `data-smith-arg` checked for `Serialize` + `Deserialize` |
| `dispatch_event(payload) { arg: T -> ... }` | Decodes a JSON payload (`SubmitEvent`, `InputEvent`, `KeyEvent`, or custom struct) and runs a `Ui` handler |
| `post(url; swap, target, on)` / `get(url; swap, target, on)` / `sse(url; on, swap)` | Declarative hypermedia attributes on `Markup` |
| `runtime_js()` | Self-contained strict-CSP browser runtime script for `std.ui` components |
