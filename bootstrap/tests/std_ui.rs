//! `std.ui`: declarative hypermedia helpers built on `std.html`, and the
//! client `Ui` algebraic effect with its in-memory `capture` handler.

use std::process::Command;

use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;
use crate::cli::{folder, stderr};
use crate::webassembly::node;

pub const ONCE: &[Test] = &[
    (
        "ui_capture_records_render_swap_and_set_attr_in_order",
        ui_capture_records_render_swap_and_set_attr_in_order,
    ),
    (
        "ui_capture_measure_returns_mocked_and_default_zero_rects",
        ui_capture_measure_returns_mocked_and_default_zero_rects,
    ),
    (
        "ui_capture_value_and_checked_state_tracks_live_reads_and_writes",
        ui_capture_value_and_checked_state_tracks_live_reads_and_writes,
    ),
    (
        "ui_hypermedia_helpers_emit_expected_data_attributes",
        ui_hypermedia_helpers_emit_expected_data_attributes,
    ),
    (
        "ui_lifecycle_helpers_emit_strict_csp_attributes_with_typed_payloads",
        ui_lifecycle_helpers_emit_strict_csp_attributes_with_typed_payloads,
    ),
    (
        "ui_form_input_keyboard_and_focus_helpers_emit_strict_csp_attributes",
        ui_form_input_keyboard_and_focus_helpers_emit_strict_csp_attributes,
    ),
    (
        "ui_lifecycle_helpers_reject_non_serializable_payloads_at_compile_time",
        ui_lifecycle_helpers_reject_non_serializable_payloads_at_compile_time,
    ),
    (
        "ui_dispatch_event_roundtrips_serialized_payload_into_ui_capture",
        ui_dispatch_event_roundtrips_serialized_payload_into_ui_capture,
    ),
    (
        "ui_dispatch_event_decodes_submit_input_and_key_events",
        ui_dispatch_event_decodes_submit_input_and_key_events,
    ),
    (
        "ui_runtime_js_handles_events_and_preserves_morph_state_in_node",
        ui_runtime_js_handles_events_and_preserves_morph_state_in_node,
    ),
    (
        "ui_helpers_escape_attribute_values_and_ignore_calls_after_children",
        ui_helpers_escape_attribute_values_and_ignore_calls_after_children,
    ),
    (
        "ui_programs_compile_for_every_target",
        ui_programs_compile_for_every_target,
    ),
    (
        "ui_unhandled_in_main_is_refused",
        ui_unhandled_in_main_is_refused,
    ),
];

fn run_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let outcome = scalar::run(&program);
    assert_eq!(
        outcome.status, 0,
        "program failed with status {}: stdout={:?}\n{source}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout)
    );
    String::from_utf8(outcome.stdout).unwrap()
}

fn ui_capture_records_render_swap_and_set_attr_in_order() {
    let source = r##"use std.console (Console, print)
use std.ui (SetAttrOp, SwapMode, SwapOp, Ui, UiOp, capture, measure, render, set_attr, swap)

fn update_hud(heading: str) <Ui> {
  render("<main>Ready</main>")
  swap("#list", .inner, "<li>One</li>")
  swap("#card", .outer, "<article>Two</article>")
  swap("#log", .before_end, "<p>Three</p>")
  swap("#feed", .after_begin, "<p>Four</p>")
  swap("#banner", .delete, "")
  swap("#items", .morph, "<li id=\"a\">Five</li>")
  swap("#panel", .outer_morph, "<section id=\"panel\">Six</section>")
  set_attr("#arrow", "transform", heading)
  _ = measure("#card")
}

fn mode_name(m: SwapMode) -> str {
  match m {
    .inner { "inner" }
    .outer { "outer" }
    .before_end { "before_end" }
    .after_begin { "after_begin" }
    .delete { "delete" }
    .morph { "morph" }
    .outer_morph { "outer_morph" }
  }
}

fn main() <Console, Alloc> {
  ops = capture {
    update_hud("rotate(45)")
  }
  print("{ops.size}")
  loop op in ops {
    match op {
      .render(h) { print("render:{h}") }
      .swap(s) { print("swap:{s.target}:{mode_name(s.mode)}:{s.html}") }
      .set_attr(a) { print("attr:{a.target}:{a.name}:{a.value}") }
      .measure(t) { print("measure:{t}") }
      .get_value(t) { print("get_value:{t}") }
      .set_value(v) { print("set_value:{v.target}:{v.value}") }
      .get_checked(t) { print("get_checked:{t}") }
      .set_checked(c) { print("set_checked:{c.target}:{c.checked}") }
    }
  }
  if ops.size == 10 {
    eq_render = ops[0] == UiOp.render("<main>Ready</main>")
    eq_swap = ops[1] == UiOp.swap(SwapOp(target: "#list", mode: .inner, html: "<li>One</li>"))
    eq_morph = ops[6] == UiOp.swap(SwapOp(target: "#items", mode: .morph, html: "<li id=\"a\">Five</li>"))
    eq_outer_morph = ops[7] == UiOp.swap(SwapOp(target: "#panel", mode: .outer_morph, html: "<section id=\"panel\">Six</section>"))
    eq_attr = ops[8] == UiOp.set_attr(SetAttrOp(target: "#arrow", name: "transform", value: "rotate(45)"))
    eq_measure = ops[9] == UiOp.measure("#card")
    print("{eq_render},{eq_swap},{eq_morph},{eq_outer_morph},{eq_attr},{eq_measure}")
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "10\n",
            "render:<main>Ready</main>\n",
            "swap:#list:inner:<li>One</li>\n",
            "swap:#card:outer:<article>Two</article>\n",
            "swap:#log:before_end:<p>Three</p>\n",
            "swap:#feed:after_begin:<p>Four</p>\n",
            "swap:#banner:delete:\n",
            "swap:#items:morph:<li id=\"a\">Five</li>\n",
            "swap:#panel:outer_morph:<section id=\"panel\">Six</section>\n",
            "attr:#arrow:transform:rotate(45)\n",
            "measure:#card\n",
            "true,true,true,true,true,true\n",
        )
    );
}

