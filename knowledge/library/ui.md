---
type: specification
title: UI
description: std.ui, with the client Ui effect (render, swap, set_attr, measure, get_value, set_value, get_checked, set_checked, push_url, replace_url, location, focus, blur, scroll_into_view, show_modal, close_dialog, show_popover, hide_popover, toggle_popover, set_timeout, clear_timeout, request_animation_frame, cancel_animation_frame, storage_get, storage_set, storage_remove, idb_get, idb_set, idb_delete, idb_list, webauthn_create, webauthn_get, clipboard_write, is_online), Rect, SwapMode (including morph and outer_morph), the in-memory capture handler, declarative hypermedia, OOB, and client event helpers built on std.html, typed event dispatch, and the strict-CSP browser runtime script.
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

struct SetTimeoutOp {
  ms: u32
  action: str
  payload: str
}

struct RequestAnimationFrameOp {
  action: str
  payload: str
}

struct StorageSetOp {
  key: str
  value: str
}

struct IdbGetOp {
  store: str
  key: str
  on_result: str
}

struct IdbSetOp {
  store: str
  key: str
  value: str
  on_result: str
}

struct IdbDeleteOp {
  store: str
  key: str
  on_result: str
}

struct IdbListOp {
  store: str
  on_result: str
}

struct WebAuthnOp {
  options_json: str
  on_result: str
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
  push_url: str
  replace_url: str
  location
  focus: str
  blur: str
  scroll_into_view: str
  show_modal: str
  close_dialog: str
  show_popover: str
  hide_popover: str
  toggle_popover: str
  set_timeout: SetTimeoutOp
  clear_timeout: u32
  request_animation_frame: RequestAnimationFrameOp
  cancel_animation_frame: u32
  storage_get: str
  storage_set: StorageSetOp
  storage_remove: str
  idb_get: IdbGetOp
  idb_set: IdbSetOp
  idb_delete: IdbDeleteOp
  idb_list: IdbListOp
  webauthn_create: WebAuthnOp
  webauthn_get: WebAuthnOp
  clipboard_write: str
  is_online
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

struct PopstateEvent {
  url: str
}

struct ToggleEvent {
  new_state: str
  old_state: str
  open: bool
}

struct TimerEvent {
  id: u32
}

struct FrameEvent {
  id: u32
  timestamp: u64
}

struct IdbEntry {
  key: str
  value: str
}

struct IdbEvent {
  ok: bool
  store: str
  key: str
  value: str
  found: bool
  entries: List[IdbEntry]
  error: str
}

struct WebAuthnEvent {
  ok: bool
  id: str
  raw_id: str
  client_data_json: str
  attestation_object: str
  authenticator_data: str
  signature: str
  user_handle: str
  error: str
}

struct OnlineEvent {
  online: bool
}
```

`form_field(ev: SubmitEvent, name: str) -> Option[str]` returns the first field value matching `name` in a `SubmitEvent`.

## The `Ui` effect

`Ui` represents client-side DOM or shell mutations, layout measurements, live form control state, browser history navigation, focus and scroll control, native `<dialog>` and `popover` control, timers and animation frames, `localStorage` and IndexedDB storage, WebAuthn ceremonies, clipboard writes, and online/offline status. Under `--target wasm_component`, unhandled `Ui` operations lower 1:1 to typed WIT imports on `interface ui`.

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
  fn push_url(url: str)
  fn replace_url(url: str)
  fn location() -> str
  fn focus(target: str)
  fn blur(target: str)
  fn scroll_into_view(target: str)
  fn show_modal(target: str)
  fn close_dialog(target: str)
  fn show_popover(target: str)
  fn hide_popover(target: str)
  fn toggle_popover(target: str)
  fn set_timeout(ms: u32, action: str, payload: str) -> u32
  fn clear_timeout(id: u32)
  fn request_animation_frame(action: str, payload: str) -> u32
  fn cancel_animation_frame(id: u32)
  fn storage_get(key: str) -> Option[str]
  fn storage_set(key: str, value: str)
  fn storage_remove(key: str)
  fn idb_get(store: str, key: str, on_result: str)
  fn idb_set(store: str, key: str, value: str, on_result: str)
  fn idb_delete(store: str, key: str, on_result: str)
  fn idb_list(store: str, on_result: str)
  fn webauthn_create(options_json: str, on_result: str)
  fn webauthn_get(options_json: str, on_result: str)
  fn clipboard_write(text: str)
  fn is_online() -> bool
}
```

| Operation | Does |
| --- | --- |
| `render(html)` | Replaces the root view with `html` |
| `swap(target, mode, html)` | Updates `target` using `mode` (`.inner`, `.outer`, `.before_end`, `.after_begin`, `.delete`, `.morph`, or `.outer_morph`) and `html` (extracting any `data-smith-oob` elements into their own targets) |
| `set_attr(target, name, value)` | Sets attribute `name` on `target` to `value` |
| `measure(target)` | Returns the current bounding `Rect` (`x`, `y`, `width`, `height`) of `target` |
| `get_value(target)` | Reads the live `value` property of a form control matching `target` (empty string when absent) |
| `set_value(target, value)` | Sets the live `value` property of a form control matching `target` |
| `get_checked(target)` | Reads the live `checked` property of a checkbox or radio matching `target` |
| `set_checked(target, checked)` | Sets the live `checked` property of a checkbox or radio matching `target` |
| `push_url(url)` | Pushes a new browser history entry (`history.pushState`) at `url` |
| `replace_url(url)` | Replaces the current browser history entry (`history.replaceState`) with `url` |
| `location()` | Reads the current path and query string (for example `"/tasks?filter=open"`) |
| `focus(target)` | Moves keyboard focus to `target` |
| `blur(target)` | Removes keyboard focus from `target` |
| `scroll_into_view(target)` | Scrolls `target` into view (`scrollIntoView({ block: "nearest" })`) |
| `show_modal(target)` | Opens a `<dialog>` element matching `target` modally (`showModal()`) |
| `close_dialog(target)` | Closes a `<dialog>` element matching `target` (`close()`) |
| `show_popover(target)` | Shows a `[popover]` element matching `target` (`showPopover()`) |
| `hide_popover(target)` | Hides a `[popover]` element matching `target` (`hidePopover()`) |
| `toggle_popover(target)` | Toggles a `[popover]` element matching `target` (`togglePopover()`) |
| `set_timeout(ms, action, payload)` | Schedules `action` after `ms` milliseconds and returns a `u32` timer id (dispatches `payload` when non-empty, or `TimerEvent` JSON when empty) |
| `clear_timeout(id)` | Cancels a pending timeout scheduled by `set_timeout` |
| `request_animation_frame(action, payload)` | Schedules `action` for the next animation frame and returns a `u32` frame id (dispatches `payload` when non-empty, or `FrameEvent` JSON when empty) |
| `cancel_animation_frame(id)` | Cancels a pending animation frame scheduled by `request_animation_frame` |
| `storage_get(key)` | Reads `key` from `localStorage`, returning `.some(value)` or `.none` |
| `storage_set(key, value)` | Writes `value` under `key` in `localStorage` |
| `storage_remove(key)` | Removes `key` from `localStorage` |
| `idb_get(store, key, on_result)` | Reads `(store, key)` from IndexedDB asynchronously and dispatches an `IdbEvent` JSON payload to `on_result` |
| `idb_set(store, key, value, on_result)` | Writes `(store, key, value)` to IndexedDB asynchronously and dispatches an `IdbEvent` JSON payload to `on_result` |
| `idb_delete(store, key, on_result)` | Deletes `(store, key)` from IndexedDB asynchronously and dispatches an `IdbEvent` JSON payload to `on_result` |
| `idb_list(store, on_result)` | Lists all `{ key, value }` entries in `store` from IndexedDB asynchronously and dispatches an `IdbEvent` JSON payload to `on_result` |
| `webauthn_create(options_json, on_result)` | Runs `navigator.credentials.create` (decoding base64url challenge/user.id/excludeCredentials) and dispatches a `WebAuthnEvent` JSON payload to `on_result` matching [`std.passkey`](passkey.md) |
| `webauthn_get(options_json, on_result)` | Runs `navigator.credentials.get` (decoding base64url challenge/allowCredentials) and dispatches a `WebAuthnEvent` JSON payload to `on_result` matching [`std.passkey`](passkey.md) |
| `clipboard_write(text)` | Writes `text` to `navigator.clipboard.writeText` |
| `is_online()` | Returns `navigator.onLine` |

### Testing with `capture`

`capture` handles `Ui` in memory and returns every `UiOp` recorded in order, so client UI logic can be tested with `smith test` without a host runtime. Optional `rects`, `values`, `checked`, `location`, `storage`, and `online` seed initial state for `measure`, `get_value`, `get_checked`, `location`, `storage_get`, and `is_online`; writes update the in-memory state for subsequent reads.

```
fn capture(
  body: fn() <Ui>;
  rects: List[(str, Rect)] = [],
  values: List[(str, str)] = [],
  checked: List[(str, bool)] = [],
  location: str = "/",
  storage: List[(str, str)] = [],
  online: bool = true,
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

fn on_popstate(action: str) <Markup>
fn on_popstate_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_toggle(action: str) <Markup>
fn on_toggle_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_cancel(action: str) <Markup>
fn on_cancel_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_online(action: str) <Markup>
fn on_online_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn on_offline(action: str) <Markup>
fn on_offline_with[T](action: str, payload: T) <Markup, Alloc>
  requires Serialize[T]
  requires Deserialize[T]
  requires Discard[T]

fn oob(target: str = ""; mode: SwapMode = .outer_morph) <Markup, Alloc>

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
| `on_popstate(action)` / `on_popstate_with(action, payload)` | `data-smith-popstate="<action>"` (and optional `data-smith-arg`) |
| `on_toggle(action)` / `on_toggle_with(action, payload)` | `data-smith-toggle="<action>"` (and optional `data-smith-arg`) |
| `on_cancel(action)` / `on_cancel_with(action, payload)` | `data-smith-cancel="<action>"` (and optional `data-smith-arg`) |
| `on_online(action)` / `on_online_with(action, payload)` | `data-smith-online="<action>"` (and optional `data-smith-arg`) |
| `on_offline(action)` / `on_offline_with(action, payload)` | `data-smith-offline="<action>"` (and optional `data-smith-arg`) |
| `oob(target; mode)` | `data-smith-oob="<mode>:<target>"` (or `data-smith-oob="<mode>"` when `target` is empty, matching by element `id`) |
| `post(url; swap, target, on)` | `data-on-<on>="post:<url>"` (`click`, `submit`, `change`, or `input`), and `data-swap` / `data-target` when non-empty |
| `get(url; swap, target, on)` | `data-on-<on>="get:<url>"` (`click`, `submit`, `change`, or `input`), and `data-swap` / `data-target` when non-empty |
| `sse(url; on, swap)` | `data-sse="<url>"`, and `data-sse-event` / `data-swap` when non-empty |

## Dispatching client events and browser runtime

`decode_event` decodes a JSON `data-smith-arg` or event payload string into `T`. `dispatch_event` decodes the payload into `T` and invokes `handler`; because `handler` has type `fn(T)`, it may perform any effects permitted by the caller (for example `<Ui, Alloc>`, `<Ui, Http, Alloc>`, or a custom effect). Inside a `--target wasm_component` module, an exported `pub fn on_event(id: str, payload: str) <Ui, Alloc>` matches on `id` and delegates each case to `dispatch_event` or `decode_event`.

`runtime_js() -> str` returns the self-contained strict-CSP browser script exposing `globalThis.SmithUi` (`morphInner`, `morphOuter`, `applySwap`, `createUiImports`, `attachRuntime`, `extractCoreModule`, `mountSmithComponent`, `currentLocation`, `isSafeHistoryUrl`, `parseOobSpec`, `base64UrlToBytes`, `bytesToBase64Url`, `decodeCreationOptions`, `decodeRequestOptions`, `serializeForm`, `serializeSubmitPayload`, `serializeInput`, `serializeKey`, `serializeToggle`, `matchesPreventKeys`).

- **Link clicks:** Plain left-clicks (`button === 0` with no `metaKey`, `ctrlKey`, `shiftKey`, or `altKey`) on `<a href>` elements matching `[data-smith-click]` (or descendants thereof) call `ev.preventDefault()` before dispatching so Wasm handles navigation without a full-page reload; modifier and middle clicks fall through to the browser unchanged.
- **Form submission:** `<form data-smith-submit>` calls `ev.preventDefault()` and serializes form fields into `{ fields, query }`. When `data-smith-arg` is also present, both are preserved: a JSON object `data-smith-arg` is merged with the form's input key-value pairs plus `fields` and `query` (form inputs override matching static defaults); a non-object `data-smith-arg` is wrapped as `{ arg, fields, query }`.
- **Lifecycle cleanup:** `attachRuntime(root, dispatch, opts)` returns `{ applySwap, morphInner, morphOuter, dispose }`. Calling `dispose()` is idempotent and removes all `root` and `window` listeners, disconnects the `MutationObserver`, clears pending `on_input` debounce timers, and (when `opts.uiImports` is passed or via `mountSmithComponent`) cancels pending `setTimeout` and `requestAnimationFrame` handles. `createUiImports(...)` also attaches a non-enumerable `dispose()` method.
- **Direct browser mounting:** `extractCoreModule(bytes)` accepts either a core Wasm module (`\0asm\x01\0\0\0`) or a `--target wasm_component` binary (`\0asm\x0d\0\x01\0`, extracting its core module section `id = 1`). `mountSmithComponent(urlOrBytes, root, opts)` fetches or accepts raw bytes, extracts the core module, instantiates it with `createUiImports` (merged with any extra `opts.imports`), attaches the runtime, invokes `exports.init()` when present (unless `opts.init === false`), and returns `{ instance, exports, dispatch, applySwap, dispose }`.
- **Events, swaps, and `Ui` bridge:** Debounces `on_input`, checks `data-smith-prevent-default` / `data-smith-prevent-keys` on `on_keydown`, delegates `focusin`/`focusout` for `on_focus`/`on_blur`, captures non-bubbling `toggle` and `cancel` events for `<details>`/`[popover]`/`<dialog>`, listens for `window` `popstate`, `online`, and `offline` events, extracts and applies `data-smith-oob` out-of-band elements during `applySwap`, bridges all `Ui` WIT imports (`render`, `swap`, `set-attr`, `measure`, `get-value`, `set-value`, `get-checked`, `set-checked`, `push-url`, `replace-url`, `location`, `focus`, `blur`, `scroll-into-view`, `show-modal`, `close-dialog`, `show-popover`, `hide-popover`, `toggle-popover`, `set-timeout`, `clear-timeout`, `request-animation-frame`, `cancel-animation-frame`, `storage-get`, `storage-set`, `storage-remove`, `idb-get`, `idb-set`, `idb-delete`, `idb-list`, `webauthn-create`, `webauthn-get`, `clipboard-write`, `is-online`), and implements Idiomorph-style `morph` / `outer_morph` preserving active input focus and caret selection, scroll position, `<details>`/`<dialog>` `open` state, and keyed `id` elements. All browser APIs are wrapped in defensive `try`/`catch` so unavailable or denied permissions report clean error events or no-ops without crashing WebAssembly.

```
fn decode_event[T](payload: str) -> Result[T, ReadError] <Alloc>
  requires Deserialize[T]
  requires Discard[T]

fn dispatch_event[T](payload: str, handler: fn(T)) -> Result[(), ReadError] <Alloc>
  requires Deserialize[T]
  requires Discard[T]

fn runtime_js() -> str
```

```
use std.ui (KeyEvent, PopstateEvent, SubmitEvent, Ui, dispatch_event, focus, form_field, get_value, push_url, set_value, show_modal, swap)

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
          show_modal("#palette")
          focus("#palette-input")
        }
      }
    }
    "route" {
      _ = dispatch_event(payload) { ev: PopstateEvent ->
        push_url(ev.url)
      }
    }
    _ { }
  }
}
```

In the browser, serve `runtime_js()` as a static script and boot a `--target wasm_component` binary directly:

```html
<div id="app"></div>
<script src="/smith-ui.js"></script>
<script>SmithUi.mountSmithComponent("/app.wasm", document.getElementById("app"));</script>
```

## The forms

| Written | Is |
| --- | --- |
| `render(html)` / `swap(target, mode, html)` / `set_attr(target, name, value)` | Client DOM mutation operations on `Ui` (including `.morph`, `.outer_morph`, and `data-smith-oob` extraction) |
| `measure(target)` | Reads the bounding `Rect` of `target` on `Ui` |
| `get_value(target)` / `set_value(target, value)` | Reads or writes the live `value` property of a form control on `Ui` |
| `get_checked(target)` / `set_checked(target, checked)` | Reads or writes the live `checked` property of a checkbox or radio on `Ui` |
| `push_url(url)` / `replace_url(url)` / `location()` | Browser history navigation and current path+query read on `Ui` |
| `focus(target)` / `blur(target)` / `scroll_into_view(target)` | Focus and scroll management on `Ui` |
| `show_modal(target)` / `close_dialog(target)` | Native `<dialog>` modal open and close on `Ui` |
| `show_popover(target)` / `hide_popover(target)` / `toggle_popover(target)` | Native `[popover]` show, hide, and toggle on `Ui` |
| `set_timeout(ms, action, payload)` / `clear_timeout(id)` | Timers dispatching `action` through the `Ui` event bus |
| `request_animation_frame(action, payload)` / `cancel_animation_frame(id)` | Animation frame callbacks dispatching `action` through the `Ui` event bus |
| `storage_get(key)` / `storage_set(key, value)` / `storage_remove(key)` | Synchronous `localStorage` reads, writes, and removals on `Ui` |
| `idb_get` / `idb_set` / `idb_delete` / `idb_list` | Asynchronous IndexedDB key-value operations dispatching `IdbEvent` to `on_result` |
| `webauthn_create(options_json, on_result)` / `webauthn_get(options_json, on_result)` | Browser WebAuthn passkey registration and sign-in dispatching `WebAuthnEvent` matching `std.passkey` |
| `clipboard_write(text)` / `is_online()` | Clipboard write (`navigator.clipboard.writeText`) and online status (`navigator.onLine`) on `Ui` |
| `capture(rects: [...], values: [...], checked: [...], location: "...", storage: [...], online: true) { ... }` | Runs `Ui` in memory, returning recorded `UiOp`s |
| `on_mount` / `on_click` / `on_unmount` / `on_pointer_move` / `on_submit` / `on_input` / `on_change` / `on_keydown` / `on_focus` / `on_blur` / `on_popstate` / `on_toggle` / `on_cancel` / `on_online` / `on_offline` | Strict-CSP `data-smith-*` event and lifecycle attributes |
| `on_*_with(action, payload)` | Strict-CSP `data-smith-*` plus JSON `data-smith-arg` checked for `Serialize` + `Deserialize` |
| `oob(target; mode)` | Out-of-band `data-smith-oob` swap attribute for multi-target fragment responses |
| `decode_event(payload)` | Decodes a JSON payload into `T` |
| `dispatch_event(payload) { arg: T -> ... }` | Decodes a JSON payload (`SubmitEvent`, `InputEvent`, `KeyEvent`, `PopstateEvent`, `ToggleEvent`, `TimerEvent`, `FrameEvent`, `IdbEvent`, `WebAuthnEvent`, `OnlineEvent`, or custom struct) and runs a handler with any effects permitted by the caller |
| `post(url; swap, target, on)` / `get(url; swap, target, on)` / `sse(url; on, swap)` | Declarative hypermedia attributes on `Markup` |
| `runtime_js()` | Self-contained strict-CSP browser runtime script for `std.ui` components (including `extractCoreModule` and `mountSmithComponent`) |
