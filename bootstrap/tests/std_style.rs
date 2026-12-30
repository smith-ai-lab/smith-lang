//! Tests for `std.style` (typed `Style`, typed CSS variable tokens, readable atomic class names,
//! deduplicated content-hashed CSS emission, strict-CSP `std.html` integration, and `std.view` resolution).

use smith::{check, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "style_rejects_mismatched_token_types_at_compile_time",
        style_rejects_mismatched_token_types_at_compile_time,
    ),
    (
        "style_emits_readable_atomic_classes_variants_tokens_and_escapes",
        style_emits_readable_atomic_classes_variants_tokens_and_escapes,
    ),
    (
        "style_deduplicates_across_components_and_hashes_deterministically",
        style_deduplicates_across_components_and_hashes_deterministically,
    ),
    (
        "style_supports_layer_prefix_and_custom_attribute_modes",
        style_supports_layer_prefix_and_custom_attribute_modes,
    ),
    (
        "style_renders_strict_csp_html_with_zero_inline_styles",
        style_renders_strict_csp_html_with_zero_inline_styles,
    ),
    (
        "style_resolves_concrete_light_and_dark_values_for_std_view",
        style_resolves_concrete_light_and_dark_values_for_std_view,
    ),
];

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

fn style_rejects_mismatched_token_types_at_compile_time() {
    let length_as_bg = r##"use std.style (Style, css_length, px)

fn main() {
  space_md = css_length("--space-md", px(16.0))
  _ = Style(bg: .some(space_md))
}
"##;
    let Err(errs) = check(length_as_bg.as_bytes()) else {
        panic!("expected compile-time error when passing Length token to bg");
    };
    assert!(
        errs.iter()
            .any(|e| e.message.contains("Color") || e.message.contains("Length")),
        "unexpected diagnostics: {errs:?}"
    );

    let color_as_gap = r##"use std.style (Style, css_color, hex)

fn main() {
  surface = css_color("--surface-900", hex("#18181b"))
  _ = Style(gap: .some(surface))
}
"##;
    let Err(errs) = check(color_as_gap.as_bytes()) else {
        panic!("expected compile-time error when passing Color token to gap");
    };
    assert!(
        errs.iter()
            .any(|e| e.message.contains("Length") || e.message.contains("Color")),
        "unexpected diagnostics: {errs:?}"
    );
}