fn ui_capture_measure_returns_mocked_and_default_zero_rects() {
    let source = r##"use std.console (Console, print)
use std.ui (Rect, Ui, UiOp, capture, measure, set_attr)

fn align_panel() <Ui, Alloc> {
  r = measure("#card")
  missing = measure("#unknown")
  set_attr("#card", "data-size", "{r.x},{r.y},{r.width},{r.height}|{missing.width},{missing.height}")
}

fn main() <Console, Alloc> {
  ops = capture(rects: [("#card", Rect(x: 12.5, y: 24.0, width: 320.0, height: 180.0))]) {
    align_panel()
  }
  print("{ops.size}")
  loop op in ops {
    match op {
      .measure(t) { print("measure:{t}") }
      .set_attr(a) { print("attr:{a.target}:{a.name}:{a.value}") }
      _ { }
    }
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "3\n",
            "measure:#card\n",
            "measure:#unknown\n",
            "attr:#card:data-size:12.5,24.0,320.0,180.0|0.0,0.0\n",
        )
    );
}

fn ui_hypermedia_helpers_emit_expected_data_attributes() {
    let source = r##"use std.console (Console, print)
use std.html (button, div, render, section, text)
use std.ui

fn main() <Console, Alloc> {
  p1 = render() {
    button(class: "btn") {
      ui.on_click("toggle_item")
      text("Toggle")
    }
  }
  p2 = render() {
    button {
      ui.post("/items/toggle")
      text("Post")
    }
  }
  p3 = render() {
    button {
      ui.post("/items/toggle?id=7", swap: "outer", target: "#grocery-list")
      text("Milk")
    }
  }
  p4 = render() {
    button {
      ui.get("/items", swap: "inner", target: "#list")
      text("Refresh")
    }
  }
  p5 = render() {
    div(id: "stream") {
      ui.sse("/events")
    }
  }
  p6 = render() {
    section(id: "live") {
      ui.sse("/events", on: "grocery", swap: "before_end")
      text("Live")
    }
  }
  print("{p1}")
  print("{p2}")
  print("{p3}")
  print("{p4}")
  print("{p5}")
  print("{p6}")
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "<button class=\"btn\" data-smith-click=\"toggle_item\">Toggle</button>\n",
            "<button data-on-click=\"post:/items/toggle\">Post</button>\n",
            "<button data-on-click=\"post:/items/toggle?id=7\" data-swap=\"outer\" data-target=\"#grocery-list\">Milk</button>\n",
            "<button data-on-click=\"get:/items\" data-swap=\"inner\" data-target=\"#list\">Refresh</button>\n",
            "<div id=\"stream\" data-sse=\"/events\"></div>\n",
            "<section id=\"live\" data-sse=\"/events\" data-sse-event=\"grocery\" data-swap=\"before_end\">Live</section>\n",
        )
    );
}

fn ui_lifecycle_helpers_emit_strict_csp_attributes_with_typed_payloads() {
    let source = r##"use std.console (Console, print)
use std.html (button, div, render, section, text)
use std.ui

struct ToggleArg {
  id: Int
  done: bool
}

struct TargetArg {
  target: str
}

fn main() <Console, Alloc> {
  plain = render() {
    div(id: "card") {
      ui.on_mount("init_card")
      ui.on_unmount("cleanup_card")
      ui.on_pointer_move("track_pointer")
      text("Card")
    }
  }
  with_payloads = render() {
    section {
      ui.on_mount_with("mount_panel", TargetArg(target: "#panel"))
      button {
        ui.on_click_with("toggle_item", ToggleArg(id: 7, done: true))
        text("Milk")
      }
      div {
        ui.on_unmount_with("drop_panel", TargetArg(target: "#panel"))
      }
      div {
        ui.on_pointer_move_with("drag_panel", TargetArg(target: "#drag"))
      }
    }
  }
  print("{plain}")
  print("{with_payloads}")
}
"##;
    let out = run_stdout(source);
    assert!(
        !out.contains("onclick=") && !out.contains("<script"),
        "must emit strict-CSP data attributes only, got:\n{out}"
    );
    assert_eq!(
        out,
        concat!(
            "<div id=\"card\" data-smith-mount=\"init_card\" data-smith-unmount=\"cleanup_card\" data-smith-pointer-move=\"track_pointer\">Card</div>\n",
            "<section data-smith-mount=\"mount_panel\" data-smith-arg=\"{&quot;target&quot;:&quot;#panel&quot;}\">",
            "<button data-smith-click=\"toggle_item\" data-smith-arg=\"{&quot;id&quot;:7,&quot;done&quot;:true}\">Milk</button>",
            "<div data-smith-unmount=\"drop_panel\" data-smith-arg=\"{&quot;target&quot;:&quot;#panel&quot;}\"></div>",
            "<div data-smith-pointer-move=\"drag_panel\" data-smith-arg=\"{&quot;target&quot;:&quot;#drag&quot;}\"></div>",
            "</section>\n",
        )
    );
}

