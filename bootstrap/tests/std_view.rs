//! Tests for `std.view` (HTML/SVG parsing, Flexbox/Block CSS parsing, layout solver, hit-testing,
//! 2D/text/SVG paint vertex builder, `std.gpu` offscreen & waveguide AR rendering, and event-driven `std.window`).

use smith::{
    check, emit_gpu_graphics_pipelines, emit_gpu_msl_graphics_pipelines, lower, scalar,
};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "view_parses_html_svg_entities_void_tags_and_rejects_malformed",
        view_parses_html_svg_entities_void_tags_and_rejects_malformed,
    ),
    (
        "view_parses_flexbox_block_css_styles_and_colors",
        view_parses_flexbox_block_css_styles_and_colors,
    ),
    (
        "view_solves_flexbox_row_column_nested_wrapping_and_waveguide_viewport",
        view_solves_flexbox_row_column_nested_wrapping_and_waveguide_viewport,
    ),
    (
        "view_hit_tests_deepest_child_skips_hidden_and_returns_attrs",
        view_hit_tests_deepest_child_skips_hidden_and_returns_attrs,
    ),
    (
        "view_round_trips_std_html_render_layout_and_hit_test",
        view_round_trips_std_html_render_layout_and_hit_test,
    ),
    (
        "view_builds_paint_vertices_for_boxes_borders_text_and_svg",
        view_builds_paint_vertices_for_boxes_borders_text_and_svg,
    ),
    (
        "view_renders_offscreen_html_flexbox_and_svg_pixels",
        view_renders_offscreen_html_flexbox_and_svg_pixels,
    ),
    (
        "view_renders_640x200_monochrome_waveguide_ar_framebuffer",
        view_renders_640x200_monochrome_waveguide_ar_framebuffer,
    ),
    (
        "view_run_window_compiles_and_runs_0fps_idle_event_loop",
        view_run_window_compiles_and_runs_0fps_idle_event_loop,
    ),
    (
        "view_patches_dom_nodes_mutates_and_rerenders",
        view_patches_dom_nodes_mutates_and_rerenders,
    ),
    (
        "view_extracts_declarative_hypermedia_actions",
        view_extracts_declarative_hypermedia_actions,
    ),
    (
        "view_applies_sse_swaps_to_live_dom",
        view_applies_sse_swaps_to_live_dom,
    ),
    (
        "view_with_ui_handles_std_ui_effect_natively_and_renders_pixels",
        view_with_ui_handles_std_ui_effect_natively_and_renders_pixels,
    ),
    (
        "view_morph_and_ui_control_state_ops",
        view_morph_and_ui_control_state_ops,
    ),
    (
        "view_with_ui_handles_history_dialog_and_popover_ops",
        view_with_ui_handles_history_dialog_and_popover_ops,
    ),
    (
        "view_with_ui_handles_timers_storage_and_browser_ops",
        view_with_ui_handles_timers_storage_and_browser_ops,
    ),
];

pub const MACHINE: &[Test] = &[(
    "view_native_matches_evaluator",
    view_native_matches_evaluator,
)];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &e)
        )
    });
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        outcome.status,
        0,
        "status={} stdout={}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout)
    );
    String::from_utf8(outcome.stdout).expect("utf-8 stdout")
}