fn style_emits_readable_atomic_classes_variants_tokens_and_escapes() {
    let source = r##"use std.console (Console, print)
use std.style (
  Style, VariantStyle, all, class_of, css, css_color, css_length, glass, hex, new_sheet, px
)

surface_900 = css_color("--surface-900", hex("#ffffff"), dark: .some(hex("#18181b")))
surface_800 = css_color("--surface-800", hex("#f4f4f5"), dark: .some(hex("#27272a")))
accent = css_color("--accent", hex("#3b82f6"))
space_md = css_length("--space-md", px(16.0))
space_lg = css_length("--space-lg", px(24.0))

fn main() <Console, Alloc> {
  mut sheet = new_sheet()
  card = Style(
    display: .some(.flex),
    flex_dir: .some(.column),
    gap: .some(px(12.0)),
    padding: .some(all(space_md)),
    bg: .some(surface_900),
    backdrop_filter: .some(glass(16.0, 180.0)),
    hover: .some(VariantStyle(bg: .some(surface_800))),
    focus_visible: .some(VariantStyle(outline_width: .some(px(2.0)), outline_color: .some(accent))),
    dark: .some(VariantStyle(bg: .some(surface_800))),
    reduced_motion: .some(VariantStyle(transition: .some(.none))),
    md: .some(VariantStyle(padding: .some(all(space_lg)), grid_cols: .some(3))),
  )
  cls = class_of(mut sheet, card)
  print("CLASSES:{cls}")
  print("CSS_BEGIN")
  print("{css(sheet)}")
  print("CSS_END")
}
"##;

    let out = eval_stdout(source);
    let classes_line = out
        .lines()
        .find(|l| l.starts_with("CLASSES:"))
        .expect("CLASSES line");
    let classes = &classes_line["CLASSES:".len()..];

    assert!(classes.contains("flex"), "classes: {classes}");
    assert!(classes.contains("flex-col"), "classes: {classes}");
    assert!(classes.contains("gap-12px"), "classes: {classes}");
    assert!(classes.contains("p-space-md"), "classes: {classes}");
    assert!(classes.contains("bg-surface-900"), "classes: {classes}");
    assert!(
        classes.contains("backdrop-glass-16px-180pct"),
        "classes: {classes}"
    );
    assert!(
        classes.contains("hover:bg-surface-800"),
        "classes: {classes}"
    );
    assert!(
        classes.contains("focus-visible:outline-accent"),
        "classes: {classes}"
    );
    assert!(classes.contains("dark:bg-surface-800"), "classes: {classes}");
    assert!(
        classes.contains("motion-reduce:transition-none"),
        "classes: {classes}"
    );
    assert!(classes.contains("md:p-space-lg"), "classes: {classes}");
    assert!(classes.contains("md:grid-cols-3"), "classes: {classes}");

    // Token declarations in :root and dark mode
    assert!(out.contains(":root {"), "out:\n{out}");
    assert!(out.contains("--surface-900: #ffffff;"), "out:\n{out}");
    assert!(out.contains("--space-md: 16px;"), "out:\n{out}");
    assert!(
        out.contains("@media (prefers-color-scheme: dark) {\n  :root {\n    --surface-900: #18181b;"),
        "out:\n{out}"
    );
    assert!(
        out.contains(":root.dark {\n  --surface-900: #18181b;"),
        "out:\n{out}"
    );

    // Atomic rules and CSS selector escaping
    assert!(out.contains(".flex { display: flex; }"), "out:\n{out}");
    assert!(
        out.contains(".flex-col { flex-direction: column; }"),
        "out:\n{out}"
    );
    assert!(out.contains(".gap-12px { gap: 12px; }"), "out:\n{out}");
    assert!(
        out.contains(".p-space-md { padding: var(--space-md); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".bg-surface-900 { background-color: var(--surface-900); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".hover\\:bg-surface-800:hover { background-color: var(--surface-800); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(
            ".focus-visible\\:outline-accent:focus-visible { outline-color: var(--accent); }"
        ),
        "out:\n{out}"
    );
    assert!(
        out.contains(":root.dark .dark\\:bg-surface-800 { background-color: var(--surface-800); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains("@media (prefers-reduced-motion: reduce) {\n  .motion-reduce\\:transition-none { transition: none; }\n}"),
        "out:\n{out}"
    );
    assert!(out.contains("@media (min-width: 768px) {"), "out:\n{out}");
    assert!(
        out.contains("  .md\\:p-space-lg { padding: var(--space-lg); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains("  .md\\:grid-cols-3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }"),
        "out:\n{out}"
    );
}

fn style_deduplicates_across_components_and_hashes_deterministically() {
    let source = r##"use std.console (Console, print)
use std.style (Style, all, asset_path, class_of, css, css_color, hash, hex, new_sheet, px)

fn main() <Console, Alloc> {
  surface_900 = css_color("--surface-900", hex("#ffffff"), dark: .some(hex("#18181b")))
  surface_800 = css_color("--surface-800", hex("#f4f4f5"), dark: .some(hex("#27272a")))

  card = Style(
    display: .some(.flex),
    gap: .some(px(12.0)),
    padding: .some(all(px(16.0))),
    bg: .some(surface_900),
  )
  card_alt = Style(..card, bg: .some(surface_800))

  mut s1 = new_sheet()
  _ = class_of(mut s1, card)
  _ = class_of(mut s1, card)
  _ = class_of(mut s1, card_alt)

  mut s2 = new_sheet()
  _ = class_of(mut s2, card)
  _ = class_of(mut s2, card_alt)

  h1 = hash(s1)
  h2 = hash(s2)
  p1 = asset_path(s1)
  out_css = css(s1)

  print("H1:{h1}")
  print("H2:{h2}")
  print("PATH:{p1}")
  print("CSS:{out_css}")
}
"##;

    let out = eval_stdout(source);
    let h1 = out
        .lines()
        .find_map(|l| l.strip_prefix("H1:"))
        .expect("H1");
    let h2 = out
        .lines()
        .find_map(|l| l.strip_prefix("H2:"))
        .expect("H2");
    let path = out
        .lines()
        .find_map(|l| l.strip_prefix("PATH:"))
        .expect("PATH");

    assert_eq!(h1.len(), 16, "expected 16-char FNV-1a hex hash, got {h1}");
    assert_eq!(h1, h2, "duplicate registrations must not change hash");
    assert_eq!(path, format!("/assets/app.{h1}.css"));

    // Verify deduplication: each shared rule appears exactly once in CSS.
    assert_eq!(
        out.matches(".flex { display: flex; }").count(),
        1,
        "expected .flex once in:\n{out}"
    );
    assert_eq!(
        out.matches(".gap-12px { gap: 12px; }").count(),
        1,
        "expected .gap-12px once in:\n{out}"
    );
    assert_eq!(
        out.matches(".p-16px { padding: 16px; }").count(),
        1,
        "expected .p-16px once in:\n{out}"
    );
    assert_eq!(
        out.matches("--surface-900: #ffffff;").count(),
        1,
        "expected --surface-900 once in :root:\n{out}"
    );
}

fn style_supports_layer_prefix_and_custom_attribute_modes() {
    let source = r##"use std.console (Console, print)
use std.style (Style, class_of, css, css_color, hex, mode_color, new_sheet, transparent)

fn main() <Console, Alloc> {
  surface = css_color("--surface-900", hex("#18181b"))
  mut sheet = new_sheet(layer: "smith", prefix: "sm-")
  mode_color(mut sheet, "[data-xr-active=\"true\"]", surface, transparent())
  cls = class_of(mut sheet, Style(display: .some(.flex), bg: .some(surface)))
  print("CLS:{cls}")
  print("{css(sheet)}")
}
"##;

    let out = eval_stdout(source);
    assert!(out.contains("CLS:sm-flex sm-bg-surface-900"), "out:\n{out}");
    assert!(out.contains("@layer smith {"), "out:\n{out}");
    assert!(
        out.contains("[data-xr-active=\"true\"] { --surface-900: transparent; }"),
        "out:\n{out}"
    );
    assert!(out.contains(".sm-flex { display: flex; }"), "out:\n{out}");
    assert!(
        out.contains(".sm-bg-surface-900 { background-color: var(--surface-900); }"),
        "out:\n{out}"
    );
}

fn style_renders_strict_csp_html_with_zero_inline_styles() {
    let source = r##"use std.console (Console, print)
use std.html (article, h2, p, render, text)
use std.style (Style, all, asset_path, class_of, css_color, hex, new_sheet, px)

fn main() <Console, Alloc> {
  surface = css_color("--surface", hex("#18181b"))
  ink = css_color("--ink", hex("#fafafa"))
  mut sheet = new_sheet()
  card_cls = class_of(mut sheet, Style(display: .some(.flex), flex_dir: .some(.column), padding: .some(all(px(16.0))), bg: .some(surface)))
  title_cls = class_of(mut sheet, Style(color: .some(ink), font_weight: .some(.bold)))
  page = render() {
    article(class: card_cls) {
      h2(class: title_cls) { text("Strict CSP") }
      p { text("Zero inline styles") }
    }
  }
  print("ASSET:{asset_path(sheet)}")
  print("HTML:{page}")
}
"##;

    let out = eval_stdout(source);
    let html = out
        .lines()
        .find_map(|l| l.strip_prefix("HTML:"))
        .expect("HTML line");

    assert!(
        html.contains("class=\"flex flex-col p-16px bg-surface\""),
        "html: {html}"
    );
    assert!(
        html.contains("class=\"font-bold text-ink\""),
        "html: {html}"
    );
    assert!(!html.contains("style=\""), "strict-CSP violation: {html}");
    assert!(!html.contains("<style"), "strict-CSP violation: {html}");
}

fn style_resolves_concrete_light_and_dark_values_for_std_view() {
    let source = r##"use std.console (Console, print)
use std.style (Style, VariantStyle, all, css_color, css_length, hex, px, rem, to_view_style)
use std.view

fn main() <Console, Alloc> {
  surface = css_color("--surface-900", hex("#ffffff"), dark: .some(hex("#18181b")))
  ink = css_color("--ink", hex("#111111"), dark: .some(hex("#f4f4f5")))
  space_md = css_length("--space-md", px(16.0))

  card = Style(
    display: .some(.flex),
    flex_dir: .some(.column),
    gap: .some(px(12.0)),
    width: .some(px(320.0)),
    padding: .some(all(space_md)),
    font_size: .some(rem(1.25)),
    bg: .some(surface),
    color: .some(ink),
    opacity: .some(0.9),
    dark: .some(VariantStyle(opacity: .some(1.0))),
  )

  light_vs = to_view_style(card, dark: false)
  dark_vs = to_view_style(card, dark: true)

  lbg = match light_vs.background {
    .some(c) { "{c.r},{c.g},{c.b},{c.a}" }
    .none { "none" }
  }
  dbg = match dark_vs.background {
    .some(c) { "{c.r},{c.g},{c.b},{c.a}" }
    .none { "none" }
  }
  lfg = match light_vs.color {
    .some(c) { "{c.r},{c.g},{c.b}" }
    .none { "none" }
  }
  dfg = match dark_vs.color {
    .some(c) { "{c.r},{c.g},{c.b}" }
    .none { "none" }
  }
  lw = match light_vs.width {
    .some(w) { "{w}" }
    .none { "none" }
  }

  print("LIGHT:{lbg}|{lfg}|gap={light_vs.gap}|pad={light_vs.padding.top}|w={lw}|fs={light_vs.font_size}|op={light_vs.opacity}")
  print("DARK:{dbg}|{dfg}|op={dark_vs.opacity}")
}
"##;

    let out = eval_stdout(source);
    assert!(
        out.contains("LIGHT:255,255,255,255|17,17,17|gap=12.0|pad=16.0|w=320.0|fs=20.0|op=0.9"),
        "out:\n{out}"
    );
    assert!(
        out.contains("DARK:24,24,27,255|244,244,245|op=1.0"),
        "out:\n{out}"
    );
}