fn ui_lifecycle_helpers_reject_non_serializable_payloads_at_compile_time() {
    let cases = [
        (
            "Serialize",
            r##"use std.html (button, render, text)
use std.serialize (Serialize)
use std.ui

struct ServerToken {
  secret: str
}

without Serialize for ServerToken

fn main() <Alloc> {
  _ = render() {
    button {
      ui.on_click_with("bad", ServerToken(secret: "nope"))
      text("Bad")
    }
  }
}
"##,
        ),
        (
            "Deserialize",
            r##"use std.deserialize (Deserialize)
use std.html (div, render)
use std.ui

struct WriteOnly {
  id: Int
}

without Deserialize for WriteOnly

fn main() <Alloc> {
  _ = render() {
    div {
      ui.on_mount_with("bad", WriteOnly(id: 1))
    }
  }
}
"##,
        ),
        (
            "Tx",
            r##"use std.html (button, render, text)
use std.sql (Sql, Tx, begin, commit)
use std.ui

fn leak(tx: take Tx) <Sql, Alloc> {
  _ = render() {
    button {
      ui.on_click_with("leak_tx", tx)
      text("Leak")
    }
  }
  _ = commit(take tx)
}

fn main() <Sql, Alloc> {
  match begin() {
    .ok(tx) { leak(take tx) }
    .err(e) { }
  }
}
"##,
        ),
    ];

    for (expected, source) in cases {
        match smith::check(source.as_bytes()) {
            Ok(_) => panic!("expected compile-time rejection for {expected}:\n{source}"),
            Err(errors) => {
                assert!(
                    errors
                        .iter()
                        .any(|e| e.message.contains(expected)
                            || e.message.contains("Serialize")
                            || e.message.contains("Deserialize")
                            || e.message.contains("Discard")),
                    "expected error mentioning {expected}/Serialize/Deserialize/Discard, got: {errors:?}"
                );
            }
        }
    }
}

fn ui_dispatch_event_roundtrips_serialized_payload_into_ui_capture() {
    let source = r##"use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (encode)
use std.ui (Rect, Ui, capture, dispatch_event, measure, set_attr, swap)

struct ToggleArg {
  id: Int
  label: str
}

fn on_event(id: str, payload: str) -> Result[(), ReadError] <Ui, Alloc> {
  match id {
    "toggle_item" {
      dispatch_event(payload) { arg: ToggleArg ->
        r = measure("#item-{arg.id}")
        swap("#item-{arg.id}", .inner, "<span>{arg.label}</span>")
        set_attr("#item-{arg.id}", "data-width", "{r.width}")
      }
    }
    _ { .ok(()) }
  }
}

fn main() <Console, Alloc> {
  wire = encode(ToggleArg(id: 7, label: "Milk"))
  mut bad_failed = false
  ops = capture(rects: [("#item-7", Rect(x: 0.0, y: 0.0, width: 240.0, height: 48.0))]) {
    _ = on_event("toggle_item", wire)
    match on_event("toggle_item", "\{not json") {
      .ok(_) { }
      .err(_) { bad_failed = true }
    }
  }
  print("bad_failed={bad_failed}")
  print("ops={ops.size}")
  loop op in ops {
    match op {
      .measure(t) { print("measure:{t}") }
      .swap(s) { print("swap:{s.target}:{s.html}") }
      .set_attr(a) { print("attr:{a.target}:{a.name}:{a.value}") }
      _ { }
    }
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "bad_failed=true\n",
            "ops=3\n",
            "measure:#item-7\n",
            "swap:#item-7:<span>Milk</span>\n",
            "attr:#item-7:data-width:240.0\n",
        )
    );
}

fn ui_helpers_escape_attribute_values_and_ignore_calls_after_children() {
    let source = r##"use std.console (Console, print)
use std.html (button, div, render, text)
use std.ui

fn main() <Console, Alloc> {
  escaped = render() {
    button {
      ui.on_click("a\"b&<c>'d")
      ui.post("/q?a=1&b=\"2\"", swap: "<x>", target: "#t'1")
      ui.sse("/s?k=1&v=2", on: "e<1>", swap: "s\"2")
      text("Go")
    }
  }
  late = render() {
    div {
      text("Already open closed")
      ui.on_click("ignored")
    }
  }
  print("{escaped}")
  print("{late}")
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "<button data-smith-click=\"a&quot;b&amp;&lt;c&gt;&#39;d\" data-on-click=\"post:/q?a=1&amp;b=&quot;2&quot;\" data-swap=\"&lt;x&gt;\" data-target=\"#t&#39;1\" data-sse=\"/s?k=1&amp;v=2\" data-sse-event=\"e&lt;1&gt;\" data-swap=\"s&quot;2\">Go</button>\n",
            "<div>Already open closed</div>\n",
        )
    );
}