fn view_parses_html_svg_entities_void_tags_and_rejects_malformed() {
    let source = r##"use std.console (Console, print)
use std.view

fn main() <Console, Alloc> {
  doc = "<!DOCTYPE html><!-- head --><section id=\"main\" data-swap=\"outer\" hx-get=\"/items\"><p>a &lt; b &amp; c &gt; d &quot;e&quot; &#39;f&#39;</p><br><hr><img src=\"/a.png\"><input type=\"text\" name=\"q\"><svg viewBox=\"0 0 40 20\"><rect x=\"0\" y=\"0\" width=\"40\" height=\"20\" fill=\"#000000\"></rect><circle cx=\"10\" cy=\"10\" r=\"5\" /><line x1=\"0\" y1=\"0\" x2=\"10\" y2=\"10\"><path d=\"M0 0 L10 10\"/></svg></section>"
  match view.parse(doc) {
    .ok(root) {
      tag = match view.node_tag(root) {
        .some(t) { t }
        .none { "" }
      }
      id = match view.node_id(root) {
        .some(v) { v }
        .none { "" }
      }
      swap = match view.attr(root, "data-swap") {
        .some(v) { v }
        .none { "" }
      }
      hx = match view.attr(root, "hx-get") {
        .some(v) { v }
        .none { "" }
      }
      print("root:{tag}#{id}:{swap}:{hx}")
      match root {
        .element(el) {
          print("children:{el.children.size}")
          if el.children.size >= 6 {
            match el.children[0] {
              .element(pel) {
                if pel.children.size > 0 {
                  match pel.children[0] {
                    .text(t) { print("ent:{t}") }
                    .element(_) { }
                  }
                }
              }
              .text(_) { }
            }
            match el.children[5] {
              .element(sel) {
                print("svg_children:{sel.children.size}")
              }
              .text(_) { }
            }
          }
        }
        .text(_) { }
      }
    }
    .err(e) { print("unexpected_err:{e}") }
  }

  // Malformed HTML cases
  e1 = match view.parse("<div><span></div>") {
    .ok(_) { "ok" }
    .err(_) { "err" }
  }
  e2 = match view.parse("<div>") {
    .ok(_) { "ok" }
    .err(_) { "err" }
  }
  e3 = match view.parse("</div>") {
    .ok(_) { "ok" }
    .err(_) { "err" }
  }
  e4 = match view.parse("   ") {
    .ok(_) { "ok" }
    .err(_) { "err" }
  }
  print("errs:{e1}:{e2}:{e3}:{e4}")
}
"##;
    let expected = concat!(
        "root:section#main:outer:/items\n",
        "children:6\n",
        "ent:a < b & c > d \"e\" 'f'\n",
        "svg_children:4\n",
        "errs:err:err:err:err\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_parses_flexbox_block_css_styles_and_colors() {
    let source = r##"use std.console (Console, print)
use std.view

fn fmt_color(c: Option[view.Color]) -> str <Alloc> {
  match c {
    .some(v) { "{v.r},{v.g},{v.b},{v.a}" }
    .none { "none" }
  }
}

fn main() <Console, Alloc> {
  s1 = view.parse_style("display: flex; flex-direction: column; justify-content: space-between; align-items: center; flex-grow: 2; flex-shrink: 0.5; gap: 12px; width: 320px; min-height: 40px; max-width: 640px; padding: 4px 8px 12px 16px; margin: 10px 20px; background: #000000; color: #0f8; border-width: 2px; border-color: white; font-size: 20px; opacity: 0.75")
  print("disp:{s1.display}:{s1.flex_direction}:{s1.justify_content}:{s1.align_items}")
  print("flex:{s1.flex_grow}:{s1.flex_shrink}:{s1.gap}")
  print("pad:{s1.padding.top},{s1.padding.right},{s1.padding.bottom},{s1.padding.left}")
  print("mar:{s1.margin.top},{s1.margin.right},{s1.margin.bottom},{s1.margin.left}")
  print("col:bg={fmt_color(s1.background)} fg={fmt_color(s1.color)} bc={fmt_color(s1.border_color)}")
  print("misc:bw={s1.border_width} fs={s1.font_size} op={s1.opacity}")

  s2 = view.parse_style("display: none; padding: 8px; padding-left: 24px; margin: 5px; margin-bottom: 15px; background-color: #112233")
  print("s2:{s2.display}:p={s2.padding.top},{s2.padding.left}:m={s2.margin.top},{s2.margin.bottom}:bg={fmt_color(s2.background)}")
}
"##;
    let expected = concat!(
        "disp:.flex:.column:.space_between:.center\n",
        "flex:2.0:0.5:12.0\n",
        "pad:4.0,8.0,12.0,16.0\n",
        "mar:10.0,20.0,10.0,20.0\n",
        "col:bg=0,0,0,255 fg=0,255,136,255 bc=255,255,255,255\n",
        "misc:bw=2.0 fs=20.0 op=0.75\n",
        "s2:.none:p=8.0,24.0:m=5.0,15.0:bg=17,34,51,255\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_solves_flexbox_row_column_nested_wrapping_and_waveguide_viewport() {
    let source = r##"use std.console (Console, print)
use std.view

fn main() <Console, Alloc> {
  // 1. Flex row: flex-grow + gap + align-items: center
  match view.parse("<div style=\"display: flex; gap: 20px; width: 320px; height: 100px; align-items: center\"><div id=\"a\" style=\"flex-grow: 1; height: 40px\"></div><div id=\"b\" style=\"flex-grow: 2; height: 60px\"></div></div>") {
    .ok(root) {
      b = view.layout(root, 640.0, 200.0)
      if b.children.size >= 2 {
        c0 = b.children[0].rect
        c1 = b.children[1].rect
        print("grow:a={c0.x},{c0.y},{c0.width},{c0.height} b={c1.x},{c1.y},{c1.width},{c1.height}")
      }
    }
    .err(_) { }
  }

  // 2. Flex row: flex-shrink when overflowing
  match view.parse("<div style=\"display: flex; width: 200px\"><div style=\"width: 200px; flex-shrink: 1; height: 20px\"></div><div style=\"width: 200px; flex-shrink: 1; height: 20px\"></div></div>") {
    .ok(root) {
      b = view.layout(root, 640.0, 200.0)
      if b.children.size >= 2 {
        print("shrink:{b.children[0].rect.width},{b.children[1].rect.width}")
      }
    }
    .err(_) { }
  }

  // 3. Waveguide 640x200 viewport: justify-content space-between, center, end + display: none omitted
  match view.parse("<div style=\"display: flex; flex-direction: column; width: 640px; height: 200px\"><div style=\"display: flex; justify-content: space-between; height: 50px\"><div style=\"width: 100px; height: 50px\"></div><div style=\"display: none; width: 100px; height: 50px\"></div><div style=\"width: 100px; height: 50px\"></div></div><div style=\"display: flex; justify-content: center; height: 50px\"><div style=\"width: 200px; height: 50px\"></div></div><div style=\"display: flex; justify-content: end; height: 50px\"><div style=\"width: 140px; height: 50px\"></div></div></div>") {
    .ok(root) {
      b = view.layout(root, 640.0, 200.0)
      if b.children.size >= 3 {
        r0 = b.children[0]
        r1 = b.children[1]
        r2 = b.children[2]
        if r0.children.size >= 2 and r1.children.size >= 1 and r2.children.size >= 1 {
          print("wg:sb={r0.children.size}:{r0.children[0].rect.x},{r0.children[1].rect.x} ctr={r1.children[0].rect.x} end={r2.children[0].rect.x}")
        }
      }
    }
    .err(_) { }
  }

  // 4. Nested flex-in-flex + stretch + text wrapping + inline SVG viewBox sizing
  match view.parse("<div style=\"display: flex; padding: 10px; gap: 10px; width: 320px\"><div style=\"display: flex; flex-direction: column; width: 100px\"><p style=\"font-size: 16px\">Hello world this wraps across lines</p></div><svg viewBox=\"0 0 48 24\"><rect x=\"0\" y=\"0\" width=\"48\" height=\"24\"/></svg></div>") {
    .ok(root) {
      b = view.layout(root, 640.0, 200.0)
      if b.children.size >= 2 {
        col = b.children[0]
        svg_b = b.children[1]
        print("nested:col={col.rect.x},{col.rect.y},{col.rect.width},{col.rect.height} svg={svg_b.rect.x},{svg_b.rect.width}x{svg_b.rect.height}")
      }
    }
    .err(_) { }
  }
}
"##;
    let expected = concat!(
        "grow:a=0.0,30.0,100.0,40.0 b=120.0,20.0,200.0,60.0\n",
        "shrink:100.0,100.0\n",
        "wg:sb=2:0.0,540.0 ctr=220.0 end=500.0\n",
        "nested:col=10.0,10.0,100.0,100.0 svg=120.0,48.0x24.0\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_hit_tests_deepest_child_skips_hidden_and_returns_attrs() {
    let source = r##"use std.console (Console, print)
use std.view

fn show_hit(box: view.LayoutBox, x: f32, y: f32) -> str <Alloc> {
  match view.hit_test(box, x, y) {
    .none { "miss" }
    .some(h) {
      act = match view.hit_attr(h, "data-smith-click") {
        .some(v) { v }
        .none {
          match view.hit_attr(h, "data-on-click") {
            .some(v) { v }
            .none { "-" }
          }
        }
      }
      "{h.tag}#{h.id}:{act}"
    }
  }
}

fn main() <Console, Alloc> {
  html = "<div id=\"outer\" style=\"display: flex; padding: 10px; gap: 10px; width: 300px; height: 80px\"><button id=\"save\" data-smith-click=\"/save\" style=\"width: 80px; height: 40px\">Save</button><button id=\"ghost\" data-on-click=\"/ghost\" style=\"display: none; width: 80px; height: 40px\">Hidden</button><a id=\"more\" href=\"/more\" data-on-click=\"/open\" style=\"width: 80px; height: 40px\">More</a></div>"
  match view.parse(html) {
    .ok(root) {
      b = view.layout(root, 640.0, 200.0)
      // Inside first button (including over its text child -> deepest element is button)
      print("h1:{show_hit(b, 20.0, 20.0)}")
      // In gap between buttons -> hits outer container
      print("h2:{show_hit(b, 95.0, 20.0)}")
      // Inside second visible child (since hidden button was skipped, starts at x=100)
      print("h3:{show_hit(b, 110.0, 20.0)}")
      // Outside viewport / root bounds -> miss
      print("h4:{show_hit(b, 400.0, 20.0)}")
    }
    .err(_) { }
  }
}
"##;
    let expected = concat!(
        "h1:button#save:/save\n",
        "h2:div#outer:-\n",
        "h3:a#more:/open\n",
        "h4:miss\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_round_trips_std_html_render_layout_and_hit_test() {
    let source = r##"use std.console (Console, print)
use std.html (a, attr as html_attr, button, div, h1, link, p, rect, render, svg, text)
use std.view

fn main() <Console, Alloc> {
  page = render() {
    div(id: "hud") {
      h1 { text("Smith HUD") }
      p { text("Safe & Fast") }
      a(href: link("/docs"), id: "docs") { text("Docs") }
      button(id: "go", attrs: [html_attr("data-smith-click", "/run"), html_attr("data-swap", "inner")]) {
        text("Run")
      }
      svg(view_box: "0 0 32 32") {
        rect(x: "0", y: "0", width: "32", height: "32", fill: "#00ff00")
      }
    }
  }
  match view.parse("{page}") {
    .ok(root) {
      b = view.layout(root, 640.0, 200.0)
      print("tree:{b.tag}#{b.id}:{b.children.size}")
      if b.children.size >= 5 {
        btn_r = b.children[3].rect
        svg_r = b.children[4].rect
        print("svg:{svg_r.width}x{svg_r.height}")
        match view.hit_test(b, btn_r.x + 2.0, btn_r.y + 2.0) {
          .some(h) {
            clk = match view.hit_attr(h, "data-smith-click") {
              .some(v) { v }
              .none { "" }
            }
            swp = match view.hit_attr(h, "data-swap") {
              .some(v) { v }
              .none { "" }
            }
            print("hit:{h.tag}#{h.id}:{clk}:{swp}")
          }
          .none { print("hit:miss") }
        }
      }
    }
    .err(e) { print("err:{e}") }
  }
}
"##;
    let expected = concat!(
        "tree:div#hud:5\n",
        "svg:32.0x32.0\n",
        "hit:button#go:/run:inner\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_native_matches_evaluator() {
    let source = r#"use std.console (Console, print)
use std.view

fn main() <Console, Alloc> {
  html = "<div id=\"root\" style=\"display: flex; gap: 10px; width: 300px\"><button id=\"ok\" data-smith-click=\"/ok\" style=\"flex-grow: 1; height: 32px\">OK &amp; Go</button><svg width=\"24\" height=\"24\"><rect x=\"0\" y=\"0\" width=\"24\" height=\"24\"/></svg></div>"
  match view.parse(html) {
    .ok(root) {
      b = view.layout(root, 640.0, 200.0)
      print("root:{b.rect.width}x{b.rect.height}")
      match view.hit_test(b, 50.0, 10.0) {
        .some(h) {
          c = match view.hit_attr(h, "data-smith-click") {
            .some(v) { v }
            .none { "" }
          }
          print("hit:{h.tag}#{h.id}:{c}")
        }
        .none { print("miss") }
      }
    }
    .err(e) { print("err:{e}") }
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &e)
        )
    });
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&outcome.stdout),
        "root:300.0x32.0\nhit:button#ok:/ok\n"
    );
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}

fn view_builds_paint_vertices_for_boxes_borders_text_and_svg() {
    let source = r##"use std.console (Console, print)
use std.view

fn check_verts(vs: List[view.PaintVertex]) -> (Nat, bool) {
  mut in_bounds = true
  loop v in vs {
    if v.pos.x < -1.01 or v.pos.x > 1.01 or v.pos.y < -1.01 or v.pos.y > 1.01 {
      in_bounds = false
    }
  }
  (vs.size, in_bounds and vs.size % 3 == 0)
}

fn main() <Console, Alloc> {
  // 1. Background + 4-edge border (1 quad + 4 border quads = 5 quads = 30 verts)
  match view.parse("<div style=\"width: 80px; height: 40px; background: #ff0000; border-width: 2px; border-color: #ffffff\"></div>") {
    .ok(root) {
      b = view.layout(root, 160.0, 80.0)
      (n, ok) = check_verts(view.build_paint_vertices(b, 160.0, 80.0))
      print("box:{n}:{ok}")
    }
    .err(_) { }
  }

  // 2. Transparent/opacity=0 skipped
  match view.parse("<div style=\"width: 80px; height: 40px; background: #ff0000; opacity: 0\"></div>") {
    .ok(root) {
      b = view.layout(root, 160.0, 80.0)
      (n, ok) = check_verts(view.build_paint_vertices(b, 160.0, 80.0))
      print("op0:{n}:{ok}")
    }
    .err(_) { }
  }

  // 3. Text glyphs (5x7 bitmap font)
  match view.parse("<p style=\"color: #00ff00; font-size: 16px; width: 120px\">HI 42</p>") {
    .ok(root) {
      b = view.layout(root, 160.0, 80.0)
      (n, ok) = check_verts(view.build_paint_vertices(b, 160.0, 80.0))
      print("txt:{n > 0}:{ok}")
    }
    .err(_) { }
  }

  // 4. Inline <svg> with rect, circle, line, path (M/L/H/V/Z), viewBox, and translate/scale
  match view.parse("<svg width=\"80\" height=\"80\" viewBox=\"0 0 40 40\"><g transform=\"translate(4, 4) scale(0.5)\"><rect x=\"0\" y=\"0\" width=\"20\" height=\"20\" fill=\"#00ff00\"/><circle cx=\"15\" cy=\"15\" r=\"6\" fill=\"#ffffff\"/><line x1=\"0\" y1=\"0\" x2=\"20\" y2=\"20\" stroke=\"#ff0000\" stroke-width=\"2\"/><path d=\"M2 2 L18 2 V18 H2 Z\" fill=\"#0000ff\" stroke=\"#ffffff\" stroke-width=\"1\"/></g></svg>") {
    .ok(root) {
      b = view.layout(root, 160.0, 80.0)
      (n, ok) = check_verts(view.build_paint_vertices(b, 160.0, 80.0))
      print("svg:{n > 60}:{ok}")
    }
    .err(_) { }
  }

  // 5. Monochrome waveguide mode: True Black #000000 emits 0 quads, bright color maps to green
  match view.parse("<div style=\"width: 100px; height: 40px; background: #000000\"><div style=\"width: 20px; height: 20px; background: #ffffff\"></div></div>") {
    .ok(root) {
      b = view.layout(root, 100.0, 40.0)
      vs = view.build_paint_vertices(b, 100.0, 40.0, monochrome: true)
      is_green = if vs.size == 6 {
        c = vs[0].color
        c.x == 0.0 and c.y > 0.99 and c.z == 0.0 and c.w > 0.99
      } else {
        false
      }
      print("mono:{vs.size}:{is_green}")
    }
    .err(_) { }
  }
}
"##;
    let expected = concat!(
        "box:30:true\n",
        "op0:0:true\n",
        "txt:true:true\n",
        "svg:true:true\n",
        "mono:6:true\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_renders_offscreen_html_flexbox_and_svg_pixels() {
    let source = r##"use std.console (Console, print)
use std.gpu
use std.view

fn main() <Console, Alloc> {
  html = "<div style=\"display: flex; width: 64px; height: 32px; padding: 4px; gap: 4px; background: #204080\"><div style=\"width: 24px; height: 24px; background: #ff0000\"></div><svg width=\"24\" height=\"24\" viewBox=\"0 0 24 24\"><rect x=\"2\" y=\"2\" width=\"20\" height=\"20\" fill=\"#00ff00\"/></svg></div>"
  res = gpu.cpu() {
    view.render_html_offscreen[48, 96](html)
  }
  match res {
    .ok(fb) {
      // Inside card padding (row 2, col 2): card background #204080 (r~0.125, g~0.25, b~0.5)
      p_card = fb[2, 2]
      card_ok = p_card.x > 0.1 and p_card.y > 0.2 and p_card.z > 0.45
      // Inside red flex item (row 12, col 12): #ff0000
      p_red = fb[12, 12]
      red_ok = p_red.x > 0.99 and p_red.y < 0.01 and p_red.z < 0.01
      // Inside inline <svg> green rect (row 14, col 42): #00ff00
      p_svg = fb[14, 42]
      svg_ok = p_svg.x < 0.01 and p_svg.y > 0.99 and p_svg.z < 0.01
      // Outside the card (row 40, col 80): True Black #000000 clear
      p_out = fb[40, 80]
      out_black = p_out.x == 0.0 and p_out.y == 0.0 and p_out.z == 0.0 and p_out.w == 1.0
      print("px:{card_ok}:{red_ok}:{svg_ok}:{out_black}")
    }
    .err(e) { print("err:{e}") }
  }
}
"##;
    assert_eq!(eval_stdout(source), "px:true:true:true:true\n");
}

fn view_renders_640x200_monochrome_waveguide_ar_framebuffer() {
    let source = r##"use std.console (Console, print)
use std.gpu
use std.view

fn main() <Console, Alloc> {
  html = "<div style=\"display: flex; width: 640px; height: 200px; background: #000000; padding: 10px; gap: 12px\"><div style=\"width: 60px; height: 24px; background: #ffffff\"></div><svg width=\"24\" height=\"24\" viewBox=\"0 0 24 24\"><path d=\"M2 2 L22 2 L22 22 L2 22 Z\" fill=\"#ffffff\"/></svg></div>"
  res = gpu.cpu() {
    view.render_waveguide[200, 640](html)
  }
  match res {
    .ok(fb) {
      // Background region (row 150, col 500): True Black #000000 (transparent on optical waveguide)
      bg = fb[150, 500]
      bg_true_black = bg.x == 0.0 and bg.y == 0.0 and bg.z == 0.0 and bg.w == 1.0
      // Inside HUD white badge (row 20, col 30): monochrome green (r==0, g>0.99, b==0)
      fg = fb[20, 30]
      fg_mono = fg.x == 0.0 and fg.y > 0.99 and fg.z == 0.0 and fg.w == 1.0
      // Inside inline <svg> path (row 20, col 90): monochrome green (r==0, g>0.99, b==0)
      sg = fb[20, 90]
      svg_mono = sg.x == 0.0 and sg.y > 0.99 and sg.z == 0.0 and sg.w == 1.0
      print("wg640x200:{bg_true_black}:{fg_mono}:{svg_mono}")
    }
    .err(e) { print("err:{e}") }
  }
}
"##;
    assert_eq!(eval_stdout(source), "wg640x200:true:true:true\n");
}

fn view_run_window_compiles_and_runs_0fps_idle_event_loop() {
    // 1. Native `run_window` program typechecks, lowers, and emits both SPIR-V and MSL shaders.
    let native_src = r##"use std.window (Window)
use std.view

fn handle_hit(h: view.Hit) -> Option[str] <Alloc> {
  if h.id == "btn" {
    .some("<div style=\"width: 120px; height: 40px; background: #00ff00\">Done</div>")
  } else {
    .none
  }
}

fn main() <Window, Gpu, Alloc, Diverge> {
  _ = view.run_window(
    "Smith View",
    640,
    200,
    "<div style=\"width: 640px; height: 200px; background: #000000\"><button id=\"btn\" style=\"width: 100px; height: 40px; background: #ffffff\">Go</button></div>",
    handle_hit,
    monochrome: true,
  )
}
"##;
    check(native_src.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "run_window check failed:\n{}",
            smith::diag::render("win.smith", native_src.as_bytes(), &e)
        )
    });
    let prog = lower(native_src.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "run_window lower failed:\n{}",
            smith::diag::render("win.smith", native_src.as_bytes(), &e)
        )
    });
    // Default stubs return `.close`, so the evaluator exits cleanly with status 0.
    let out = scalar::run(&scalar::passes(&prog));
    assert_eq!(out.status, 0);

    let spirv = emit_gpu_graphics_pipelines(native_src.as_bytes())
        .unwrap_or_else(|e| panic!("SPIR-V emission failed: {e:?}"));
    assert!(
        !spirv.is_empty(),
        "run_window must emit a SPIR-V graphics pipeline"
    );
    let msl = emit_gpu_msl_graphics_pipelines(native_src.as_bytes())
        .unwrap_or_else(|e| panic!("MSL emission failed: {e:?}"));
    assert!(
        !msl.is_empty(),
        "run_window must emit an MSL graphics pipeline"
    );

    // 2. Scripted `Window` handler verifies 0-FPS idle behavior:
    //    - `.redraw` renders without requesting another redraw.
    //    - click hitting `#btn` triggers `on_hit` -> 1 `request_redraw`.
    //    - click missing `#btn` -> 0 `request_redraw`.
    //    - `.resize` -> 1 `request_redraw`.
    //    - `.key_down(.escape)` -> exits cleanly.
    let scripted_src = r##"use std.console (Console, print)
