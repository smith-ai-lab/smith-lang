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
        "ui_capture_history_focus_scroll_dialog_and_popover_ops",
        ui_capture_history_focus_scroll_dialog_and_popover_ops,
    ),
    (
        "ui_capture_timers_storage_idb_webauthn_clipboard_and_online_ops",
        ui_capture_timers_storage_idb_webauthn_clipboard_and_online_ops,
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
        "ui_popstate_toggle_cancel_and_oob_helpers_emit_strict_csp_attributes",
        ui_popstate_toggle_cancel_and_oob_helpers_emit_strict_csp_attributes,
    ),
    (
        "ui_online_offline_helpers_and_event_dispatch",
        ui_online_offline_helpers_and_event_dispatch,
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
        "ui_dispatch_event_decodes_popstate_and_toggle_events",
        ui_dispatch_event_decodes_popstate_and_toggle_events,
    ),
    (
        "ui_runtime_js_handles_events_and_preserves_morph_state_in_node",
        ui_runtime_js_handles_events_and_preserves_morph_state_in_node,
    ),
    (
        "ui_runtime_js_history_focus_dialog_popover_and_oob_in_node",
        ui_runtime_js_history_focus_dialog_popover_and_oob_in_node,
    ),
    (
        "ui_runtime_js_timers_storage_idb_webauthn_clipboard_and_online_in_node",
        ui_runtime_js_timers_storage_idb_webauthn_clipboard_and_online_in_node,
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
    (
        "ui_dispatch_event_is_effect_polymorphic_and_decode_event_decodes_payloads",
        ui_dispatch_event_is_effect_polymorphic_and_decode_event_decodes_payloads,
    ),
    (
        "ui_runtime_js_link_click_dispose_submit_arg_and_component_mount_in_node",
        ui_runtime_js_link_click_dispose_submit_arg_and_component_mount_in_node,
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
      .push_url(u) { print("push_url:{u}") }
      .replace_url(u) { print("replace_url:{u}") }
      .location { print("location") }
      .focus(t) { print("focus:{t}") }
      .blur(t) { print("blur:{t}") }
      .scroll_into_view(t) { print("scroll:{t}") }
      .show_modal(t) { print("show_modal:{t}") }
      .close_dialog(t) { print("close_dialog:{t}") }
      .show_popover(t) { print("show_popover:{t}") }
      .hide_popover(t) { print("hide_popover:{t}") }
      .toggle_popover(t) { print("toggle_popover:{t}") }
      _ { }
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

fn ui_capture_history_focus_scroll_dialog_and_popover_ops() {
    let source = r##"use std.console (Console, print)
use std.ui (Ui, UiOp, blur, capture, close_dialog, focus, hide_popover, location, push_url, replace_url, scroll_into_view, set_attr, show_modal, show_popover, toggle_popover)

fn drive_shell() <Ui, Alloc> {
  loc0 = location()
  push_url("/tasks?filter=open")
  loc1 = location()
  replace_url("/tasks?filter=all")
  loc2 = location()
  focus("#search")
  blur("#search")
  scroll_into_view("#msg-42")
  show_modal("#palette")
  close_dialog("#palette")
  show_popover("#menu")
  hide_popover("#menu")
  toggle_popover("#menu")
  set_attr("#route", "data-loc", "{loc0}|{loc1}|{loc2}")
}

fn main() <Console, Alloc> {
  ops = capture(location: "/inbox") {
    drive_shell()
  }
  print("{ops.size}")
  loop op in ops {
    match op {
      .location { print("location") }
      .push_url(u) { print("push_url:{u}") }
      .replace_url(u) { print("replace_url:{u}") }
      .focus(t) { print("focus:{t}") }
      .blur(t) { print("blur:{t}") }
      .scroll_into_view(t) { print("scroll:{t}") }
      .show_modal(t) { print("show_modal:{t}") }
      .close_dialog(t) { print("close_dialog:{t}") }
      .show_popover(t) { print("show_popover:{t}") }
      .hide_popover(t) { print("hide_popover:{t}") }
      .toggle_popover(t) { print("toggle_popover:{t}") }
      .set_attr(a) { print("attr:{a.target}:{a.name}:{a.value}") }
      _ { }
    }
  }
  if ops.size == 14 {
    eq0 = ops[0] == UiOp.location
    eq1 = ops[1] == UiOp.push_url("/tasks?filter=open")
    eq3 = ops[3] == UiOp.replace_url("/tasks?filter=all")
    eq5 = ops[5] == UiOp.focus("#search")
    eq8 = ops[8] == UiOp.show_modal("#palette")
    eq12 = ops[12] == UiOp.toggle_popover("#menu")
    print("{eq0},{eq1},{eq3},{eq5},{eq8},{eq12}")
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "14\n",
            "location\n",
            "push_url:/tasks?filter=open\n",
            "location\n",
            "replace_url:/tasks?filter=all\n",
            "location\n",
            "focus:#search\n",
            "blur:#search\n",
            "scroll:#msg-42\n",
            "show_modal:#palette\n",
            "close_dialog:#palette\n",
            "show_popover:#menu\n",
            "hide_popover:#menu\n",
            "toggle_popover:#menu\n",
            "attr:#route:data-loc:/inbox|/tasks?filter=open|/tasks?filter=all\n",
            "true,true,true,true,true,true\n",
        )
    );
}

fn ui_popstate_toggle_cancel_and_oob_helpers_emit_strict_csp_attributes() {
    let source = r##"use std.console (Console, print)
use std.html (div, li, render, span, text)
use std.ui

struct ScopeArg {
  panel: str
}

fn main() <Console, Alloc> {
  p_pop = render() {
    div(id: "shell") {
      ui.on_popstate("route_change")
    }
  }
  p_pop_with = render() {
    div {
      ui.on_popstate_with("route_change", ScopeArg(panel: "main"))
    }
  }
  p_toggle = render() {
    div(id: "menu") {
      ui.on_toggle("menu_toggle")
      ui.on_cancel("dialog_cancel")
    }
  }
  p_toggle_with = render() {
    div {
      ui.on_toggle_with("menu_toggle", ScopeArg(panel: "menu"))
    }
  }
  p_cancel_with = render() {
    div {
      ui.on_cancel_with("dialog_cancel", ScopeArg(panel: "dlg"))
    }
  }
  p_oob = render() {
    span(id: "badge") {
      ui.oob()
      text("5")
    }
    span(id: "count") {
      ui.oob(mode: .inner)
      text("12")
    }
    li {
      ui.oob("#log", mode: .before_end)
      text("Saved")
    }
  }
  print("{p_pop}")
  print("{p_pop_with}")
  print("{p_toggle}")
  print("{p_toggle_with}")
  print("{p_cancel_with}")
  print("{p_oob}")
}
"##;
    let out = run_stdout(source);
    assert!(
        !out.contains("onpopstate=")
            && !out.contains("ontoggle=")
            && !out.contains("oncancel=")
            && !out.contains("<script"),
        "must emit strict-CSP data attributes only, got:\n{out}"
    );
    assert_eq!(
        out,
        concat!(
            "<div id=\"shell\" data-smith-popstate=\"route_change\"></div>\n",
            "<div data-smith-popstate=\"route_change\" data-smith-arg=\"{&quot;panel&quot;:&quot;main&quot;}\"></div>\n",
            "<div id=\"menu\" data-smith-toggle=\"menu_toggle\" data-smith-cancel=\"dialog_cancel\"></div>\n",
            "<div data-smith-toggle=\"menu_toggle\" data-smith-arg=\"{&quot;panel&quot;:&quot;menu&quot;}\"></div>\n",
            "<div data-smith-cancel=\"dialog_cancel\" data-smith-arg=\"{&quot;panel&quot;:&quot;dlg&quot;}\"></div>\n",
            "<span id=\"badge\" data-smith-oob=\"outer_morph\">5</span>",
            "<span id=\"count\" data-smith-oob=\"inner\">12</span>",
            "<li data-smith-oob=\"before_end:#log\">Saved</li>\n",
        )
    );
}

fn ui_dispatch_event_decodes_popstate_and_toggle_events() {
    let source = r##"use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (encode)
use std.ui (PopstateEvent, ToggleEvent, Ui, capture, dispatch_event, focus, swap)

fn on_event(id: str, payload: str) -> Result[(), ReadError] <Ui, Alloc> {
  match id {
    "route" {
      dispatch_event(payload) { ev: PopstateEvent ->
        swap("#view", .inner, "<p>{ev.url}</p>")
      }
    }
    "menu_toggle" {
      dispatch_event(payload) { ev: ToggleEvent ->
        swap("#state", .inner, "<span>{ev.old_state}->{ev.new_state}:{ev.open}</span>")
        if ev.open {
          focus("#menu-first")
        }
      }
    }
    _ { .ok(()) }
  }
}

fn main() <Console, Alloc> {
  pop_wire = encode(PopstateEvent(url: "/tasks?filter=open"))
  tog_wire = encode(ToggleEvent(new_state: "open", old_state: "closed", open: true))
  ops = capture {
    _ = on_event("route", pop_wire)
    _ = on_event("menu_toggle", tog_wire)
  }
  print("{ops.size}")
  loop op in ops {
    match op {
      .swap(s) { print("swap:{s.target}:{s.html}") }
      .focus(t) { print("focus:{t}") }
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
            "swap:#view:<p>/tasks?filter=open</p>\n",
            "swap:#state:<span>closed->open:true</span>\n",
            "focus:#menu-first\n",
        )
    );
}

fn ui_runtime_js_history_focus_dialog_popover_and_oob_in_node() {
    let source = r##"use std.console (Console, print)
use std.ui (runtime_js)

fn main() <Console> {
  print("{runtime_js()}")
}
"##;
    let js = run_stdout(source);
    if !node() {
        return;
    }

    let dir = folder("std_ui_runtime_js_shell");
    let runtime_path = dir.join("smith_ui.js");
    std::fs::write(&runtime_path, &js).unwrap();

    let script = r##"
const fs = require("fs");
const assert = require("assert");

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
  appendChild(child) { return this.insertBefore(child, null); }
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
    this._open = false;
    this.popoverOpen = false;
    this.scrolledWith = null;
    this.blurredCount = 0;
  }
  get id() { return this._attrs.get("id") || ""; }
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
  blur() {
    this.blurredCount++;
    if (this.ownerDocument.activeElement === this) this.ownerDocument.activeElement = null;
  }
  scrollIntoView(opts) { this.scrolledWith = opts; }
  showModal() { this.open = true; }
  close() { this.open = false; }
  showPopover() { this.popoverOpen = true; }
  hidePopover() { this.popoverOpen = false; }
  togglePopover() { this.popoverOpen = !this.popoverOpen; }
  cloneNode(deep) {
    const c = new Element(this.tagName, this.ownerDocument);
    for (const [k, v] of this._attrs.entries()) c.setAttribute(k, v);
    c._open = this._open;
    c.popoverOpen = this.popoverOpen;
    if (deep) for (const k of this.childNodes) c.appendChild(k.cloneNode(true));
    return c;
  }
  addEventListener(type, fn, capture) {
    if (!this._listeners.has(type)) this._listeners.set(type, []);
    this._listeners.get(type).push({ fn, capture: Boolean(capture) });
  }
  dispatchEvent(ev) {
    ev.target = ev.target || this;
    const bubbles = ev.bubbles !== false;
    const path = [];
    let cur = this;
    while (cur) { path.push(cur); cur = cur.parentNode; }
    // Capture phase (root -> target)
    for (let i = path.length - 1; i >= 0; i--) {
      const fns = path[i]._listeners ? path[i]._listeners.get(ev.type) : null;
      if (fns) for (const entry of fns) { if (entry.capture) entry.fn(ev); }
    }
    // Bubble phase (target -> root if bubbles, else target only)
    for (let i = 0; i < path.length; i++) {
      if (i > 0 && !bubbles) break;
      const fns = path[i]._listeners ? path[i]._listeners.get(ev.type) : null;
      if (fns) for (const entry of fns) { if (!entry.capture) entry.fn(ev); }
    }
    return true;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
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

// Fake window with history + location + popstate listeners
const winListeners = new Map();
const historyLog = [];
const fakeWin = {
  location: { pathname: "/inbox", search: "" },
  history: {
    pushState(_s, _t, url) {
      historyLog.push(["push", url]);
      const q = url.indexOf("?");
      fakeWin.location.pathname = q >= 0 ? url.slice(0, q) : url;
      fakeWin.location.search = q >= 0 ? url.slice(q) : "";
    },
    replaceState(_s, _t, url) {
      historyLog.push(["replace", url]);
      const q = url.indexOf("?");
      fakeWin.location.pathname = q >= 0 ? url.slice(0, q) : url;
      fakeWin.location.search = q >= 0 ? url.slice(q) : "";
    },
  },
  addEventListener(type, fn) {
    if (!winListeners.has(type)) winListeners.set(type, []);
    winListeners.get(type).push(fn);
  },
  firePopstate(pathname, search) {
    fakeWin.location.pathname = pathname;
    fakeWin.location.search = search || "";
    const fns = winListeners.get("popstate") || [];
    for (const fn of fns) fn({ type: "popstate" });
  },
};

new Function(fs.readFileSync("smith_ui.js", "utf8"))();
const SmithUi = globalThis.SmithUi;

// 1. Test popstate, non-bubbling toggle, and non-bubbling cancel in attachRuntime
const events = [];
SmithUi.attachRuntime(root, (a, p) => events.push([a, p]), { window: fakeWin });

root.innerHTML =
  '<div id="shell" data-smith-popstate="on_route">' +
    '<input id="q" type="text">' +
    '<div id="msg">Hello</div>' +
    '<dialog id="dlg" data-smith-cancel="on_cancel"><p>Modal</p></dialog>' +
    '<div id="menu" popover="" data-smith-toggle="on_menu_toggle">Menu</div>' +
    '<ul id="list"><li id="a">Old</li></ul>' +
    '<span id="count">0</span>' +
    '<span id="badge" data-k="1">0</span>' +
    '<ul id="log"><li>Init</li></ul>' +
    '<div id="banner">Notice</div>' +
  '</div>';

fakeWin.firePopstate("/tasks", "?filter=open");
assert.strictEqual(events[0][0], "on_route");
assert.deepStrictEqual(JSON.parse(events[0][1]), { url: "/tasks?filter=open" });

// Non-bubbling toggle event (bubbles: false) MUST still be caught via capture phase!
root.querySelector("#menu").dispatchEvent({ type: "toggle", bubbles: false, newState: "open", oldState: "closed" });
assert.strictEqual(events[1][0], "on_menu_toggle");
assert.deepStrictEqual(JSON.parse(events[1][1]), { new_state: "open", old_state: "closed", open: true });

// Non-bubbling cancel event (bubbles: false) MUST still be caught via capture phase!
root.querySelector("#dlg").dispatchEvent({ type: "cancel", bubbles: false });
assert.strictEqual(events[2][0], "on_cancel");

// 2. Test createUiImports for history, focus, blur, scroll, dialog, popover
const mem = new WebAssembly.Memory({ initial: 1 });
let bump = 1024;
const fakeExports = {
  memory: mem,
  cabi_realloc(_oldP, _oldL, _align, newL) {
    const p = bump;
    bump += (newL + 7) & ~7;
    return p;
  },
};
const enc = new TextEncoder();
const dec = new TextDecoder();
function allocStr(s) {
  const b = enc.encode(s);
  const p = fakeExports.cabi_realloc(0, 0, 1, b.length);
  new Uint8Array(mem.buffer, p, b.length).set(b);
  return [p, b.length];
}
const ui = SmithUi.createUiImports(root, () => fakeExports, { window: fakeWin });

ui["push-url"](...allocStr("/projects?tab=active"));
ui["replace-url"](...allocStr("/projects?tab=done"));
assert.deepStrictEqual(historyLog, [
  ["push", "/projects?tab=active"],
  ["replace", "/projects?tab=done"],
]);
const retLoc = 64;
ui.location(retLoc);
const dv = new DataView(mem.buffer);
const locStr = dec.decode(new Uint8Array(mem.buffer, dv.getUint32(retLoc, true), dv.getUint32(retLoc + 4, true)));
assert.strictEqual(locStr, "/projects?tab=done");

const qEl = root.querySelector("#q");
ui.focus(...allocStr("#q"));
assert.strictEqual(doc.activeElement, qEl);
ui.blur(...allocStr("#q"));
assert.strictEqual(doc.activeElement, null);
assert.strictEqual(qEl.blurredCount, 1);

const msgEl = root.querySelector("#msg");
ui["scroll-into-view"](...allocStr("#msg"));
assert.deepStrictEqual(msgEl.scrolledWith, { block: "nearest" });

const dlgEl = root.querySelector("#dlg");
ui["show-modal"](...allocStr("#dlg"));
assert.strictEqual(dlgEl.open, true);
ui["close-dialog"](...allocStr("#dlg"));
assert.strictEqual(dlgEl.open, false);

const menuEl = root.querySelector("#menu");
ui["show-popover"](...allocStr("#menu"));
assert.strictEqual(menuEl.popoverOpen, true);
ui["hide-popover"](...allocStr("#menu"));
assert.strictEqual(menuEl.popoverOpen, false);
ui["toggle-popover"](...allocStr("#menu"));
assert.strictEqual(menuEl.popoverOpen, true);

// Calling on missing selectors must be safe no-ops
ui.focus(...allocStr("#missing"));
ui.blur(...allocStr("#missing"));
ui["scroll-into-view"](...allocStr("#missing"));
ui["show-modal"](...allocStr("#missing"));
ui["close-dialog"](...allocStr("#missing"));
ui["show-popover"](...allocStr("#missing"));
ui["hide-popover"](...allocStr("#missing"));
ui["toggle-popover"](...allocStr("#missing"));

// 3. Test OOB multi-target fragment updates via applySwap
const badgeEl = root.querySelector("#badge");
SmithUi.applySwap(
  root,
  "#list",
  "morph",
  '<li id="b">Primary</li>' +
  '<span id="count" data-smith-oob="inner:#count">42</span>' +
  '<span id="badge" data-k="2" data-smith-oob="outer_morph">9</span>' +
  '<li data-smith-oob="before_end:#log">Appended</li>' +
  '<div data-smith-oob="delete:#banner"></div>'
);

const listEl = root.querySelector("#list");
assert.strictEqual(listEl.childNodes.length, 1, "OOB elements must NOT duplicate into primary target");
assert.strictEqual(listEl.childNodes[0].id, "b");
assert.strictEqual(listEl.childNodes[0].textContent, "Primary");

assert.strictEqual(root.querySelector("#count").textContent, "42");
assert.strictEqual(root.querySelector("#badge"), badgeEl, "outer_morph OOB preserves element identity");
assert.strictEqual(badgeEl.textContent, "9");
assert.strictEqual(badgeEl.getAttribute("data-k"), "2");
assert.strictEqual(badgeEl.hasAttribute("data-smith-oob"), false, "data-smith-oob stripped");

const logEl = root.querySelector("#log");
assert.strictEqual(logEl.childNodes.length, 2);
assert.strictEqual(logEl.childNodes[1].textContent, "Appended");
assert.strictEqual(logEl.childNodes[1].hasAttribute("data-smith-oob"), false);

assert.strictEqual(root.querySelector("#banner"), null, "delete OOB removes target");

// 4. Test URL validation in push-url / replace-url (mock without origin + real origin)
const beforeBadLen = historyLog.length;
for (const bad of [
  "",
  "   ",
  "javascript:alert(1)",
  "JAVASCRIPT:alert(1)",
  "data:text/html,<h1>x</h1>",
  "vbscript:msgbox(1)",
  "//evil.com/path",
  "\\\\evil.com/path",
  "/bad\nheader",
  "https://evil.com/phish",
]) {
  ui["push-url"](...allocStr(bad));
  ui["replace-url"](...allocStr(bad));
}
assert.strictEqual(historyLog.length, beforeBadLen, "unsafe URLs must be ignored");

// With origin/href present: same-origin allowed, cross-origin and schemes rejected
const originLog = [];
const originWin = {
  location: { origin: "https://app.example", href: "https://app.example/inbox", pathname: "/inbox", search: "" },
  history: {
    pushState(_s, _t, u) { originLog.push(["push", u]); },
    replaceState(_s, _t, u) { originLog.push(["replace", u]); },
  },
};
const originUi = SmithUi.createUiImports(root, () => fakeExports, { window: originWin });
originUi["push-url"](...allocStr("https://app.example/tasks?a=1"));
originUi["replace-url"](...allocStr("/tasks?a=2"));
originUi["push-url"](...allocStr("https://evil.com/steal"));
originUi["push-url"](...allocStr("javascript:alert(1)"));
originUi["push-url"](...allocStr("data:text/plain,hi"));
originUi["push-url"](...allocStr("//evil.com/path"));
assert.deepStrictEqual(originLog, [
  ["push", "https://app.example/tasks?a=1"],
  ["replace", "/tasks?a=2"],
]);

// Throwing pushState / replaceState must not throw into Wasm
const throwingWin = {
  location: { pathname: "/", search: "" },
  history: {
    pushState() { throw new Error("SecurityError"); },
    replaceState() { throw new Error("SecurityError"); },
  },
};
const throwingUi = SmithUi.createUiImports(root, () => fakeExports, { window: throwingWin });
throwingUi["push-url"](...allocStr("/safe"));
throwingUi["replace-url"](...allocStr("/safe"));

// 5. Test safe CSS selector handling, OOB target scoping, sensitive tags, and parseOobSpec
// Make querySelector throw SyntaxError on invalid selectors like "[bad" or "#123"
const origQs = Element.prototype.querySelector;
Element.prototype.querySelector = function(sel) {
  if (sel.startsWith("[") && !sel.endsWith("]")) throw new SyntaxError("invalid selector");
  if (/^#\d/.test(sel)) throw new SyntaxError("invalid id selector");
  return origQs.call(this, sel);
};
const numericEl = new Element("span", doc);
numericEl.setAttribute("id", "123");
numericEl.textContent = "orig-123";
root.appendChild(numericEl);

// Outside-root element and sensitive tags (<head>, <script>)
const outsideEl = new Element("div", doc);
outsideEl.setAttribute("id", "outside");
outsideEl.textContent = "safe-outside";
const headEl = new Element("head", doc);
headEl.setAttribute("id", "head-el");
headEl.textContent = "orig-head";
const scriptEl = new Element("script", doc);
scriptEl.setAttribute("id", "script-el");
scriptEl.textContent = "orig-script";
root.appendChild(scriptEl);
const origDocQs = doc.querySelector;
const origDocById = doc.getElementById;
doc.querySelector = (sel) => {
  if (sel === "#outside") return outsideEl;
  if (sel === "head" || sel === "#head-el") return headEl;
  return origDocQs(sel);
};
doc.getElementById = (id) => {
  if (id === "123") return numericEl;
  if (id === "outside") return outsideEl;
  if (id === "head-el") return headEl;
  if (id === "script-el") return scriptEl;
  return origDocById(id);
};

// Malformed OOB selector must not throw; #123 falls back to getElementById within root;
// #outside, head, and script must NOT be mutated by OOB swaps
SmithUi.applySwap(
  root,
  "#list",
  "inner",
  '<li>Safe</li>' +
  '<span data-smith-oob="inner:[bad">Nope</span>' +
  '<span id="123" data-smith-oob="inner:#123">patched-123</span>' +
  '<div data-smith-oob="inner:#outside">Hacked</div>' +
  '<head data-smith-oob="inner:head">HackedHead</head>' +
  '<div data-smith-oob="inner:#head-el">HackedHeadId</div>' +
  '<script data-smith-oob="inner:#script-el">alert(1)</script>'
);
assert.strictEqual(numericEl.textContent, "patched-123", "#123 falls back to getElementById within root");
assert.strictEqual(outsideEl.textContent, "safe-outside", "OOB must not escape root");
assert.strictEqual(headEl.textContent, "orig-head", "OOB must not mutate <head>");
assert.strictEqual(scriptEl.textContent, "orig-script", "OOB must not mutate <script>");

// parseOobSpec with non-mode colons (e.g. CSS pseudo-classes)
assert.deepStrictEqual(SmithUi.parseOobSpec("li:first-child", {}), { mode: 6, target: "li:first-child" });
assert.deepStrictEqual(SmithUi.parseOobSpec("inner:li:first-child", {}), { mode: 0, target: "li:first-child" });
assert.deepStrictEqual(SmithUi.parseOobSpec(":#badge", {}), { mode: 6, target: "#badge" });

// 6. Test defensive try/catch on <dialog> / popover methods
const brokenOverlay = new Element("dialog", doc);
brokenOverlay.setAttribute("id", "broken-overlay");
brokenOverlay.showModal = () => { throw new Error("InvalidStateError"); };
brokenOverlay.close = () => { throw new Error("InvalidStateError"); };
brokenOverlay.showPopover = () => { throw new Error("InvalidStateError"); };
brokenOverlay.hidePopover = () => { throw new Error("InvalidStateError"); };
brokenOverlay.togglePopover = () => { throw new Error("InvalidStateError"); };
root.appendChild(brokenOverlay);

ui["show-modal"](...allocStr("#broken-overlay"));
ui["close-dialog"](...allocStr("#broken-overlay"));
ui["show-popover"](...allocStr("#broken-overlay"));
ui["hide-popover"](...allocStr("#broken-overlay"));
ui["toggle-popover"](...allocStr("#broken-overlay"));

console.log("ALL_SHELL_RUNTIME_OK");
"##;

    let script_path = dir.join("test_shell_runtime.js");
    std::fs::write(&script_path, script).unwrap();
    let output = crate::clock::output_within(
        Command::new("node").arg(&script_path).current_dir(&dir),
        true,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "node shell runtime_js test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "ALL_SHELL_RUNTIME_OK"
    );
}

fn ui_capture_timers_storage_idb_webauthn_clipboard_and_online_ops() {
    let source = r##"use std.console (Console, print)
use std.ui (
  IdbDeleteOp,
  IdbGetOp,
  IdbListOp,
  IdbSetOp,
  RequestAnimationFrameOp,
  SetTimeoutOp,
  StorageSetOp,
  Ui,
  UiOp,
  WebAuthnOp,
  cancel_animation_frame,
  capture,
  clear_timeout,
  clipboard_write,
  idb_delete,
  idb_get,
  idb_list,
  idb_set,
  is_online,
  request_animation_frame,
  set_attr,
  set_timeout,
  storage_get,
  storage_remove,
  storage_set,
  webauthn_create,
  webauthn_get,
)

fn run_ops() <Ui, Alloc> {
  t1 = set_timeout(300, "dismiss_toast", "\{\"id\":1\}")
  t2 = set_timeout(1000, "reconnect", "")
  clear_timeout(t1)
  f1 = request_animation_frame("animate", "")
  cancel_animation_frame(f1)
  s0 = match storage_get("theme") {
    .some(v) { v }
    .none { "none" }
  }
  s_miss = match storage_get("missing") {
    .some(v) { v }
    .none { "none" }
  }
  storage_set("theme", "dark")
  s1 = match storage_get("theme") {
    .some(v) { v }
    .none { "none" }
  }
  storage_remove("theme")
  s2 = match storage_get("theme") {
    .some(v) { v }
    .none { "none" }
  }
  idb_set("groceries", "k1", "milk", "on_idb")
  idb_get("groceries", "k1", "on_idb")
  idb_list("groceries", "on_idb")
  idb_delete("groceries", "k1", "on_idb")
  webauthn_create("\{\"challenge\":\"abc\"\}", "on_reg")
  webauthn_get("\{\"challenge\":\"def\"\}", "on_auth")
  clipboard_write("https://smith.example/share")
  net = is_online()
  set_attr("#out", "data-res", "{t1},{t2},{f1}|{s0}|{s_miss}|{s1}|{s2}|{net}")
}

fn main() <Console, Alloc> {
  ops = capture(storage: [("theme", "light")], online: false) {
    run_ops()
  }
  print("{ops.size}")
  loop op in ops {
    match op {
      .set_timeout(t) { print("set_timeout:{t.ms}:{t.action}:{t.payload}") }
      .clear_timeout(id) { print("clear_timeout:{id}") }
      .request_animation_frame(f) { print("raf:{f.action}:{f.payload}") }
      .cancel_animation_frame(id) { print("cancel_raf:{id}") }
      .storage_get(k) { print("storage_get:{k}") }
      .storage_set(s) { print("storage_set:{s.key}:{s.value}") }
      .storage_remove(k) { print("storage_remove:{k}") }
      .idb_get(g) { print("idb_get:{g.store}:{g.key}:{g.on_result}") }
      .idb_set(s) { print("idb_set:{s.store}:{s.key}:{s.value}:{s.on_result}") }
      .idb_delete(d) { print("idb_delete:{d.store}:{d.key}:{d.on_result}") }
      .idb_list(l) { print("idb_list:{l.store}:{l.on_result}") }
      .webauthn_create(w) { print("webauthn_create:{w.options_json}:{w.on_result}") }
      .webauthn_get(w) { print("webauthn_get:{w.options_json}:{w.on_result}") }
      .clipboard_write(t) { print("clipboard_write:{t}") }
      .is_online { print("is_online") }
      .set_attr(a) { print("attr:{a.target}:{a.name}:{a.value}") }
      _ { }
    }
  }
  if ops.size == 20 {
    e0 = ops[0] == UiOp.set_timeout(SetTimeoutOp(ms: 300, action: "dismiss_toast", payload: "\{\"id\":1\}"))
    e3 = ops[3] == UiOp.request_animation_frame(RequestAnimationFrameOp(action: "animate", payload: ""))
    e7 = ops[7] == UiOp.storage_set(StorageSetOp(key: "theme", value: "dark"))
    e11 = ops[11] == UiOp.idb_set(IdbSetOp(store: "groceries", key: "k1", value: "milk", on_result: "on_idb"))
    e12 = ops[12] == UiOp.idb_get(IdbGetOp(store: "groceries", key: "k1", on_result: "on_idb"))
    e13 = ops[13] == UiOp.idb_list(IdbListOp(store: "groceries", on_result: "on_idb"))
    e14 = ops[14] == UiOp.idb_delete(IdbDeleteOp(store: "groceries", key: "k1", on_result: "on_idb"))
    e15 = ops[15] == UiOp.webauthn_create(WebAuthnOp(options_json: "\{\"challenge\":\"abc\"\}", on_result: "on_reg"))
    e16 = ops[16] == UiOp.webauthn_get(WebAuthnOp(options_json: "\{\"challenge\":\"def\"\}", on_result: "on_auth"))
    e17 = ops[17] == UiOp.clipboard_write("https://smith.example/share")
    e18 = ops[18] == UiOp.is_online
    print("{e0},{e3},{e7},{e11},{e12},{e13},{e14},{e15},{e16},{e17},{e18}")
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "20\n",
            "set_timeout:300:dismiss_toast:{\"id\":1}\n",
            "set_timeout:1000:reconnect:\n",
            "clear_timeout:1\n",
            "raf:animate:\n",
            "cancel_raf:1\n",
            "storage_get:theme\n",
            "storage_get:missing\n",
            "storage_set:theme:dark\n",
            "storage_get:theme\n",
            "storage_remove:theme\n",
            "storage_get:theme\n",
            "idb_set:groceries:k1:milk:on_idb\n",
            "idb_get:groceries:k1:on_idb\n",
            "idb_list:groceries:on_idb\n",
            "idb_delete:groceries:k1:on_idb\n",
            "webauthn_create:{\"challenge\":\"abc\"}:on_reg\n",
            "webauthn_get:{\"challenge\":\"def\"}:on_auth\n",
            "clipboard_write:https://smith.example/share\n",
            "is_online\n",
            "attr:#out:data-res:1,2,1|light|none|dark|none|false\n",
            "true,true,true,true,true,true,true,true,true,true,true\n",
        )
    );
}

fn ui_online_offline_helpers_and_event_dispatch() {
    let source = r##"use std.console (Console, print)
use std.deserialize (ReadError)
use std.html (div, render)
use std.json (encode)
use std.ui (
  FrameEvent,
  IdbEntry,
  IdbEvent,
  OnlineEvent,
  TimerEvent,
  Ui,
  WebAuthnEvent,
  capture,
  dispatch_event,
  on_offline,
  on_offline_with,
  on_online,
  on_online_with,
  swap,
)

struct NetArg {
  channel: str
}

fn on_event(id: str, payload: str) -> Result[(), ReadError] <Ui, Alloc> {
  match id {
    "timer" {
      dispatch_event(payload) { ev: TimerEvent ->
        swap("#t", .inner, "{ev.id}")
      }
    }
    "frame" {
      dispatch_event(payload) { ev: FrameEvent ->
        swap("#f", .inner, "{ev.id}:{ev.timestamp}")
      }
    }
    "idb" {
      dispatch_event(payload) { ev: IdbEvent ->
        first = if ev.entries.size > 0 { "{ev.entries[0].key}={ev.entries[0].value}" } else { "" }
        swap("#i", .inner, "{ev.ok}:{ev.store}:{ev.found}:{first}")
      }
    }
    "webauthn" {
      dispatch_event(payload) { ev: WebAuthnEvent ->
        swap("#w", .inner, "{ev.ok}:{ev.id}:{ev.client_data_json}:{ev.attestation_object}:{ev.signature}")
      }
    }
    "net" {
      dispatch_event(payload) { ev: OnlineEvent ->
        swap("#n", .inner, "{ev.online}")
      }
    }
    _ { .ok(()) }
  }
}

fn main() <Console, Alloc> {
  markup = render() {
    div(id: "app") {
      on_online("sync_queue")
      on_offline("show_offline_banner")
    }
    div(id: "with") {
      on_online_with("sync_queue", NetArg(channel: "groceries"))
      on_offline_with("pause_sync", NetArg(channel: "groceries"))
    }
  }
  print("{markup}")
  ops = capture {
    _ = on_event("timer", encode(TimerEvent(id: 4)))
    _ = on_event("frame", encode(FrameEvent(id: 2, timestamp: 16)))
    _ = on_event("idb", encode(IdbEvent(
      ok: true,
      store: "queue",
      key: "",
      value: "",
      found: true,
      entries: [IdbEntry(key: "m1", value: "buy milk")],
      error: "",
    )))
    _ = on_event("webauthn", encode(WebAuthnEvent(
      ok: true,
      id: "cred-1",
      raw_id: "AQID",
      client_data_json: "e30",
      attestation_object: "oA",
      authenticator_data: "",
      signature: "sig",
      user_handle: "",
      error: "",
    )))
    _ = on_event("net", encode(OnlineEvent(online: false)))
  }
  loop op in ops {
    match op {
      .swap(s) { print("{s.target}:{s.html}") }
      _ { }
    }
  }
}
"##;
    let out = run_stdout(source);
    assert!(
        !out.contains("ononline=") && !out.contains("onoffline=") && !out.contains("<script"),
        "must emit strict-CSP data attributes only, got:\n{out}"
    );
    assert_eq!(
        out,
        concat!(
            "<div id=\"app\" data-smith-online=\"sync_queue\" data-smith-offline=\"show_offline_banner\"></div>",
            "<div id=\"with\" data-smith-online=\"sync_queue\" data-smith-arg=\"{&quot;channel&quot;:&quot;groceries&quot;}\" data-smith-offline=\"pause_sync\" data-smith-arg=\"{&quot;channel&quot;:&quot;groceries&quot;}\"></div>\n",
            "#t:4\n",
            "#f:2:16\n",
            "#i:true:queue:true:m1=buy milk\n",
            "#w:true:cred-1:e30:oA:sig\n",
            "#n:false\n",
        )
    );
}

fn ui_runtime_js_timers_storage_idb_webauthn_clipboard_and_online_in_node() {
    let source = r##"use std.console (Console, print)
use std.ui (runtime_js)

fn main() <Console> {
  print("{runtime_js()}")
}
"##;
    let js = run_stdout(source);
    assert!(
        !js.contains("eval(") && !js.contains("new Function"),
        "runtime_js must remain 100% strict-CSP compliant (no eval / new Function)"
    );
    if !node() {
        return;
    }

    let dir = folder("std_ui_runtime_js_browser_apis");
    let runtime_path = dir.join("smith_ui.js");
    std::fs::write(&runtime_path, &js).unwrap();

    let script = r##"
const fs = require("fs");
const assert = require("assert");

// Load runtime script (in test harness only; runtime_js itself has zero eval/new Function)
new Function(fs.readFileSync("smith_ui.js", "utf8"))();
const SmithUi = globalThis.SmithUi;

// Minimal DOM root for attachRuntime online/offline test
class MiniEl {
  constructor(tag) {
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this._attrs = new Map();
    this.childNodes = [];
  }
  setAttribute(k, v) { this._attrs.set(k, String(v)); }
  getAttribute(k) { return this._attrs.has(k) ? this._attrs.get(k) : null; }
  hasAttribute(k) { return this._attrs.has(k); }
  addEventListener() {}
  querySelectorAll(sel) {
    const attr = sel.slice(1, -1);
    return this.childNodes.filter(c => c.hasAttribute(attr));
  }
}

const mem = new WebAssembly.Memory({ initial: 1 });
let bump = 1024;
const fakeExports = {
  memory: mem,
  cabi_realloc(_oldP, _oldL, _align, newL) {
    const p = bump;
    bump += (newL + 7) & ~7;
    return p;
  },
};
const enc = new TextEncoder();
const dec = new TextDecoder();
function allocStr(s) {
  const b = enc.encode(s);
  const p = fakeExports.cabi_realloc(0, 0, 1, b.length);
  if (b.length > 0) new Uint8Array(mem.buffer, p, b.length).set(b);
  return [p, b.length];
}
function readOptionStr(retP) {
  const dv = new DataView(mem.buffer);
  const disc = dv.getUint8(retP);
  if (disc === 0) return null;
  const p = dv.getUint32(retP + 4, true);
  const l = dv.getUint32(retP + 8, true);
  return dec.decode(new Uint8Array(mem.buffer, p, l));
}

// Controllable timers & rAF (no wall-clock sleeps!)
const scheduledTimers = new Map();
let hostTimerSeq = 100;
const fakeSetTimeout = (fn, ms) => {
  const h = hostTimerSeq++;
  scheduledTimers.set(h, { fn, ms });
  return h;
};
const fakeClearTimeout = (h) => { scheduledTimers.delete(h); };

const scheduledRafs = new Map();
let hostRafSeq = 200;
const fakeReqRaf = (fn) => {
  const h = hostRafSeq++;
  scheduledRafs.set(h, fn);
  return h;
};
const fakeCancelRaf = (h) => { scheduledRafs.delete(h); };

// Mock localStorage
const lsMap = new Map();
const fakeLS = {
  getItem: (k) => lsMap.has(k) ? lsMap.get(k) : null,
  setItem: (k, v) => { lsMap.set(k, String(v)); },
  removeItem: (k) => { lsMap.delete(k); },
};

// Mock IndexedDB
const idbStores = new Map();
function makeReq(executor) {
  const req = { result: undefined, error: null, onsuccess: null, onerror: null, onupgradeneeded: null };
  queueMicrotask(() => executor(req));
  return req;
}
const fakeIndexedDB = {
  open(_name, _ver) {
    return makeReq((req) => {
      const db = {
        objectStoreNames: { contains: (n) => idbStores.has(n) },
        createObjectStore: (n) => { idbStores.set(n, new Map()); },
        transaction(storeName, _mode) {
          return {
            objectStore(n) {
              const map = idbStores.get(n || storeName);
              return {
                put(val, key) { return makeReq((r) => { map.set(key, val); r.result = key; if (r.onsuccess) r.onsuccess(); }); },
                get(key) { return makeReq((r) => { r.result = map.get(key); if (r.onsuccess) r.onsuccess(); }); },
                delete(key) { return makeReq((r) => { map.delete(key); if (r.onsuccess) r.onsuccess(); }); },
                getAll() { return makeReq((r) => { r.result = Array.from(map.values()); if (r.onsuccess) r.onsuccess(); }); },
              };
            },
          };
        },
      };
      req.result = db;
      if (req.onupgradeneeded) req.onupgradeneeded();
      if (req.onsuccess) req.onsuccess();
    });
  },
};

// Mock WebAuthn credentials
const seenWebAuthn = [];
const fakeCredentials = {
  async create(opts) {
    seenWebAuthn.push(["create", opts]);
    return {
      id: "cred-id-1",
      rawId: new Uint8Array([0xfb, 0xff, 0x01, 0x02]).buffer,
      response: {
        clientDataJSON: enc.encode('{"type":"webauthn.create"}').buffer,
        attestationObject: new Uint8Array([0xa1, 0x63, 0x66, 0x6d, 0x74]).buffer,
      },
    };
  },
  async get(opts) {
    seenWebAuthn.push(["get", opts]);
    return {
      id: "cred-id-1",
      rawId: new Uint8Array([0xfb, 0xff, 0x01, 0x02]).buffer,
      response: {
        clientDataJSON: enc.encode('{"type":"webauthn.get"}').buffer,
        authenticatorData: new Uint8Array([1, 2, 3, 4]).buffer,
        signature: new Uint8Array([0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x02]).buffer,
        userHandle: new Uint8Array([9, 8, 7]).buffer,
      },
    };
  },
};

// Mock clipboard & window
const clipboardLog = [];
const winListeners = new Map();
const fakeWin = {
  navigator: {
    onLine: true,
    clipboard: {
      writeText: (t) => { clipboardLog.push(t); return Promise.resolve(); },
    },
    credentials: fakeCredentials,
  },
  localStorage: fakeLS,
  indexedDB: fakeIndexedDB,
  addEventListener(type, fn) {
    if (!winListeners.has(type)) winListeners.set(type, []);
    winListeners.get(type).push(fn);
  },
  fire(type) {
    for (const fn of (winListeners.get(type) || [])) fn({ type });
  },
};

const dispatched = [];
const root = new MiniEl("div");
const ui = SmithUi.createUiImports(root, () => fakeExports, {
  window: fakeWin,
  setTimeout: fakeSetTimeout,
  clearTimeout: fakeClearTimeout,
  requestAnimationFrame: fakeReqRaf,
  cancelAnimationFrame: fakeCancelRaf,
  dispatch: (a, p) => dispatched.push([a, p]),
});

(async () => {
  // 1. Base64url round-trip (bytes that produce '-' and '_', plus lengths 0, 1, 2, 3, 4)
  for (const arr of [[], [0], [251, 255], [251, 255, 254], [1, 2, 3, 4]]) {
    const u8 = new Uint8Array(arr);
    const b64 = SmithUi.bytesToBase64Url(u8);
    assert.strictEqual(b64.includes("+"), false);
    assert.strictEqual(b64.includes("/"), false);
    assert.strictEqual(b64.includes("="), false);
    assert.deepStrictEqual(Array.from(SmithUi.base64UrlToBytes(b64)), arr);
  }

  // 2. Timers & rAF
  const t1 = ui["set-timeout"](250, ...allocStr("toast_hide"), ...allocStr('{"n":1}'));
  const t2 = ui["set-timeout"](500, ...allocStr("tick"), ...allocStr(""));
  const t3 = ui["set-timeout"](100, ...allocStr("cancelled"), ...allocStr(""));
  ui["clear-timeout"](t3);
  assert.strictEqual(scheduledTimers.size, 2);
  for (const entry of Array.from(scheduledTimers.values())) entry.fn();
  assert.deepStrictEqual(dispatched[0], ["toast_hide", '{"n":1}']);
  assert.strictEqual(dispatched[1][0], "tick");
  assert.deepStrictEqual(JSON.parse(dispatched[1][1]), { id: t2 });

  const f1 = ui["request-animation-frame"](...allocStr("raf_step"), ...allocStr(""));
  const f2 = ui["request-animation-frame"](...allocStr("raf_cancelled"), ...allocStr(""));
  ui["cancel-animation-frame"](f2);
  assert.strictEqual(scheduledRafs.size, 1);
  for (const fn of Array.from(scheduledRafs.values())) fn(42.5);
  assert.strictEqual(dispatched[2][0], "raf_step");
  assert.deepStrictEqual(JSON.parse(dispatched[2][1]), { id: f1, timestamp: 43 });

  // 3. localStorage
  const retP = 64;
  ui["storage-get"](...allocStr("theme"), retP);
  assert.strictEqual(readOptionStr(retP), null);
  ui["storage-set"](...allocStr("theme"), ...allocStr("dark"));
  ui["storage-get"](...allocStr("theme"), retP);
  assert.strictEqual(readOptionStr(retP), "dark");
  ui["storage-remove"](...allocStr("theme"));
  ui["storage-get"](...allocStr("theme"), retP);
  assert.strictEqual(readOptionStr(retP), null);

  // 4. IndexedDB (set, get hit/miss, store isolation in list, delete)
  dispatched.length = 0;
  ui["idb-set"](...allocStr("groceries"), ...allocStr("k1"), ...allocStr("milk"), ...allocStr("idb_res"));
  ui["idb-set"](...allocStr("other"), ...allocStr("k2"), ...allocStr("bread"), ...allocStr("idb_res"));
  await new Promise(r => setImmediate(r));
  ui["idb-get"](...allocStr("groceries"), ...allocStr("k1"), ...allocStr("idb_res"));
  ui["idb-get"](...allocStr("groceries"), ...allocStr("missing"), ...allocStr("idb_res"));
  ui["idb-list"](...allocStr("groceries"), ...allocStr("idb_res"));
  await new Promise(r => setImmediate(r));
  ui["idb-delete"](...allocStr("groceries"), ...allocStr("k1"), ...allocStr("idb_res"));
  await new Promise(r => setImmediate(r));
  ui["idb-get"](...allocStr("groceries"), ...allocStr("k1"), ...allocStr("idb_res"));
  await new Promise(r => setImmediate(r));

  const idbEvs = dispatched.filter(d => d[0] === "idb_res").map(d => JSON.parse(d[1]));
  assert.strictEqual(idbEvs.length, 7);
  assert.strictEqual(idbEvs[2].ok, true);
  assert.strictEqual(idbEvs[2].found, true);
  assert.strictEqual(idbEvs[2].value, "milk");
  assert.strictEqual(idbEvs[3].ok, true);
  assert.strictEqual(idbEvs[3].found, false);
  assert.deepStrictEqual(idbEvs[4].entries, [{ key: "k1", value: "milk" }], "idb-list must scope to store");
  assert.strictEqual(idbEvs[5].ok, true);
  assert.strictEqual(idbEvs[6].found, false, "deleted key must not be found");

  // 5. WebAuthn create & get (base64url <-> Uint8Array)
  dispatched.length = 0;
  const createOpts = JSON.stringify({
    challenge: SmithUi.bytesToBase64Url(new Uint8Array([10, 20, 30])),
    user: { id: SmithUi.bytesToBase64Url(new Uint8Array([40, 50])), name: "ada" },
    excludeCredentials: [{ type: "public-key", id: SmithUi.bytesToBase64Url(new Uint8Array([60, 70])) }],
  });
  ui["webauthn-create"](...allocStr(createOpts), ...allocStr("pk_reg"));
  const getOpts = JSON.stringify({
    publicKey: {
      challenge: SmithUi.bytesToBase64Url(new Uint8Array([80, 90])),
      allowCredentials: [{ type: "public-key", id: SmithUi.bytesToBase64Url(new Uint8Array([100, 110])) }],
    },
  });
  ui["webauthn-get"](...allocStr(getOpts), ...allocStr("pk_auth"));
  await new Promise(r => setImmediate(r));

  assert.strictEqual(seenWebAuthn.length, 2);
  assert.deepStrictEqual(Array.from(seenWebAuthn[0][1].publicKey.challenge), [10, 20, 30]);
  assert.deepStrictEqual(Array.from(seenWebAuthn[0][1].publicKey.user.id), [40, 50]);
  assert.deepStrictEqual(Array.from(seenWebAuthn[0][1].publicKey.excludeCredentials[0].id), [60, 70]);
  assert.deepStrictEqual(Array.from(seenWebAuthn[1][1].publicKey.challenge), [80, 90]);
  assert.deepStrictEqual(Array.from(seenWebAuthn[1][1].publicKey.allowCredentials[0].id), [100, 110]);

  const regEv = JSON.parse(dispatched.find(d => d[0] === "pk_reg")[1]);
  assert.strictEqual(regEv.ok, true);
  assert.strictEqual(regEv.id, "cred-id-1");
  assert.deepStrictEqual(Array.from(SmithUi.base64UrlToBytes(regEv.raw_id)), [0xfb, 0xff, 0x01, 0x02]);
  assert.strictEqual(dec.decode(SmithUi.base64UrlToBytes(regEv.client_data_json)), '{"type":"webauthn.create"}');
  assert.deepStrictEqual(Array.from(SmithUi.base64UrlToBytes(regEv.attestation_object)), [0xa1, 0x63, 0x66, 0x6d, 0x74]);

  const authEv = JSON.parse(dispatched.find(d => d[0] === "pk_auth")[1]);
  assert.strictEqual(authEv.ok, true);
  assert.strictEqual(dec.decode(SmithUi.base64UrlToBytes(authEv.client_data_json)), '{"type":"webauthn.get"}');
  assert.deepStrictEqual(Array.from(SmithUi.base64UrlToBytes(authEv.authenticator_data)), [1, 2, 3, 4]);
  assert.deepStrictEqual(Array.from(SmithUi.base64UrlToBytes(authEv.signature)), [0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x02]);
  assert.deepStrictEqual(Array.from(SmithUi.base64UrlToBytes(authEv.user_handle)), [9, 8, 7]);

  // 6. Clipboard & online/offline status + window listeners
  ui["clipboard-write"](...allocStr("hello clipboard"));
  assert.deepStrictEqual(clipboardLog, ["hello clipboard"]);
  assert.strictEqual(ui["is-online"](), 1);
  fakeWin.navigator.onLine = false;
  assert.strictEqual(ui["is-online"](), 0);

  const netEvents = [];
  const child = new MiniEl("div");
  child.setAttribute("data-smith-online", "went_online");
  child.setAttribute("data-smith-offline", "went_offline");
  root.childNodes.push(child);
  SmithUi.attachRuntime(root, (a, p) => netEvents.push([a, p]), { window: fakeWin });
  fakeWin.fire("offline");
  fakeWin.fire("online");
  assert.deepStrictEqual(netEvents, [
    ["went_offline", '{"online":false}'],
    ["went_online", '{"online":true}'],
  ]);

  // 7. Defensive error handling when APIs throw or are denied/missing
  const errEvents = [];
  const hostileWin = {
    get localStorage() { throw new Error("SecurityError"); },
    indexedDB: { open() { throw new Error("QuotaExceededError"); } },
    navigator: {
      onLine: false,
      clipboard: { writeText() { return Promise.reject(new Error("NotAllowedError")); } },
      credentials: {
        create() { return Promise.reject(new Error("NotAllowedError")); },
        get() { return Promise.reject(new Error("AbortError")); },
      },
    },
  };
  const hostileUi = SmithUi.createUiImports(root, () => fakeExports, {
    window: hostileWin,
    dispatch: (a, p) => errEvents.push([a, p]),
  });
  hostileUi["storage-get"](...allocStr("k"), retP);
  assert.strictEqual(readOptionStr(retP), null);
  hostileUi["storage-set"](...allocStr("k"), ...allocStr("v"));
  hostileUi["storage-remove"](...allocStr("k"));
  hostileUi["clipboard-write"](...allocStr("denied"));
  hostileUi["idb-get"](...allocStr("s"), ...allocStr("k"), ...allocStr("idb_err"));
  hostileUi["webauthn-create"](...allocStr('{"challenge":"AA"}'), ...allocStr("pk_err1"));
  hostileUi["webauthn-get"](...allocStr("{bad json"), ...allocStr("pk_err2"));
  await new Promise(r => setImmediate(r));

  const idbErr = JSON.parse(errEvents.find(d => d[0] === "idb_err")[1]);
  assert.strictEqual(idbErr.ok, false);
  assert.ok(idbErr.error.includes("QuotaExceededError"));

  const pkErr1 = JSON.parse(errEvents.find(d => d[0] === "pk_err1")[1]);
  assert.strictEqual(pkErr1.ok, false);
  assert.ok(pkErr1.error.includes("NotAllowedError"));

  const pkErr2 = JSON.parse(errEvents.find(d => d[0] === "pk_err2")[1]);
  assert.strictEqual(pkErr2.ok, false);
  assert.ok(pkErr2.error.length > 0);

  // 8. Edge-case fixes: IDB composite key NUL isolation, tx.onabort settled-once,
  //    timer delay clamping to 2147483647, cancelled-callback guard, and non-negative u64 rAF timestamp
  dispatched.length = 0;
  ui["idb-set"](...allocStr("a"), ...allocStr("b\u0000c"), ...allocStr("val1"), ...allocStr("nul_idb"));
  ui["idb-set"](...allocStr("a\u0000b"), ...allocStr("c"), ...allocStr("val2"), ...allocStr("nul_idb"));
  await new Promise(r => setImmediate(r));
  ui["idb-get"](...allocStr("a"), ...allocStr("b\u0000c"), ...allocStr("nul_idb"));
  ui["idb-get"](...allocStr("a\u0000b"), ...allocStr("c"), ...allocStr("nul_idb"));
  await new Promise(r => setImmediate(r));
  const nulEvs = dispatched.filter(d => d[0] === "nul_idb").map(d => JSON.parse(d[1]));
  assert.strictEqual(nulEvs[2].value, "val1", "NUL bytes in key must not collide across stores");
  assert.strictEqual(nulEvs[3].value, "val2", "NUL bytes in store must not collide across stores");

  // IDB transaction abort + error must deliver on_result exactly once
  const abortEvents = [];
  const abortIdb = {
    open() {
      return makeReq((req) => {
        req.result = {
          objectStoreNames: { contains: () => true },
          transaction() {
            const tx = {
              error: new Error("QuotaExceededError"),
              onabort: null,
              onerror: null,
              objectStore() {
                return {
                  put() {
                    const r = { onsuccess: null, onerror: null, error: new Error("req err") };
                    queueMicrotask(() => {
                      if (tx.onabort) tx.onabort();
                      if (tx.onerror) tx.onerror();
                      if (r.onerror) r.onerror();
                    });
                    return r;
                  },
                };
              },
            };
            return tx;
          },
        };
        if (req.onsuccess) req.onsuccess();
      });
    },
  };
  const abortUi = SmithUi.createUiImports(root, () => fakeExports, {
    indexedDB: abortIdb,
    dispatch: (a, p) => abortEvents.push([a, p]),
  });
  abortUi["idb-set"](...allocStr("q"), ...allocStr("k"), ...allocStr("v"), ...allocStr("idb_abort"));
  await new Promise(r => setImmediate(r));
  assert.strictEqual(abortEvents.length, 1, "tx.onabort + tx.onerror + req.onerror must settle once");
  const abortPayload = JSON.parse(abortEvents[0][1]);
  assert.strictEqual(abortPayload.ok, false);
  assert.ok(abortPayload.error.includes("QuotaExceededError"));

  // Timer delay clamping (> 2147483647), cancelled-callback guard, and negative/NaN rAF timestamp clamping
  const edgeEvents = [];
  let capturedDelay = null;
  let staleTimerCb = null;
  let staleRafCb = null;
  const edgeUi = SmithUi.createUiImports(root, () => fakeExports, {
    dispatch: (a, p) => edgeEvents.push([a, p]),
    setTimeout: (fn, ms) => { capturedDelay = ms; staleTimerCb = fn; return 1; },
    clearTimeout: () => {},
    requestAnimationFrame: (fn) => { staleRafCb = fn; return 2; },
    cancelAnimationFrame: () => {},
  });
  const bigId = edgeUi["set-timeout"](3000000000, ...allocStr("big_timer"), ...allocStr(""));
  assert.strictEqual(capturedDelay, 2147483647, "timeout delay must clamp to signed 32-bit max");
  edgeUi["clear-timeout"](bigId);
  staleTimerCb(); // Even if host invokes callback after clearTimeout, guard prevents dispatch
  assert.strictEqual(edgeEvents.length, 0, "cancelled timer callback must not dispatch");

  const cancelRafId = edgeUi["request-animation-frame"](...allocStr("cancelled_raf"), ...allocStr(""));
  edgeUi["cancel-animation-frame"](cancelRafId);
  staleRafCb(100);
  assert.strictEqual(edgeEvents.length, 0, "cancelled rAF callback must not dispatch");

  edgeUi["request-animation-frame"](...allocStr("neg_raf"), ...allocStr(""));
  staleRafCb(-50.7);
  edgeUi["request-animation-frame"](...allocStr("nan_raf"), ...allocStr(""));
  staleRafCb(NaN);
  assert.strictEqual(JSON.parse(edgeEvents[0][1]).timestamp, 0, "negative rAF timestamp clamps to 0");
  assert.strictEqual(JSON.parse(edgeEvents[1][1]).timestamp, 0, "NaN rAF timestamp clamps to 0");

  console.log("ALL_BROWSER_APIS_RUNTIME_OK");
})();
"##;

    let script_path = dir.join("test_browser_apis.js");
    std::fs::write(&script_path, script).unwrap();
    let output = crate::clock::output_within(
        Command::new("node").arg(&script_path).current_dir(&dir),
        true,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "node browser APIs runtime_js test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "ALL_BROWSER_APIS_RUNTIME_OK"
    );
}

fn ui_dispatch_event_is_effect_polymorphic_and_decode_event_decodes_payloads() {
    let source = r##"use std.console (Console, print)
use std.deserialize (ReadError)
use std.json (encode)
use std.ui (Ui, capture, decode_event, dispatch_event, swap)

effect Api {
  fn post(path: str, body: str) -> str
}

struct CreateGoal {
  id: Int
  title: str
}

fn handle_event(id: str, payload: str) -> Result[(), ReadError] <Ui, Api, Alloc> {
  match id {
    "create_goal" {
      dispatch_event(payload) { arg: CreateGoal ->
        resp = post("/goals/{arg.id}", arg.title)
        swap("#status", .inner, "<span>{resp}</span>")
      }
    }
    _ { .ok(()) }
  }
}

fn main() <Console, Alloc> {
  wire = encode(CreateGoal(id: 42, title: "Ship"))

  // 1. decode_event decodes typed payloads directly (and fails on bad JSON)
  r1: Result[CreateGoal, ReadError] = decode_event(wire)
  decoded = match r1 {
    .ok(g) { "{g.id}:{g.title}" }
    .err(_) { "err" }
  }
  r2: Result[CreateGoal, ReadError] = decode_event("\{bad")
  bad_decoded = match r2 {
    .ok(_) { false }
    .err(_) { true }
  }
  print("decoded={decoded} bad={bad_decoded}")

  // 2. dispatch_event works with a pure/Alloc-only lambda (no Ui effect required)
  mut seen = ""
  _ = dispatch_event(wire) { g: CreateGoal ->
    seen = "{g.id}={g.title}"
  }
  print("pure={seen}")

  // 3. dispatch_event works with handlers combining Ui + custom effects (e.g. Api/Http)
  mut api_log = ""
  ops = Api(
    post: fn(path, body) {
      api_log = "{path}|{body}"
      "saved:{body}"
    },
    body: {
      capture {
        _ = handle_event("create_goal", wire)
      }
    },
  )
  print("api={api_log}")
  print("ops={ops.size}")
  loop op in ops {
    match op {
      .swap(s) { print("swap:{s.target}:{s.html}") }
      _ { }
    }
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "decoded=42:Ship bad=true\n",
            "pure=42=Ship\n",
            "api=/goals/42|Ship\n",
            "ops=1\n",
            "swap:#status:<span>saved:Ship</span>\n",
        )
    );
}

fn ui_runtime_js_link_click_dispose_submit_arg_and_component_mount_in_node() {
    if !node() {
        return;
    }

    let js_out = run_stdout(
        r##"use std.console (Console, print)
use std.ui (runtime_js)

fn main() <Console> {
  print(runtime_js())
}
"##,
    );

    let comp_source = br##"use std.ui (Ui, dispatch_event, render, set_timeout, swap)

struct ClickArg {
  label: str
}

pub fn init() <Ui> {
  render("<div id=\"app\"><button id=\"btn\" data-smith-click=\"go\">Go</button><span id=\"out\">init</span></div>")
  _ = set_timeout(500, "later", "")
}

pub fn on_event(id: str, payload: str) <Ui, Alloc> {
  match id {
    "go" {
      _ = dispatch_event(payload) { arg: ClickArg ->
        swap("#out", .inner, "<b>{arg.label}</b>")
      }
    }
    _ { }
  }
}
"##;
    let compiled = smith::compile_component(comp_source).unwrap_or_else(|e| panic!("{e:?}"));

    let dir = folder("std_ui_browser_ergonomics_node");
    let runtime_path = dir.join("smith_ui.js");
    std::fs::write(&runtime_path, js_out.as_bytes()).unwrap();
    let comp_path = dir.join("app.comp.bin");
    std::fs::write(&comp_path, &compiled.bytes).unwrap();

    let script = r##"
const fs = require("fs");
const assert = require("assert");

require("./smith_ui.js");
const { SmithUi } = globalThis;

class MiniEl {
  constructor(tag, attrs = {}) {
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this._attrs = new Map();
    for (const [k, v] of Object.entries(attrs)) this._attrs.set(k, String(v));
    this.childNodes = [];
    this.parentNode = null;
    this.listeners = new Map();
    this.value = "";
    this.checked = false;
    this.name = attrs.name || "";
    this.type = attrs.type || "";
    this._innerHTML = "";
  }
  get id() { return this._attrs.get("id") || ""; }
  get innerHTML() { return this._innerHTML; }
  set innerHTML(v) { this._innerHTML = String(v); }
  getAttribute(k) { return this._attrs.has(k) ? this._attrs.get(k) : null; }
  hasAttribute(k) { return this._attrs.has(k); }
  setAttribute(k, v) { this._attrs.set(k, String(v)); }
  removeAttribute(k) { this._attrs.delete(k); }
  appendChild(c) { c.parentNode = this; this.childNodes.push(c); return c; }
  addEventListener(type, fn, cap) {
    const key = type + (cap ? ":cap" : "");
    if (!this.listeners.has(key)) this.listeners.set(key, []);
    this.listeners.get(key).push(fn);
  }
  removeEventListener(type, fn, cap) {
    const key = type + (cap ? ":cap" : "");
    const list = this.listeners.get(key);
    if (!list) return;
    const idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
    if (list.length === 0) this.listeners.delete(key);
  }
  fire(type, ev, cap) {
    const key = type + (cap ? ":cap" : "");
    for (const fn of Array.from(this.listeners.get(key) || [])) fn(ev);
  }
  querySelector(sel) {
    if (sel.startsWith("#")) {
      const want = sel.slice(1);
      const walk = (n) => {
        if (n.id === want) return n;
        for (const c of n.childNodes) { const r = walk(c); if (r) return r; }
        return null;
      };
      return walk(this);
    }
    return null;
  }
  querySelectorAll(sel) {
    const out = [];
    const attrMatch = sel.match(/^\[([^\]]+)\]$/);
    const walk = (n) => {
      for (const c of n.childNodes) {
        if (attrMatch && c.hasAttribute(attrMatch[1])) out.push(c);
        else if (!attrMatch && sel.split(",").map(s => s.trim().toUpperCase()).includes(c.tagName)) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
}

(async () => {
  // 1. a[data-smith-click] plain left-click vs modifier/middle-click
  const root1 = new MiniEl("div");
  const link = root1.appendChild(new MiniEl("a", { href: "/goals/1", "data-smith-click": "open_goal", "data-smith-arg": '{"id":1}' }));
  const innerSpan = link.appendChild(new MiniEl("span"));
  const btn = root1.appendChild(new MiniEl("button", { "data-smith-click": "save", "data-smith-arg": '{"ok":true}' }));
  const clicks = [];
  const rt1 = SmithUi.attachRuntime(root1, (a, p) => clicks.push([a, p]));

  function sendClick(target, extra = {}) {
    let prevented = false;
    root1.fire("click", Object.assign({ target, button: 0, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, preventDefault() { prevented = true; } }, extra));
    return prevented;
  }

  assert.strictEqual(sendClick(link), true, "plain left-click on a[data-smith-click] must preventDefault");
  assert.strictEqual(sendClick(innerSpan), true, "plain left-click on child of a[data-smith-click] must preventDefault");
  assert.strictEqual(clicks.length, 2);
  assert.deepStrictEqual(clicks[0], ["open_goal", '{"id":1}']);

  // Modifier and middle clicks must NOT preventDefault and must NOT dispatch
  assert.strictEqual(sendClick(link, { metaKey: true }), false);
  assert.strictEqual(sendClick(link, { ctrlKey: true }), false);
  assert.strictEqual(sendClick(link, { shiftKey: true }), false);
  assert.strictEqual(sendClick(link, { altKey: true }), false);
  assert.strictEqual(sendClick(link, { button: 1 }), false);
  assert.strictEqual(clicks.length, 2, "modifier/middle clicks on a[href] must not dispatch");

  // Regular button does not call preventDefault and dispatches normally
  assert.strictEqual(sendClick(btn), false);
  assert.strictEqual(clicks.length, 3);
  assert.deepStrictEqual(clicks[2], ["save", '{"ok":true}']);
  rt1.dispose();

  // 2. submit with data-smith-arg preserves both arg and form fields
  const root2 = new MiniEl("div");
  const formObj = root2.appendChild(new MiniEl("form", {
    "data-smith-submit": "add_task",
    "data-smith-arg": '{"goal_id":42,"title":"default"}',
  }));
  const titleIn = formObj.appendChild(new MiniEl("input", { name: "title" }));
  titleIn.value = "Ship it";
  const prioIn = formObj.appendChild(new MiniEl("input", { name: "priority" }));
  prioIn.value = "high";

  const formPrim = root2.appendChild(new MiniEl("form", {
    "data-smith-submit": "tag_form",
    "data-smith-arg": '"raw-tag"',
  }));
  const kIn = formPrim.appendChild(new MiniEl("input", { name: "k" }));
  kIn.value = "v";

  const submits = [];
  const rt2 = SmithUi.attachRuntime(root2, (a, p) => submits.push([a, JSON.parse(p)]));
  let subPrevented = false;
  root2.fire("submit", { target: formObj, preventDefault() { subPrevented = true; } });
  assert.strictEqual(subPrevented, true);
  assert.strictEqual(submits[0][0], "add_task");
  assert.strictEqual(submits[0][1].goal_id, 42);
  assert.strictEqual(submits[0][1].title, "Ship it");
  assert.strictEqual(submits[0][1].priority, "high");
  assert.deepStrictEqual(submits[0][1].fields, [
    { name: "title", value: "Ship it" },
    { name: "priority", value: "high" },
  ]);
  assert.strictEqual(submits[0][1].query, "title=Ship+it&priority=high");

  root2.fire("submit", { target: formPrim, preventDefault() {} });
  assert.strictEqual(submits[1][0], "tag_form");
  assert.strictEqual(submits[1][1].arg, "raw-tag");
  assert.deepStrictEqual(submits[1][1].fields, [{ name: "k", value: "v" }]);
  assert.strictEqual(submits[1][1].query, "k=v");

  // Malformed JSON data-smith-arg falls back to { arg: rawArg, fields, query }
  const formBadJson = root2.appendChild(new MiniEl("form", {
    "data-smith-submit": "bad_json_form",
    "data-smith-arg": "{not valid json",
  }));
  const bjIn = formBadJson.appendChild(new MiniEl("input", { name: "x" }));
  bjIn.value = "1";
  root2.fire("submit", { target: formBadJson, preventDefault() {} });
  assert.strictEqual(submits[2][0], "bad_json_form");
  assert.strictEqual(submits[2][1].arg, "{not valid json");
  assert.deepStrictEqual(submits[2][1].fields, [{ name: "x", value: "1" }]);
  assert.strictEqual(submits[2][1].query, "x=1");

  // Prototype pollution guard for __proto__, constructor, prototype in data-smith-arg and form fields
  const formProto = root2.appendChild(new MiniEl("form", {
    "data-smith-submit": "proto_form",
    "data-smith-arg": '{"__proto__":{"polluted":true},"constructor":"bad","prototype":"bad","safe":7}',
  }));
  const protoIn = formProto.appendChild(new MiniEl("input", { name: "__proto__" }));
  protoIn.value = "evil";
  const ctorIn = formProto.appendChild(new MiniEl("input", { name: "constructor" }));
  ctorIn.value = "evil2";
  const okIn = formProto.appendChild(new MiniEl("input", { name: "ok" }));
  okIn.value = "yes";
  root2.fire("submit", { target: formProto, preventDefault() {} });
  assert.strictEqual(Object.prototype.polluted, undefined, "Object.prototype must not be polluted");
  assert.strictEqual(submits[3][0], "proto_form");
  assert.strictEqual(submits[3][1].safe, 7);
  assert.strictEqual(submits[3][1].ok, "yes");
  assert.strictEqual(Object.prototype.hasOwnProperty.call(submits[3][1], "__proto__"), false);
  assert.strictEqual(Object.prototype.hasOwnProperty.call(submits[3][1], "constructor"), false);
  assert.strictEqual(Object.prototype.hasOwnProperty.call(submits[3][1], "prototype"), false);
  rt2.dispose();

  // 3. attachRuntime().dispose() removes all listeners, disconnects observer, clears timers/rAF idempotently
  const winListeners = new Map();
  const fakeWin = {
    addEventListener(type, fn) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      winListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = winListeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
      if (list.length === 0) winListeners.delete(type);
    },
  };
  let obsDisconnected = 0;
  const origMO = globalThis.MutationObserver;
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() { obsDisconnected++; }
  };
  const pendingTimers = new Map();
  let tSeq = 1;
  const mockSetTimeout = (fn) => { const h = tSeq++; pendingTimers.set(h, fn); return h; };
  const mockClearTimeout = (h) => { pendingTimers.delete(h); };
  const pendingRafs = new Map();
  let rSeq = 1;
  const mockReqRaf = (fn) => { const h = rSeq++; pendingRafs.set(h, fn); return h; };
  const mockCancelRaf = (h) => { pendingRafs.delete(h); };

  const root3 = new MiniEl("div");
  const debInput = root3.appendChild(new MiniEl("input", { "data-smith-input": "search", "data-smith-debounce": "200" }));
  debInput.value = "abc";
  const disp3 = [];
  const mem = new WebAssembly.Memory({ initial: 1 });
  let bump = 1024;
  const fakeEx = { memory: mem, cabi_realloc(_op, _ol, _a, nl) { const p = bump; bump += (nl + 7) & ~7; return p; } };
  const enc = new TextEncoder();
  const allocStr = (s) => { const b = enc.encode(s); const p = fakeEx.cabi_realloc(0, 0, 1, b.length); new Uint8Array(mem.buffer, p, b.length).set(b); return [p, b.length]; };
  const ui3 = SmithUi.createUiImports(root3, () => fakeEx, {
    window: fakeWin,
    setTimeout: mockSetTimeout,
    clearTimeout: mockClearTimeout,
    requestAnimationFrame: mockReqRaf,
    cancelAnimationFrame: mockCancelRaf,
    dispatch: (a, p) => disp3.push([a, p]),
  });
  const rt3 = SmithUi.attachRuntime(root3, (a, p) => disp3.push([a, p]), {
    window: fakeWin,
    setTimeout: mockSetTimeout,
    clearTimeout: mockClearTimeout,
    uiImports: ui3,
  });
  root3.fire("input", { target: debInput });
  ui3["set-timeout"](100, ...allocStr("t_act"), ...allocStr(""));
  ui3["request-animation-frame"](...allocStr("r_act"), ...allocStr(""));
  assert.strictEqual(pendingTimers.size, 2);
  assert.strictEqual(pendingRafs.size, 1);
  assert.ok(root3.listeners.size >= 10);
  assert.strictEqual(winListeners.size, 3);

  const staleCallbacks = [...pendingTimers.values()];
  const staleRafs = [...pendingRafs.values()];
  rt3.dispose();
  rt3.dispose(); // idempotent!
  globalThis.MutationObserver = origMO;

  assert.strictEqual(root3.listeners.size, 0, "all root listeners must be removed");
  assert.strictEqual(winListeners.size, 0, "all window listeners must be removed");
  assert.strictEqual(obsDisconnected, 1, "MutationObserver must be disconnected once");
  assert.strictEqual(pendingTimers.size, 0, "all pending timers must be cleared");
  assert.strictEqual(pendingRafs.size, 0, "all pending rAFs must be cleared");
  for (const fn of staleCallbacks) fn();
  for (const fn of staleRafs) fn(16);
  assert.strictEqual(disp3.length, 0, "disposed timers/rAFs must not dispatch");

  // 4. extractCoreModule & mountSmithComponent on a real Component Model binary
  const compBytes = new Uint8Array(fs.readFileSync("app.comp.bin"));
  assert.strictEqual(compBytes[4], 0x0d, "compiled binary must be a Component Model binary");
  const coreBytes = SmithUi.extractCoreModule(compBytes);
  assert.strictEqual(coreBytes[4], 0x01, "extracted bytes must be a core Wasm module");
  assert.strictEqual(SmithUi.extractCoreModule(coreBytes), coreBytes, "core bytes pass through unchanged");
  assert.throws(() => SmithUi.extractCoreModule(new Uint8Array([1, 2, 3, 4])));
  const compHdr = [0x00, 0x61, 0x73, 0x6d, 0x0d, 0x00, 0x01, 0x00];
  assert.throws(() => SmithUi.extractCoreModule(new Uint8Array([...compHdr, 0x01])), /truncated LEB128/);
  assert.throws(() => SmithUi.extractCoreModule(new Uint8Array([...compHdr, 0x01, 0x80])), /truncated LEB128/);
  assert.throws(() => SmithUi.extractCoreModule(new Uint8Array([...compHdr, 0x01, 0x80, 0x80, 0x80, 0x80, 0x70])), /invalid LEB128/);
  assert.throws(() => SmithUi.extractCoreModule(new Uint8Array([...compHdr, 0x01, 0x10, 0x00])), /truncated WebAssembly component section/);

  const mountTimers = new Map();
  let mtSeq = 1;
  const mountRoot = new MiniEl("div");
  const outSpan = new MiniEl("span", { id: "out" });
  const mountBtn = new MiniEl("button", { id: "btn", "data-smith-click": "go", "data-smith-arg": '{"label":"Mounted"}' });
  mountRoot.appendChild(mountBtn);
  mountRoot.appendChild(outSpan);

  const mounted = await SmithUi.mountSmithComponent(compBytes, mountRoot, {
    window: fakeWin,
    setTimeout: (fn) => { const h = mtSeq++; mountTimers.set(h, fn); return h; },
    clearTimeout: (h) => { mountTimers.delete(h); },
  });
  assert.ok(mountRoot.innerHTML.includes('id="out"'), "init() must have rendered into root");
  assert.strictEqual(mountTimers.size, 1, "init() scheduled a timer");
  mountRoot.fire("click", { target: mountBtn, button: 0 });
  assert.strictEqual(outSpan.innerHTML, "<b>Mounted</b>", "click dispatched into Wasm on-event and swapped #out");
  mounted.dispose();
  assert.strictEqual(mountTimers.size, 0, "mounted.dispose() cleared component timers");
  assert.strictEqual(mountRoot.listeners.size, 0, "mounted.dispose() removed root listeners");

  console.log("ALL_BROWSER_ERGONOMICS_OK");
})();
"##;

    let script_path = dir.join("test_browser_ergonomics.js");
    std::fs::write(&script_path, script).unwrap();
    let output = crate::clock::output_within(
        Command::new("node").arg(&script_path).current_dir(&dir),
        true,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "node browser ergonomics runtime_js test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "ALL_BROWSER_ERGONOMICS_OK"
    );
}