fn ui_programs_compile_for_every_target() {
    let source = r##"use std.html (Html, button, div, render, text)
use std.ui

fn page() -> Html <Alloc> {
  render() {
    div(class: "panel") {
      ui.on_mount("init_panel")
      ui.on_unmount("drop_panel")
      ui.on_pointer_move("drag_panel")
      ui.sse("/stream", on: "update", swap: "inner")
      button {
        ui.on_click("ping")
        ui.post("/ping", swap: "outer", target: "#status")
        text("Ping")
      }
    }
  }
}

fn client_step() <ui.Ui> {
  ui.render("<p>ok</p>")
  _ = ui.measure("#status")
  ui.swap("#status", .inner, "<span>done</span>")
  ui.set_attr("#compass", "data-heading", "90")
}

fn main() <Alloc> {
  html_out = page()
  ops = ui.capture(rects: [("#status", ui.Rect(x: 0.0, y: 0.0, width: 100.0, height: 20.0))]) {
    client_step()
  }
  s = "{html_out}"
  if s.size == 0 and ops.size == 0 {
    ()
  }
}
"##;
    for target in Target::ALL {
        if let Err(e) = compile(source.as_bytes(), *target) {
            panic!("{e:?} on {target:?}");
        }
    }
}

fn ui_unhandled_in_main_is_refused() {
    let source = r##"use std.ui (Ui, render)

fn main() <Ui> {
  render("<p>hi</p>")
}
"##;
    match lower(source.as_bytes()) {
        Ok(_) => panic!("expected unhandled Ui in main to be refused"),
        Err(errors) => {
            assert!(
                errors.iter().any(|e| e.message.contains("Ui")),
                "expected error mentioning Ui, got: {errors:?}"
            );
        }
    }
}

fn ui_capture_value_and_checked_state_tracks_live_reads_and_writes() {
    let source = r##"use std.console (Console, print)
use std.ui (SetCheckedOp, SetValueOp, Ui, UiOp, capture, get_checked, get_value, set_attr, set_checked, set_value)

fn sync_controls() <Ui, Alloc> {
  v1 = get_value("#title")
  v_missing = get_value("#absent")
  set_value("#title", "Updated")
  v2 = get_value("#title")
  c1 = get_checked("#done")
  c_missing = get_checked("#absent")
  set_checked("#done", false)
  c2 = get_checked("#done")
  set_attr("#summary", "data-out", "{v1}|{v_missing}|{v2}|{c1}|{c_missing}|{c2}")
}

fn main() <Console, Alloc> {
  ops = capture(
    values: [("#title", "Initial")],
    checked: [("#done", true)],
  ) {
    sync_controls()
  }
  print("{ops.size}")
  loop op in ops {
    match op {
      .get_value(t) { print("get_value:{t}") }
      .set_value(v) { print("set_value:{v.target}:{v.value}") }
      .get_checked(t) { print("get_checked:{t}") }
      .set_checked(c) { print("set_checked:{c.target}:{c.checked}") }
      .set_attr(a) { print("attr:{a.target}:{a.name}:{a.value}") }
      _ { }
    }
  }
  if ops.size == 9 {
    eq_v = ops[2] == UiOp.set_value(SetValueOp(target: "#title", value: "Updated"))
    eq_c = ops[6] == UiOp.set_checked(SetCheckedOp(target: "#done", checked: false))
    print("{eq_v},{eq_c}")
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "9\n",
            "get_value:#title\n",
            "get_value:#absent\n",
            "set_value:#title:Updated\n",
            "get_value:#title\n",
            "get_checked:#done\n",
            "get_checked:#absent\n",
            "set_checked:#done:false\n",
            "get_checked:#done\n",
            "attr:#summary:data-out:Initial||Updated|true|false|false\n",
            "true,true\n",
        )
    );
}