use std.gpu
use std.window (Button, Event, Key, Point, PointerButton, Size, Win, Window)
use std.window
use std.view

fn on_click(h: view.Hit) -> Option[str] <Alloc> {
  if h.id == "btn" {
    .some("<div style=\"width: 100px; height: 40px; background: #00ff00\">OK</div>")
  } else {
    .none
  }
}

fn main() <Console, Alloc, Diverge> {
  mut step: Nat = 0
  mut renders: Nat = 0
  mut redraw_reqs: Nat = 0
  gpu.cpu() {
    Window(
      create: fn(_t, _w, _h) { window.handle(1) },
      close: fn(_w) {},
      next_event: fn(_w: mut Win) -> Event {
        cur = step
        if cur < 100 { step = cur + 1 }
        if cur == 0 {
          Event.redraw
        } else if cur == 1 {
          Event.pointer_move(Point(x: 20.0, y: 20.0))
        } else if cur == 2 {
          Event.pointer_button(PointerButton(button: Button.left, pressed: true))
        } else if cur == 3 {
          Event.redraw
        } else if cur == 4 {
          Event.pointer_move(Point(x: 200.0, y: 150.0))
        } else if cur == 5 {
          Event.pointer_button(PointerButton(button: Button.left, pressed: true))
        } else if cur == 6 {
          Event.resize(Size(width: 320, height: 120))
        } else if cur == 7 {
          Event.redraw
        } else {
          Event.key_down(Key.escape)
        }
      },
      request_redraw: fn(_w: mut Win) {
        r = redraw_reqs
        if r < 100 { redraw_reqs = r + 1 }
      },
      render: fn(_w: mut Win, _b) {
        n = renders
        if n < 100 { renders = n + 1 }
      },
      body: {
        _ = view.run_window(
          "IdleTest",
          300,
          200,
          "<div style=\"width: 300px; height: 200px\"><button id=\"btn\" style=\"width: 80px; height: 40px\">Go</button></div>",
          on_click,
        )
      },
    )
  }
  print("idle:renders={renders}:reqs={redraw_reqs}")
}
"##;
    assert_eq!(eval_stdout(scripted_src), "idle:renders=3:reqs=2\n");
}

