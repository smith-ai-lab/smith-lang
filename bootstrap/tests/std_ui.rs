//! `std.ui`: declarative hypermedia helpers built on `std.html`, and the
//! client `Ui` algebraic effect with its in-memory `capture` handler.

use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;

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
        "ui_hypermedia_helpers_emit_expected_data_attributes",
        ui_hypermedia_helpers_emit_expected_data_attributes,
    ),
    (
        "ui_lifecycle_helpers_emit_strict_csp_attributes_with_typed_payloads",
        ui_lifecycle_helpers_emit_strict_csp_attributes_with_typed_payloads,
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
    }
  }
  if ops.size == 8 {
    eq_render = ops[0] == UiOp.render("<main>Ready</main>")
    eq_swap = ops[1] == UiOp.swap(SwapOp(target: "#list", mode: .inner, html: "<li>One</li>"))
    eq_attr = ops[6] == UiOp.set_attr(SetAttrOp(target: "#arrow", name: "transform", value: "rotate(45)"))
    eq_measure = ops[7] == UiOp.measure("#card")
    print("{eq_render},{eq_swap},{eq_attr},{eq_measure}")
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "8\n",
            "render:<main>Ready</main>\n",
            "swap:#list:inner:<li>One</li>\n",
            "swap:#card:outer:<article>Two</article>\n",
            "swap:#log:before_end:<p>Three</p>\n",
            "swap:#feed:after_begin:<p>Four</p>\n",
            "swap:#banner:delete:\n",
            "attr:#arrow:transform:rotate(45)\n",
            "measure:#card\n",
            "true,true,true,true\n",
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