fn ui_form_input_keyboard_and_focus_helpers_emit_strict_csp_attributes() {
    let source = r##"use std.console (Console, print)
use std.html (button, div, form, render, text)
use std.ui

struct FieldArg {
  field: str
}

fn main() <Console, Alloc> {
  p_submit = render() {
    form(id: "new-item") {
      ui.on_submit("create_item")
      button { text("Save") }
    }
  }
  p_submit_with = render() {
    form {
      ui.on_submit_with("create_item", FieldArg(field: "title"))
    }
  }
  p_decl_form = render() {
    form {
      ui.post("/items", swap: "morph", target: "#list", on: "submit")
    }
  }
  p_decl_get_form = render() {
    form {
      ui.get("/search", swap: "outer_morph", target: "#results", on: "submit")
    }
  }
  p_input = render() {
    div {
      ui.on_input("filter", debounce_ms: 250)
      ui.on_change("commit_filter")
      ui.on_focus("open_tips")
      ui.on_blur("close_tips")
    }
  }
  p_input_with = render() {
    div {
      ui.on_input_with("filter", FieldArg(field: "q"), debounce_ms: 150)
    }
  }
  p_keydown = render() {
    div {
      ui.on_keydown("palette_nav", prevent_keys: "Meta+k,Control+k,Escape")
    }
  }
  p_keydown_all = render() {
    div {
      ui.on_keydown_with("shortcut", FieldArg(field: "cmd"), prevent_default: true)
    }
  }
  print("{p_submit}")
  print("{p_submit_with}")
  print("{p_decl_form}")
  print("{p_decl_get_form}")
  print("{p_input}")
  print("{p_input_with}")
  print("{p_keydown}")
  print("{p_keydown_all}")
}
"##;
    let out = run_stdout(source);
    assert!(
        !out.contains("onsubmit=")
            && !out.contains("oninput=")
            && !out.contains("onkeydown=")
            && !out.contains("<script"),
        "must emit strict-CSP data attributes only, got:\n{out}"
    );
    assert_eq!(
        out,
        concat!(
            "<form id=\"new-item\" data-smith-submit=\"create_item\"><button>Save</button></form>\n",
            "<form data-smith-submit=\"create_item\" data-smith-arg=\"{&quot;field&quot;:&quot;title&quot;}\"></form>\n",
            "<form data-on-submit=\"post:/items\" data-swap=\"morph\" data-target=\"#list\"></form>\n",
            "<form data-on-submit=\"get:/search\" data-swap=\"outer_morph\" data-target=\"#results\"></form>\n",
            "<div data-smith-input=\"filter\" data-smith-debounce=\"250\" data-smith-change=\"commit_filter\" data-smith-focus=\"open_tips\" data-smith-blur=\"close_tips\"></div>\n",
            "<div data-smith-input=\"filter\" data-smith-arg=\"{&quot;field&quot;:&quot;q&quot;}\" data-smith-debounce=\"150\"></div>\n",
            "<div data-smith-keydown=\"palette_nav\" data-smith-prevent-keys=\"Meta+k,Control+k,Escape\"></div>\n",
            "<div data-smith-keydown=\"shortcut\" data-smith-arg=\"{&quot;field&quot;:&quot;cmd&quot;}\" data-smith-prevent-default=\"true\"></div>\n",
        )
    );
}

fn ui_dispatch_event_decodes_submit_input_and_key_events() {
    let source = r##"use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (encode)
use std.ui (FormField, InputEvent, KeyEvent, SubmitEvent, Ui, capture, dispatch_event, form_field, set_checked, set_value, swap)

fn on_event(id: str, payload: str) -> Result[(), ReadError] <Ui, Alloc> {
  match id {
    "save_form" {
      dispatch_event(payload) { ev: SubmitEvent ->
        title = match form_field(ev, "title") {
          .some(v) { v }
          .none { "" }
        }
        set_value("#title", "")
        swap("#list", .morph, "<li id=\"new\">{title}:{ev.query}</li>")
      }
    }
    "toggle_done" {
      dispatch_event(payload) { ev: InputEvent ->
        set_checked("#done", ev.checked)
        swap("#status", .inner, "<span>{ev.name}={ev.value}:{ev.checked}</span>")
      }
    }
    "shortcut" {
      dispatch_event(payload) { ev: KeyEvent ->
        if (ev.meta or ev.ctrl) and ev.key == "k" and not ev.repeat {
          swap("#palette", .outer_morph, "<dialog id=\"palette\" open>Find</dialog>")
        }
      }
    }
    _ { .ok(()) }
  }
}

fn main() <Console, Alloc> {
  submit_wire = encode(SubmitEvent(
    fields: [FormField(name: "title", value: "Milk"), FormField(name: "qty", value: "2")],
    query: "title=Milk&qty=2",
  ))
  input_wire = encode(InputEvent(value: "on", checked: true, name: "done"))
  key_wire = encode(KeyEvent(key: "k", meta: true, ctrl: false, shift: false, alt: false, repeat: false))
  ops = capture {
    _ = on_event("save_form", submit_wire)
    _ = on_event("toggle_done", input_wire)
    _ = on_event("shortcut", key_wire)
  }
  print("{ops.size}")
  loop op in ops {
    match op {
      .set_value(v) { print("set_value:{v.target}:{v.value}") }
      .set_checked(c) { print("set_checked:{c.target}:{c.checked}") }
      .swap(s) { print("swap:{s.target}:{s.mode}:{s.html}") }
      _ { }
    }
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "5\n",
            "set_value:#title:\n",
            "swap:#list:.morph:<li id=\"new\">Milk:title=Milk&qty=2</li>\n",
            "set_checked:#done:true\n",
            "swap:#status:.inner:<span>done=on:true</span>\n",
            "swap:#palette:.outer_morph:<dialog id=\"palette\" open>Find</dialog>\n",
        )
    );
}