fn view_patches_dom_nodes_mutates_and_rerenders() {
    let source = r##"use std.console (Console, print)
use std.gpu
use std.view

fn first_child_text(n: view.Node) -> str {
  match n {
    .text(t) { t }
    .element(el) {
      if el.children.size > 0 {
        match el.children[0] {
          .text(t) { t }
          .element(c) { c.tag }
        }
      } else {
        ""
      }
    }
  }
}

fn describe_id(n: view.Node, id: str, depth: Nat) -> str <Alloc>
  decreases depth
{
  if depth == 0 {
    return "missing"
  }
  match n {
    .text(_) { "missing" }
    .element(el) {
      match view.element_attr(el, "id") {
        .some(v) {
          if v == id {
            txt = first_child_text(n)
            cls = match view.element_attr(el, "class") {
              .some(c) { c }
              .none { "" }
            }
            st = match view.element_attr(el, "data-state") {
              .some(s) { s }
              .none { "" }
            }
            return "{el.tag}:{txt}:{cls}:{st}:{el.children.size}"
          }
        }
        .none { }
      }
      loop i in 0..el.children.size {
        sub = describe_id(el.children[i], id, depth - 1)
        if sub != "missing" {
          return sub
        }
      }
      "missing"
    }
  }
}

fn unwrap_node(res: take Result[view.Node, view.ParseError]) -> view.Node {
  match res {
    .ok(n) { n }
    .err(_) { .text("") }
  }
}

fn main() <Console, Alloc> {
  // 1. parse_swap_mode
  print("modes:{view.parse_swap_mode("innerHTML")}:{view.parse_swap_mode("outerHTML")}:{view.parse_swap_mode("beforeend")}:{view.parse_swap_mode("afterbegin")}:{view.parse_swap_mode("delete")}:{view.parse_swap_mode("outer")}")

  html = "<div id=\"root\" style=\"display: flex; width: 48px; height: 24px\"><div id=\"box\" class=\"card\" style=\"width: 24px; height: 24px; background: #ff0000\"><span id=\"lbl\">Old</span></div><ul id=\"list\"><li id=\"m\">Mid</li></ul><div id=\"gone\">Bye</div></div>"
  match view.parse(html) {
    .ok(root) {
      // 2. inner_html, before_end, after_begin, delete, outer_html
      d1 = unwrap_node(view.patch_node(root, "#lbl", .inner_html, "New"))
      d2 = unwrap_node(view.patch_node(d1, "list", .before_end, "<li>End</li>"))
      d3 = unwrap_node(view.patch_node(d2, "#list", .after_begin, "<li>Start</li>"))
      d4 = unwrap_node(view.patch_node(d3, "#gone", .delete, ""))
      d5 = unwrap_node(
        view.patch_node(d4, "#box", .outer_html, "<section id=\"box\" class=\"card\" style=\"width: 24px; height: 24px; background: #00ff00\"><span id=\"lbl\">Swapped</span></section>"),
      )

      // 3. Pure DOM mutation helpers
      d6 = view.set_node_text(d5, "#lbl", "Mutated")
      d7 = view.set_node_attr(d6, "#box", "data-state", "ready")
      d8 = view.add_node_class(d7, "#box", "active")
      d9 = view.add_node_class(d8, "#box", "active")
      d10 = view.remove_node_class(d9, "#box", "card")

      print("box:{describe_id(d10, "box", 32)}")
      print("lbl:{describe_id(d10, "lbl", 32)}")
      print("list:{describe_id(d10, "list", 32)}")
      print("gone:{describe_id(d10, "gone", 32)}")

      // 4. Malformed fragment returns ParseError
      bad = match view.patch_node(d10, "#lbl", .inner_html, "<div><span></div>") {
        .ok(_) { "ok" }
        .err(_) { "err" }
      }
      print("bad:{bad}")

      // 5. Re-layout and re-render patched DOM -> #box is now green (#00ff00)
      fb = gpu.cpu() {
        b = view.layout(d10, 48.0, 24.0)
        view.render_offscreen[24, 48](b)
      }
      px = fb[10, 10]
      green_ok = px.x < 0.01 and px.y > 0.99 and px.z < 0.01
      print("render:{green_ok}")
    }
    .err(_) { }
  }
}
"##;
    let expected = concat!(
        "modes:.inner_html:.outer_html:.before_end:.after_begin:.delete:.outer_html\n",
        "box:section:span:active:ready:1\n",
        "lbl:span:Mutated:::1\n",
        "list:ul:li:::3\n",
        "gone:missing\n",
        "bad:err\n",
        "render:true\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_extracts_declarative_hypermedia_actions() {
    let source = r##"use std.console (Console, print)
use std.html (button, div, render, text)
use std.ui
use std.view

fn fmt_action(box: view.LayoutBox, x: f32, y: f32) -> str <Alloc> {
  match view.hit_test(box, x, y) {
    .none { "miss" }
    .some(h) {
      match view.extract_action(h) {
        .none { "none" }
        .some(spec) {
          kind = match spec.action {
            .get(u) { "get:{u}" }
            .post(u) { "post:{u}" }
            .client_event(pair) {
              (ev, arg) = pair
              "ev:{ev}:{arg}"
            }
            .navigate(u) { "nav:{u}" }
          }
          "{kind}@{spec.target}:{spec.swap}"
        }
      }
    }
  }
}

fn main() <Console, Alloc> {
  html = "<div style=\"display: flex; width: 360px; height: 40px\"><button id=\"b1\" data-smith-click=\"toggle\" data-smith-arg=\"42\" data-target=\"#out\" data-swap=\"outerHTML\" style=\"width: 60px; height: 40px\">1</button><button id=\"b2\" data-on-click=\"post:/save\" data-target=\"#card\" data-swap=\"beforeend\" style=\"width: 60px; height: 40px\">2</button><button id=\"b3\" hx-post=\"/hx/p\" hx-swap=\"afterbegin\" style=\"width: 60px; height: 40px\">3</button><button id=\"b4\" data-hx-get=\"/hx/g\" data-hx-target=\"#feed\" style=\"width: 60px; height: 40px\">4</button><a id=\"b5\" href=\"/docs\" style=\"width: 60px; height: 40px\">5</a><div id=\"b6\" style=\"width: 60px; height: 40px\">6</div></div>"
  match view.parse(html) {
    .ok(root) {
      b = view.layout(root, 360.0, 40.0)
      print("1:{fmt_action(b, 30.0, 20.0)}")
      print("2:{fmt_action(b, 90.0, 20.0)}")
      print("3:{fmt_action(b, 150.0, 20.0)}")
      print("4:{fmt_action(b, 210.0, 20.0)}")
      print("5:{fmt_action(b, 270.0, 20.0)}")
      print("6:{fmt_action(b, 330.0, 20.0)}")
    }
    .err(_) { }
  }

  // Round-trip with std.ui declarative helpers
  ui_doc = render() {
    div(id: "bar") {
      button(id: "ui-btn") {
        ui.post("/items/add", swap: "outer", target: "#items")
        text("Add")
      }
    }
  }
  match view.parse("{ui_doc}") {
    .ok(root) {
      b = view.layout(root, 200.0, 80.0)
      if b.children.size > 0 {
        r = b.children[0].rect
        print("ui:{fmt_action(b, r.x + 2.0, r.y + 2.0)}")
      }
    }
    .err(_) { }
  }
}
"##;
    let expected = concat!(
        "1:ev:toggle:42@#out:.outer_html\n",
        "2:post:/save@#card:.before_end\n",
        "3:post:/hx/p@b3:.after_begin\n",
        "4:get:/hx/g@#feed:.inner_html\n",
        "5:nav:/docs@b5:.inner_html\n",
        "6:none\n",
        "ui:post:/items/add@#items:.outer_html\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn view_applies_sse_swaps_to_live_dom() {
    let source = r##"use std.console (Console, print)
use std.view

fn unwrap_node(res: take Result[view.Node, view.ParseError]) -> view.Node {
  match res {
    .ok(n) { n }
    .err(_) { .text("") }
  }
}

fn main() <Console, Alloc> {
  html = "<div id=\"app\" style=\"width: 200px\"><ul id=\"feed\" data-sse-swap=\"tick\" hx-swap=\"beforeend\"><li>One</li></ul><div id=\"card\" data-sse=\"/events\" data-sse-event=\"card\" data-swap=\"outer\">Old</div><div id=\"status\">Idle</div></div>"
  match view.parse(html) {
    .ok(root) {
      s1 = unwrap_node(view.apply_sse_swap(root, "tick", "<li>Two</li>"))
      s2 = unwrap_node(view.apply_sse_swap(s1, "card", "<section id=\"card\">Updated</section>"))
      s3 = unwrap_node(view.apply_sse_swap(s2, "status", "<span>Live</span>"))
      b = view.layout(s3, 200.0, 200.0)
      if b.children.size >= 3 {
        feed_n = b.children[0].children.size
        card_tag = b.children[1].tag
        status_child_tag = if b.children[2].children.size > 0 { b.children[2].children[0].tag } else { "" }
        print("sse:feed={feed_n}:card={card_tag}:status={status_child_tag}")
      }
    }
    .err(_) { }
  }
}
"##;
    assert_eq!(eval_stdout(source), "sse:feed=2:card=section:status=span\n");
}

fn view_with_ui_handles_std_ui_effect_natively_and_renders_pixels() {
    let source = r##"use std.console (Console, print)
use std.gpu
use std.ui (Ui)
use std.ui
use std.view

fn client_update() -> str <Ui> {
  ui.render("<div id=\"hud\" style=\"display: flex; width: 48px; height: 24px; background: #000000\"><div id=\"tile\" style=\"width: 24px; height: 24px; background: #ff0000\"></div><div id=\"slot\" style=\"width: 24px; height: 24px\"></div></div>")
  ui.set_attr("#tile", "style", "width: 24px; height: 24px; background: #00ff00")
  ui.swap("#slot", .inner, "<div style=\"width: 24px; height: 24px; background: #0000ff\"></div>")
  "updated"
}

fn main() <Console, Alloc> {
  seed = match view.parse("<div></div>") {
    .ok(n) { n }
    .err(_) { .text("") }
  }
  (doc, tag) = view.with_ui(seed) { client_update() }
  fb = gpu.cpu() {
    b = view.layout(doc, 48.0, 24.0)
    view.render_offscreen[24, 48](b)
  }
  left = fb[12, 12]
  right = fb[12, 36]
  left_green = left.x < 0.01 and left.y > 0.99 and left.z < 0.01
  right_blue = right.x < 0.01 and right.y < 0.01 and right.z > 0.99
  print("ui:{tag}:{left_green}:{right_blue}")
}
"##;
    assert_eq!(eval_stdout(source), "ui:updated:true:true\n");
}

fn view_morph_and_ui_control_state_ops() {
    let source = r##"use std.console (Console, print)
use std.ui (Ui)
use std.ui
use std.view

fn run_ops() -> str <Ui, Alloc> {
  ui.render("<div id=\"root\"><input id=\"q\" value=\"init\" checked=\"true\"/><details id=\"det\" open=\"\">Old</details></div>")
  ui.swap("#det", .outer_morph, "<details id=\"det\">New</details>")
  v1 = ui.get_value("#q")
  c1 = ui.get_checked("#q")
  ui.set_value("#q", "done")
  ui.set_checked("#q", false)
  v2 = ui.get_value("#q")
  c2 = ui.get_checked("#q")
  "{v1}:{c1}:{v2}:{c2}"
}

fn has_open_on_det(node: view.Node) -> bool {
  match node {
    .element(el) {
      loop c in el.children {
        match c {
          .element(cel) {
            match view.attr(c, "id") {
              .some(id) {
                if id == "det" {
                  return match view.attr(c, "open") {
                    .some(_) { true }
                    .none { false }
                  }
                }
              }
              .none { }
            }
          }
          .text(_) { }
        }
      }
      false
    }
    .text(_) { false }
  }
}

fn main() <Console, Alloc> {
  seed = match view.parse("<div></div>") {
    .ok(n) { n }
    .err(_) { .text("") }
  }
  (doc, res) = view.with_ui(seed) { run_ops() }
  kept_open = has_open_on_det(doc)
  m_mode = view.parse_swap_mode("morph")
  om_mode = view.parse_swap_mode("outerMorph")
  print("{res}:open={kept_open}:{m_mode}:{om_mode}")
}
"##;
    assert_eq!(
        eval_stdout(source),
        "init:true:done:false:open=true:.morph:.outer_morph\n"
    );
}

fn view_with_ui_handles_history_dialog_and_popover_ops() {
    let source = r##"use std.console (Console, print)
use std.ui (Ui)
use std.ui
use std.view

fn has_attr_on(node: view.Node, target_id: str, attr_name: str) -> bool {
  match node {
    .element(el) {
      loop c in el.children {
        match c {
          .element(_) {
            match view.attr(c, "id") {
              .some(id) {
                if id == target_id {
                  return match view.attr(c, attr_name) {
                    .some(_) { true }
                    .none { false }
                  }
                }
              }
              .none { }
            }
          }
          .text(_) { }
        }
      }
      false
    }
    .text(_) { false }
  }
}

fn run_shell_ops() -> str <Ui, Alloc> {
  ui.render("<div id=\"root\"><dialog id=\"dlg\">Modal</dialog><div id=\"pop\">Menu</div></div>")
  l0 = ui.location()
  ui.push_url("/tasks")
  l1 = ui.location()
  ui.replace_url("/tasks?filter=open")
  l2 = ui.location()
  ui.focus("#dlg")
  ui.blur("#dlg")
  ui.scroll_into_view("#pop")
  ui.show_modal("#dlg")
  ui.show_popover("#pop")
  ui.hide_popover("#pop")
  ui.toggle_popover("#pop")
  "{l0}|{l1}|{l2}"
}

fn main() <Console, Alloc> {
  seed = match view.parse("<div></div>") {
    .ok(n) { n }
    .err(_) { .text("") }
  }
  (doc, locs) = view.with_ui(seed) { run_shell_ops() }
  dlg_open = has_attr_on(doc, "dlg", "open")
  pop_open = has_attr_on(doc, "pop", "data-popover-open")
  (doc2, _) = view.with_ui(doc) {
    ui.close_dialog("#dlg")
    ui.toggle_popover("#pop")
  }
  dlg_after = has_attr_on(doc2, "dlg", "open")
  pop_after = has_attr_on(doc2, "pop", "data-popover-open")
  print("{locs}:{dlg_open}:{pop_open}:{dlg_after}:{pop_after}")
}
"##;
    assert_eq!(
        eval_stdout(source),
        "/|/tasks|/tasks?filter=open:true:true:false:false\n"
    );
}

fn view_with_ui_handles_timers_storage_and_browser_ops() {
    let source = r##"use std.console (Console, print)
use std.ui (Ui)
use std.ui
use std.view

fn run_browser_ops() -> str <Ui, Alloc> {
  t1 = ui.set_timeout(250, "dismiss_toast", "")
  t2 = ui.set_timeout(500, "reconnect", "\{\}")
  ui.clear_timeout(t1)
  f1 = ui.request_animation_frame("tick", "")
  ui.cancel_animation_frame(f1)
  s0 = match ui.storage_get("theme") {
    .some(v) { v }
    .none { "none" }
  }
  ui.storage_set("theme", "dark")
  s1 = match ui.storage_get("theme") {
    .some(v) { v }
    .none { "none" }
  }
  ui.storage_remove("theme")
  s2 = match ui.storage_get("theme") {
    .some(v) { v }
    .none { "none" }
  }
  ui.idb_set("queue", "k1", "v1", "on_idb")
  ui.idb_get("queue", "k1", "on_idb")
  ui.idb_list("queue", "on_idb")
  ui.idb_delete("queue", "k1", "on_idb")
  ui.webauthn_create("\{\}", "on_reg")
  ui.webauthn_get("\{\}", "on_auth")
  ui.clipboard_write("copied")
  online = ui.is_online()
  "{t1},{t2},{f1}|{s0}|{s1}|{s2}|{online}"
}

fn main() <Console, Alloc> {
  seed = match view.parse("<div></div>") {
    .ok(n) { n }
    .err(_) { .text("") }
  }
  (_, summary) = view.with_ui(seed) { run_browser_ops() }
  print("{summary}")
}
"##;
    assert_eq!(eval_stdout(source), "1,2,1|none|dark|none|true\n");
}



