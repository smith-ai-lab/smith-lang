//! `std.ui`: declarative hypermedia and spatial helpers built on `std.html`,
//! and the client `Ui` algebraic effect with its in-memory `capture` handler.

use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "ui_capture_records_render_swap_and_set_attr_in_order",
        ui_capture_records_render_swap_and_set_attr_in_order,
    ),
    (
        "ui_hypermedia_helpers_emit_expected_data_attributes",
        ui_hypermedia_helpers_emit_expected_data_attributes,
    ),
    (
        "ui_anchor_emits_xr_attributes_with_defaults_and_custom_coords",
        ui_anchor_emits_xr_attributes_with_defaults_and_custom_coords,
    ),
    (
        "ui_helpers_escape_attribute_values_and_ignore_calls_after_children",
        ui_helpers_escape_attribute_values_and_ignore_calls_after_children,
    ),
    (
        "ui_programs_compile_for_every_target_including_wasm",
        ui_programs_compile_for_every_target_including_wasm,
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
use std.ui (SetAttrOp, SwapMode, SwapOp, Ui, UiOp, capture, render, set_attr, swap)

fn update_hud(heading: str) <Ui> {
  render("<main>Ready</main>")
  swap("#list", .inner, "<li>One</li>")
  swap("#card", .outer, "<article>Two</article>")
  swap("#log", .before_end, "<p>Three</p>")
  swap("#feed", .after_begin, "<p>Four</p>")
  swap("#banner", .delete, "")
  set_attr("#arrow", "transform", heading)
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
    }
  }
  if ops.size == 7 {
    eq_render = ops[0] == UiOp.render("<main>Ready</main>")
    eq_swap = ops[1] == UiOp.swap(SwapOp(target: "#list", mode: .inner, html: "<li>One</li>"))
    eq_attr = ops[6] == UiOp.set_attr(SetAttrOp(target: "#arrow", name: "transform", value: "rotate(45)"))
    print("{eq_render},{eq_swap},{eq_attr}")
  }
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "7\n",
            "render:<main>Ready</main>\n",
            "swap:#list:inner:<li>One</li>\n",
            "swap:#card:outer:<article>Two</article>\n",
            "swap:#log:before_end:<p>Three</p>\n",
            "swap:#feed:after_begin:<p>Four</p>\n",
            "swap:#banner:delete:\n",
            "attr:#arrow:transform:rotate(45)\n",
            "true,true,true\n",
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

fn ui_anchor_emits_xr_attributes_with_defaults_and_custom_coords() {
    let source = r##"use std.console (Console, print)
use std.html (article, div, render, text)
use std.ui

fn main() <Console, Alloc> {
  p1 = render() {
    div(class: "hud-card") {
      ui.anchor(.hud)
      text("Compass")
    }
  }
  p2 = render() {
    article(class: "note") {
      ui.anchor(.world, x: 1.25, y: -0.5, z: -2.0)
      text("Pinned")
    }
  }
  print("{p1}")
  print("{p2}")
}
"##;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "<div class=\"hud-card\" data-xr-anchor=\"hud\" data-xr-pos=\"0.0 0.0 -1.5\">Compass</div>\n",
            "<article class=\"note\" data-xr-anchor=\"world\" data-xr-pos=\"1.25 -0.5 -2.0\">Pinned</article>\n",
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

fn ui_programs_compile_for_every_target_including_wasm() {
    let source = r##"use std.html (Html, button, div, render, text)
use std.ui

fn page() -> Html <Alloc> {
  render() {
    div(class: "panel") {
      ui.anchor(.hud, x: 0.0, y: 0.1, z: -1.5)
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
  ui.swap("#status", .inner, "<span>done</span>")
  ui.set_attr("#compass", "data-heading", "90")
}

fn main() <Alloc> {
  html_out = page()
  ops = ui.capture {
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