fn ui_runtime_js_handles_events_and_preserves_morph_state_in_node() {
    let source = r##"use std.console (Console, print)
use std.ui (runtime_js)

fn main() <Console> {
  print("{runtime_js()}")
}
"##;
    let js = run_stdout(source);
    assert!(js.contains("SmithUi"), "runtime_js must expose SmithUi");
    assert!(
        !js.contains("<script"),
        "runtime_js must be plain strict-CSP JS"
    );

    if !node() {
        return;
    }

    let dir = folder("std_ui_runtime_js");
    let runtime_path = dir.join("smith_ui.js");
    std::fs::write(&runtime_path, &js).unwrap();

    let script = r##"
const fs = require("fs");
const assert = require("assert");

// Minimal DOM implementation supporting attributes, id lookup, template parsing,
// focus + selectionStart/End, scrollTop/scrollLeft, <details>/<dialog> open,
// form controls, and event bubbling.
class Node {
  constructor(nodeType, doc) {
    this.nodeType = nodeType;
    this.ownerDocument = doc;
    this.parentNode = null;
    this.childNodes = [];
  }
  get isConnected() {
    let cur = this;
    while (cur) {
      if (cur === this.ownerDocument.root) return true;
      cur = cur.parentNode;
    }
    return false;
  }
  appendChild(child) {
    return this.insertBefore(child, null);
  }
  insertBefore(child, ref) {
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    if (ref) {
      const i = this.childNodes.indexOf(ref);
      if (i >= 0) {
        this.childNodes.splice(i, 0, child);
        return child;
      }
    }
    this.childNodes.push(child);
    return child;
  }
  removeChild(child) {
    const i = this.childNodes.indexOf(child);
    if (i >= 0) this.childNodes.splice(i, 1);
    child.parentNode = null;
    return child;
  }
}

class TextNode extends Node {
  constructor(text, doc) {
    super(3, doc);
    this.nodeValue = text;
  }
  cloneNode() { return new TextNode(this.nodeValue, this.ownerDocument); }
}

class Element extends Node {
  constructor(tag, doc) {
    super(1, doc);
    this.tagName = tag.toUpperCase();
    this._attrs = new Map();
    this._listeners = new Map();
    this.scrollTop = 0;
    this.scrollLeft = 0;
    this.selectionStart = 0;
    this.selectionEnd = 0;
    this.selectionDirection = "none";
    this._value = "";
    this._checked = false;
    this._open = false;
  }
  get id() { return this._attrs.get("id") || ""; }
  get name() { return this._attrs.get("name") || ""; }
  get type() { return this._attrs.get("type") || ""; }
  get disabled() { return this._attrs.has("disabled"); }
  get value() { return this._value; }
  set value(v) { this._value = String(v); }
  get checked() { return this._checked; }
  set checked(v) { this._checked = Boolean(v); }
  get open() { return this._open; }
  set open(v) {
    this._open = Boolean(v);
    if (this._open) this._attrs.set("open", "");
    else this._attrs.delete("open");
  }
  get attributes() {
    return Array.from(this._attrs.entries()).map(([name, value]) => ({ name, value }));
  }
  getAttribute(name) { return this._attrs.has(name) ? this._attrs.get(name) : null; }
  hasAttribute(name) { return this._attrs.has(name); }
  setAttribute(name, value) {
    this._attrs.set(name, String(value));
    if (name === "value") this._value = String(value);
    if (name === "checked") this._checked = true;
    if (name === "open") this._open = true;
  }
  removeAttribute(name) {
    this._attrs.delete(name);
    if (name === "open") this._open = false;
  }
  get textContent() {
    return this.childNodes.map(c => c.nodeType === 3 ? c.nodeValue : c.textContent).join("");
  }
  set textContent(v) {
    this.childNodes = [];
    if (v) this.appendChild(new TextNode(String(v), this.ownerDocument));
  }
  set innerHTML(html) {
    this.childNodes = [];
    const parsed = parseHtml(String(html), this.ownerDocument);
    for (const n of parsed) this.appendChild(n);
  }
  get content() { return this; }
  focus() { this.ownerDocument.activeElement = this; }
  setSelectionRange(s, e, dir) {
    this.selectionStart = s;
    this.selectionEnd = e;
    this.selectionDirection = dir || "none";
  }
  cloneNode(deep) {
    const c = new Element(this.tagName, this.ownerDocument);
    for (const [k, v] of this._attrs.entries()) c.setAttribute(k, v);
    c._value = this._value;
    c._checked = this._checked;
    c._open = this._open;
    if (deep) {
      for (const k of this.childNodes) c.appendChild(k.cloneNode(true));
    }
    return c;
  }
  addEventListener(type, fn) {
    if (!this._listeners.has(type)) this._listeners.set(type, []);
    this._listeners.get(type).push(fn);
  }
  dispatchEvent(ev) {
    ev.target = ev.target || this;
    ev.defaultPrevented = false;
    ev.preventDefault = () => { ev.defaultPrevented = true; };
    let cur = this;
    while (cur) {
      const fns = cur._listeners ? cur._listeners.get(ev.type) : null;
      if (fns) for (const fn of fns) fn(ev);
      cur = cur.parentNode;
    }
    return !ev.defaultPrevented;
  }
  querySelector(sel) {
    const all = this.querySelectorAll(sel);
    return all[0] || null;
  }
  querySelectorAll(sel) {
    const out = [];
    const parts = sel.split(",").map(s => s.trim());
    const matchOne = (el, s) => {
      if (s.startsWith("#")) return el.id === s.slice(1);
      if (s.startsWith("[") && s.endsWith("]")) return el.hasAttribute(s.slice(1, -1));
      return el.tagName === s.toUpperCase();
    };
    const walk = (n) => {
      for (const c of n.childNodes) {
        if (c.nodeType === 1) {
          if (parts.some(p => matchOne(c, p))) out.push(c);
          walk(c);
        }
      }
    };
    walk(this);
    return out;
  }
}

const VOID_TAGS = new Set(["INPUT", "BR", "HR", "IMG", "META", "LINK"]);
function parseHtml(html, doc) {
  const stack = [{ childNodes: [], appendChild(n) { n.parentNode = null; this.childNodes.push(n); } }];
  let i = 0;
  while (i < html.length) {
    if (html[i] === "<") {
      if (html.startsWith("</", i)) {
        const end = html.indexOf(">", i);
        if (stack.length > 1) stack.pop();
        i = end + 1;
      } else {
        const end = html.indexOf(">", i);
        const inside = html.slice(i + 1, end).trim();
        const selfClose = inside.endsWith("/");
        const body = selfClose ? inside.slice(0, -1).trim() : inside;
        const m = body.match(/^([a-zA-Z0-9-]+)([\s\S]*)$/);
        const el = new Element(m[1], doc);
        const attrStr = m[2] || "";
        const re = /([a-zA-Z0-9:-]+)(?:="([^"]*)")?/g;
        let am;
        while ((am = re.exec(attrStr)) !== null) {
          el.setAttribute(am[1], am[2] !== undefined ? am[2] : "");
        }
        const top = stack[stack.length - 1];
        if (top.appendChild) top.appendChild(el);
        if (!selfClose && !VOID_TAGS.has(el.tagName)) stack.push(el);
        i = end + 1;
      }
    } else {
      const next = html.indexOf("<", i);
      const text = next < 0 ? html.slice(i) : html.slice(i, next);
      if (text.length > 0) stack[stack.length - 1].appendChild(new TextNode(text, doc));
      i = next < 0 ? html.length : next;
    }
  }
  return stack[0].childNodes;
}

const doc = {
  activeElement: null,
  root: null,
  createElement(tag) { return new Element(tag, doc); },
  querySelector(sel) { return doc.root.querySelector(sel); },
  getElementById(id) { return doc.root.querySelector("#" + id); },
};
const root = new Element("div", doc);
doc.root = root;
globalThis.document = doc;

// Load SmithUi runtime_js
new Function(fs.readFileSync("smith_ui.js", "utf8"))();
const SmithUi = globalThis.SmithUi;

// 1. Test Morph + OuterMorph preservation
root.innerHTML =
  '<div id="app">' +
    '<input id="search" type="text" value="init">' +
    '<div id="scroller"><p>Line 1</p></div>' +
    '<details id="info"><summary>More</summary><p>Old</p></details>' +
    '<dialog id="dlg"><p>Dialog</p></dialog>' +
    '<ul id="items"><li id="a">A</li><li id="b">B</li></ul>' +
  '</div>';

const searchEl = root.querySelector("#search");
searchEl.focus();
searchEl.value = "typed-live";
searchEl.setSelectionRange(3, 7, "forward");

const scrollerEl = root.querySelector("#scroller");
scrollerEl.scrollTop = 120;
scrollerEl.scrollLeft = 15;

const detailsEl = root.querySelector("#info");
detailsEl.open = true;

const dialogEl = root.querySelector("#dlg");
dialogEl.open = true;

const itemB = root.querySelector("#b");

// Inner morph: reorders #b before #a, updates text, omits `open` on details/dialog
SmithUi.applySwap(
  root,
  "#app",
  5,
  '<input id="search" type="text" value="init">' +
  '<div id="scroller"><p>Line 1 updated</p></div>' +
  '<details id="info"><summary>More</summary><p>New</p></details>' +
  '<dialog id="dlg"><p>Dialog updated</p></dialog>' +
  '<ul id="items"><li id="b">B-patched</li><li id="c">C</li><li id="a">A-patched</li></ul>'
);

assert.strictEqual(doc.activeElement, searchEl, "focus preserved");
assert.strictEqual(searchEl.value, "typed-live", "live input value preserved while focused");
assert.strictEqual(searchEl.selectionStart, 3, "selectionStart preserved");
assert.strictEqual(searchEl.selectionEnd, 7, "selectionEnd preserved");
assert.strictEqual(scrollerEl.scrollTop, 120, "scrollTop preserved");
assert.strictEqual(scrollerEl.scrollLeft, 15, "scrollLeft preserved");
assert.strictEqual(detailsEl.open, true, "<details> open preserved");
assert.strictEqual(dialogEl.open, true, "<dialog> open preserved");
const listEl = root.querySelector("#items");
assert.strictEqual(listEl.childNodes[0], itemB, "keyed #b element reused in place");
assert.strictEqual(listEl.childNodes[0].textContent, "B-patched");
assert.strictEqual(listEl.childNodes[1].id, "c");
assert.strictEqual(listEl.childNodes[2].id, "a");

// Outer morph on #dlg preserves exact node identity and open state
SmithUi.applySwap(root, "#dlg", 6, '<dialog id="dlg" data-v="2"><p>Outer morphed</p></dialog>');
assert.strictEqual(root.querySelector("#dlg"), dialogEl, "outer_morph preserves target element identity");
assert.strictEqual(dialogEl.open, true, "outer_morph preserves dialog open state");
assert.strictEqual(dialogEl.getAttribute("data-v"), "2");

// 2. Test delegated events: on_submit, on_input (debounce), on_change, on_keydown, on_focus, on_blur
const events = [];
const scheduled = [];
let nextTimerId = 1;
const fetched = [];
SmithUi.attachRuntime(
  root,
  (action, payload) => events.push([action, payload]),
  {
    setTimeout(fn, ms) {
      const id = nextTimerId++;
      scheduled.push({ id, fn, ms, cleared: false });
      return id;
    },
    clearTimeout(id) {
      const item = scheduled.find(t => t.id === id);
      if (item) item.cleared = true;
    },
    fetch(url, init) {
      fetched.push({ url, init });
      return Promise.resolve({ text: () => Promise.resolve('<li id="fetched">Done</li>') });
    },
  }
);

root.innerHTML =
  '<form id="f1" data-smith-submit="save_form">' +
    '<input id="t1" name="title" value="Milk">' +
    '<input id="c1" type="checkbox" name="urgent" value="yes" checked>' +
  '</form>' +
  '<form id="f2" data-on-submit="post:/items" data-swap="morph" data-target="#out">' +
    '<input name="item" value="Bread">' +
  '</form>' +
  '<ul id="out"><li id="old">Old</li></ul>' +
  '<input id="q" name="q" data-smith-input="search" data-smith-debounce="200" data-smith-focus="f_in" data-smith-blur="f_out">' +
  '<input id="cb" type="checkbox" name="agree" data-smith-change="toggle_agree">' +
  '<div id="keys" data-smith-keydown="nav" data-smith-prevent-keys="Meta+k,Escape"></div>';

// Submit on f1
const submitEv = { type: "submit" };
root.querySelector("#f1").dispatchEvent(submitEv);
assert.strictEqual(submitEv.defaultPrevented, true, "on_submit must call preventDefault()");
assert.strictEqual(events[0][0], "save_form");
const subPayload = JSON.parse(events[0][1]);
assert.deepStrictEqual(subPayload.fields, [{ name: "title", value: "Milk" }, { name: "urgent", value: "yes" }]);
assert.strictEqual(subPayload.query, "title=Milk&urgent=yes");

// Debounced input on #q
const qEl = root.querySelector("#q");
qEl.value = "a";
qEl.dispatchEvent({ type: "input" });
qEl.value = "ab";
qEl.dispatchEvent({ type: "input" });
assert.strictEqual(scheduled.length, 2);
assert.strictEqual(scheduled[0].cleared, true, "first debounce timer cancelled");
assert.strictEqual(scheduled[1].ms, 200);
scheduled[1].fn();
assert.strictEqual(events[1][0], "search");
assert.strictEqual(JSON.parse(events[1][1]).value, "ab");

// Change on #cb
const cbEl = root.querySelector("#cb");
cbEl.checked = true;
cbEl.dispatchEvent({ type: "change" });
assert.strictEqual(events[2][0], "toggle_agree");
assert.strictEqual(JSON.parse(events[2][1]).checked, true);

// Keydown: Meta+k prevented, plain 'a' not prevented
const keysEl = root.querySelector("#keys");
const cmdK = { type: "keydown", key: "k", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false, repeat: false };
keysEl.dispatchEvent(cmdK);
assert.strictEqual(cmdK.defaultPrevented, true, "Meta+k must call preventDefault()");
assert.strictEqual(events[3][0], "nav");
assert.deepStrictEqual(JSON.parse(events[3][1]), { key: "k", meta: true, ctrl: false, shift: false, alt: false, repeat: false });

const plainA = { type: "keydown", key: "a", metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, repeat: false };
keysEl.dispatchEvent(plainA);
assert.strictEqual(plainA.defaultPrevented, false, "plain 'a' must not call preventDefault()");

// Focus / Blur
qEl.dispatchEvent({ type: "focusin" });
qEl.dispatchEvent({ type: "focusout" });
assert.strictEqual(events[5][0], "f_in");
assert.strictEqual(events[6][0], "f_out");

// Declarative form post:/items with morph
const declEv = { type: "submit" };
root.querySelector("#f2").dispatchEvent(declEv);
assert.strictEqual(declEv.defaultPrevented, true, "declarative form submit must call preventDefault()");
assert.strictEqual(fetched.length, 1);
assert.strictEqual(fetched[0].url, "/items");
assert.strictEqual(fetched[0].init.method, "POST");
assert.strictEqual(fetched[0].init.body, "item=Bread");

Promise.resolve().then(() => Promise.resolve()).then(() => {
  assert.strictEqual(root.querySelector("#out").childNodes[0].id, "fetched");
  console.log("ALL_RUNTIME_JS_OK");
});
"##;

    let script_path = dir.join("test_runtime.js");
    std::fs::write(&script_path, script).unwrap();
    let output = crate::clock::output_within(
        Command::new("node").arg(&script_path).current_dir(&dir),
        true,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "node runtime_js test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "ALL_RUNTIME_JS_OK"
    );
}

