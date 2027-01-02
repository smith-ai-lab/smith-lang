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
    (
        "style_emits_per_side_borders_flex_wrap_baseline_and_order",
        style_emits_per_side_borders_flex_wrap_baseline_and_order,
    ),
    (
        "style_emits_typography_fields_truncate_and_outline_offset",
        style_emits_typography_fields_truncate_and_outline_offset,
    ),
    (
        "style_supports_configurable_theme_attribute_selectors",
        style_supports_configurable_theme_attribute_selectors,
    ),
    (
        "style_emits_fluid_lengths_keyframes_animation_and_supports",
        style_emits_fluid_lengths_keyframes_animation_and_supports,
    ),
    (
        "style_sanitizes_css_injection_in_values_and_identifiers",
        style_sanitizes_css_injection_in_values_and_identifiers,
    ),
    (
        "style_supports_separate_token_layer_and_rule_layer",
        style_supports_separate_token_layer_and_rule_layer,
    ),
    (
        "style_literals_and_updates_stay_compact_in_scalar_ir",
        style_literals_and_updates_stay_compact_in_scalar_ir,
    ),
    (
        "style_emits_component_properties_and_pseudo_variants",
        style_emits_component_properties_and_pseudo_variants,
    ),
    (
        "style_emits_attr_variants_and_custom_media_queries_with_dedup_and_sanitization",
        style_emits_attr_variants_and_custom_media_queries_with_dedup_and_sanitization,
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

fn style_emits_per_side_borders_flex_wrap_baseline_and_order() {
    let source = r##"use std.console (Console, print)
use std.style (Style, VariantStyle, class_of, css, css_color, hex, new_sheet, px, to_view_style)

fn main() <Console, Alloc> {
  line = css_color("--line", hex("#e4e4e7"))
  mut sheet = new_sheet()

  row = Style(
    display: .some(.flex),
    flex_wrap: .some(.wrap),
    align: .some(.baseline),
    border_top_width: .some(px(1.0)),
    border_right_width: .some(px(2.0)),
    border_bottom_width: .some(px(3.0)),
    border_left_width: .some(px(4.0)),
    border_color: .some(line),
    order: .some(-1),
    md: .some(VariantStyle(flex_wrap: .some(.wrap_reverse), order: .some(2))),
  )
  cls = class_of(mut sheet, row)
  _ = to_view_style(row)
  print("CLS:{cls}")
  print("{css(sheet)}")
}
"##;

    let out = eval_stdout(source);
    let cls = out
        .lines()
        .find_map(|l| l.strip_prefix("CLS:"))
        .expect("CLS line");

    assert!(cls.contains("flex-wrap"), "cls: {cls}");
    assert!(cls.contains("items-baseline"), "cls: {cls}");
    assert!(cls.contains("order-neg-1"), "cls: {cls}");
    assert!(cls.contains("border-t-w-1px"), "cls: {cls}");
    assert!(cls.contains("border-r-w-2px"), "cls: {cls}");
    assert!(cls.contains("border-b-w-3px"), "cls: {cls}");
    assert!(cls.contains("border-l-w-4px"), "cls: {cls}");
    assert!(cls.contains("md:flex-wrap-reverse"), "cls: {cls}");
    assert!(cls.contains("md:order-2"), "cls: {cls}");

    assert!(
        out.contains(".flex-wrap { flex-wrap: wrap; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".items-baseline { align-items: baseline; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".order-neg-1 { order: -1; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".border-t-w-1px { border-top-width: 1px; border-top-style: solid; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".border-r-w-2px { border-right-width: 2px; border-right-style: solid; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".border-b-w-3px { border-bottom-width: 3px; border-bottom-style: solid; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".border-l-w-4px { border-left-width: 4px; border-left-style: solid; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains("  .md\\:flex-wrap-reverse { flex-wrap: wrap-reverse; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains("  .md\\:order-2 { order: 2; }"),
        "out:\n{out}"
    );
}

fn style_emits_typography_fields_truncate_and_outline_offset() {
    let source = r##"use std.console (Console, print)
use std.style (Style, VariantStyle, class_of, css, em, new_sheet, px)

fn main() <Console, Alloc> {
  mut sheet = new_sheet()
  heading = Style(
    font_family: .some("var(--font-serif), Georgia, serif"),
    letter_spacing: .some(em(0.04)),
    font_variant_numeric: .some(.tabular_nums),
    text_transform: .some(.uppercase),
    text_decoration: .some(.underline),
    text_wrap: .some(.balance),
    truncate: true,
    focus_visible: .some(VariantStyle(
      outline_width: .some(px(2.0)),
      outline_offset: .some(px(3.0)),
    )),
  )
  cls1 = class_of(mut sheet, heading)
  cls2 = class_of(mut sheet, Style(truncate: true, text_wrap: .some(.pretty), text_decoration: .some(.line_through)))
  print("CLS1:{cls1}")
  print("CLS2:{cls2}")
  print("{css(sheet)}")
}
"##;

    let out = eval_stdout(source);
    let cls1 = out
        .lines()
        .find_map(|l| l.strip_prefix("CLS1:"))
        .expect("CLS1 line");

    assert!(cls1.contains("font-fam-"), "cls1: {cls1}");
    assert!(cls1.contains("tracking-0_04em"), "cls1: {cls1}");
    assert!(cls1.contains("tabular-nums"), "cls1: {cls1}");
    assert!(cls1.contains("uppercase"), "cls1: {cls1}");
    assert!(cls1.contains("underline"), "cls1: {cls1}");
    assert!(cls1.contains("text-balance"), "cls1: {cls1}");
    assert!(cls1.contains("truncate"), "cls1: {cls1}");
    assert!(
        cls1.contains("focus-visible:outline-offset-3px"),
        "cls1: {cls1}"
    );

    assert!(
        out.contains("font-family: var(--font-serif), Georgia, serif;"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".tracking-0_04em { letter-spacing: 0.04em; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".tabular-nums { font-variant-numeric: tabular-nums; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".uppercase { text-transform: uppercase; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".underline { text-decoration: underline; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".line-through { text-decoration: line-through; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".text-balance { text-wrap: balance; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".text-pretty { text-wrap: pretty; }"),
        "out:\n{out}"
    );
    assert_eq!(
        out.matches(
            ".truncate { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }"
        )
        .count(),
        1,
        "expected deduplicated .truncate rule in:\n{out}"
    );
    assert!(
        out.contains(".focus-visible\\:outline-offset-3px:focus-visible { outline-offset: 3px; }"),
        "out:\n{out}"
    );
}

fn style_supports_configurable_theme_attribute_selectors() {
    let source = r##"use std.console (Console, print)
use std.style (Style, VariantStyle, class_of, css, css_color, hex, new_sheet)

fn main() <Console, Alloc> {
  surface = css_color("--surface", hex("#ffffff"), dark: .some(hex("#09090b")))
  accent = css_color("--accent", hex("#2563eb"), dark: .some(hex("#60a5fa")))

  mut sheet = new_sheet(theme_attr: "data-theme")
  _ = class_of(mut sheet, Style(
    bg: .some(surface),
    dark: .some(VariantStyle(color: .some(accent))),
  ))
  print("{css(sheet)}")
}
"##;

    let out = eval_stdout(source);
    assert!(
        out.contains(
            "@media (prefers-color-scheme: dark) {\n  :root:not([data-theme=\"light\"]) {\n    --surface: #09090b;"
        ),
        "out:\n{out}"
    );
    assert!(
        out.contains(":root[data-theme=\"dark\"] {\n  --surface: #09090b;"),
        "out:\n{out}"
    );
    assert!(
        out.contains(
            "@media (prefers-color-scheme: dark) {\n  :root:not([data-theme=\"light\"]) .dark\\:text-accent { color: var(--accent); }\n}"
        ),
        "out:\n{out}"
    );
    assert!(
        out.contains(":root[data-theme=\"dark\"] .dark\\:text-accent { color: var(--accent); }"),
        "out:\n{out}"
    );
    assert!(
        !out.contains(":root.dark"),
        "configured theme_attr should replace :root.dark:\n{out}"
    );
}

fn style_emits_fluid_lengths_keyframes_animation_and_supports() {
    let source = r##"use std.console (Console, print)
use std.style (
  Style, VariantStyle, calc, clamp, class_of, css, dvh, em, env, keyframe, keyframes,
  max_len, min_len, new_sheet, px, rem, supports_class_of, svh, vh, vw
)

hero_fs = clamp(rem(2.0), vw(5.0), rem(4.5))
safe_pad = env("safe-area-inset-bottom", fallback: .some(px(16.0)))
container_w = min_len(px(1200.0), calc("100% - 2rem"))

fn main() <Console, Alloc> {
  mut sheet = new_sheet()
  keyframes(mut sheet, "fade-up", [
    keyframe("from", VariantStyle(opacity: .some(0.0), scale: .some(0.96))),
    keyframe("to", VariantStyle(opacity: .some(1.0), scale: .some(1.0))),
  ])
  // Duplicate registration must deduplicate.
  keyframes(mut sheet, "fade-up", [
    keyframe("from", VariantStyle(opacity: .some(0.0))),
  ])

  base_cls = class_of(mut sheet, Style(
    font_size: .some(hero_fs),
    min_height: .some(svh(100.0)),
    max_height: .some(dvh(100.0)),
    height: .some(vh(50.0)),
    width: .some(container_w),
    min_width: .some(max_len(rem(20.0), em(18.0))),
    bottom: .some(safe_pad),
    animation: .some("fade-up 400ms ease both"),
  ))
  sup_cls = supports_class_of(
    mut sheet,
    "(animation-timeline: view())",
    VariantStyle(
      animation: .some("fade-up linear both"),
      animation_timeline: .some("view()"),
    ),
  )
  print("BASE:{base_cls}")
  print("SUP:{sup_cls}")
  print("{css(sheet)}")
}
"##;

    let out = eval_stdout(source);
    let sup_cls = out
        .lines()
        .find_map(|l| l.strip_prefix("SUP:"))
        .expect("SUP line");
    assert!(sup_cls.contains("supports-"), "sup_cls: {sup_cls}");

    assert!(
        out.contains("font-size: clamp(2rem, 5vw, 4.5rem);"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".min-h-100svh { min-height: 100svh; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".max-h-100dvh { max-height: 100dvh; }"),
        "out:\n{out}"
    );
    assert!(out.contains(".h-50vh { height: 50vh; }"), "out:\n{out}");
    assert!(
        out.contains("width: min(1200px, calc(100% - 2rem));"),
        "out:\n{out}"
    );
    assert!(
        out.contains("min-width: max(20rem, 18em);"),
        "out:\n{out}"
    );
    assert!(
        out.contains("bottom: env(safe-area-inset-bottom, 16px);"),
        "out:\n{out}"
    );
    assert!(
        out.contains("animation: fade-up 400ms ease both;"),
        "out:\n{out}"
    );
    assert_eq!(
        out.matches("@keyframes fade-up {").count(),
        1,
        "expected deduplicated @keyframes fade-up in:\n{out}"
    );
    assert!(
        out.contains("  from { opacity: 0; transform: scale(0.96); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains("  to { opacity: 1; transform: scale(1); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains("@supports (animation-timeline: view()) {"),
        "out:\n{out}"
    );
    assert!(
        out.contains("animation-timeline: view();"),
        "out:\n{out}"
    );
}

fn style_sanitizes_css_injection_in_values_and_identifiers() {
    let source = r##"use std.console (Console, print)
use std.style (
  Style, VariantStyle, calc, class_of, css, env, keyframe, keyframes, new_sheet, supports_class_of
)

fn main() <Console, Alloc> {
  mut sheet = new_sheet(theme_attr: "data-theme\"];\}</style><script>")
  keyframes(mut sheet, "spin\{\}/*x*/</style>", [
    keyframe("0%\}body\{color:red", VariantStyle(opacity: .some(0.0))),
  ])
  _ = class_of(mut sheet, Style(
    font_family: .some("Inter; \} </style><script>alert(1)</script>"),
    width: .some(calc("100% - 1rem; \} body \{ display: none \} //** /\{* **// *\}/*")),
    min_width: .some(calc("((100% - 2rem) / 2")),
    max_width: .some(calc("100%)) + 1px")),
    bottom: .some(env("safe-area-inset-bottom); \}</style>")),
    animation: .some("\"unclosed-double 'unclosed-single [unclosed-bracket"),
    box_shadow: .some(.custom("0 1px 2px black; \} </style>")),
  ))
  _ = class_of(mut sheet, Style(
    font_family: .some("\"Inter Display\", 'Helvetica Neue', sans-serif"),
    width: .some(calc("((100% - 2rem) / 2)")),
    animation: .some("'unclosed-single"),
  ))
  _ = supports_class_of(
    mut sheet,
    "(display: grid) \{ body \{ color: red \} \}</style>",
    VariantStyle(animation_timeline: .some("view(); \}</style>")),
  )
  _ = supports_class_of(
    mut sheet,
    "selector([data-x=\"1\"])",
    VariantStyle(opacity: .some(0.5)),
  )
  _ = supports_class_of(
    mut sheet,
    "selector([data-y=\"1\"",
    VariantStyle(opacity: .some(0.75)),
  )
  print("{css(sheet)}")
}
"##;

    let out = eval_stdout(source);
    assert!(
        !out.contains("</style>"),
        "CSS injection leaked </style>:\n{out}"
    );
    assert!(
        !out.contains("<script>"),
        "CSS injection leaked <script>:\n{out}"
    );
    assert!(
        !out.contains("/*"),
        "CSS comment smuggling leaked /*:\n{out}"
    );
    assert!(
        !out.contains("*/"),
        "CSS comment smuggling leaked */:\n{out}"
    );
    // Every injected declaration must stay inside a single rule with no extra braces or semicolons.
    assert!(
        !out.contains("body { display: none }"),
        "CSS injection broke out of calc:\n{out}"
    );
    assert!(
        !out.contains("body{color:red"),
        "CSS injection broke out of keyframe offset:\n{out}"
    );
    assert!(
        out.contains("env(safe-area-inset-bottomstyle)"),
        "env name should be sanitized to CSS ident:\n{out}"
    );
    // Unbalanced parens/brackets and unclosed quotes are closed or dropped cleanly.
    assert!(
        out.contains("min-width: calc(((100% - 2rem) / 2));"),
        "unclosed paren should be balanced:\n{out}"
    );
    assert!(
        out.contains("max-width: calc(100% + 1px);"),
        "stray closing parens should be dropped:\n{out}"
    );
    assert!(
        out.contains("animation: \"unclosed-double 'unclosed-single [unclosed-bracket\";"),
        "unclosed double quote should be closed:\n{out}"
    );
    assert!(
        out.contains("animation: 'unclosed-single';"),
        "unclosed single quote should be closed:\n{out}"
    );
    assert!(
        out.contains("@supports selector([data-y=\"1\"]) {"),
        "unclosed bracket and paren should be balanced:\n{out}"
    );
    // Valid quoted font stacks, nested calc, and @supports selector([attr="val"]) are preserved.
    assert!(
        out.contains("font-family: \"Inter Display\", 'Helvetica Neue', sans-serif;"),
        "valid quoted font stack should be preserved:\n{out}"
    );
    assert!(
        out.contains("width: calc(((100% - 2rem) / 2));"),
        "valid nested calc should be preserved:\n{out}"
    );
    assert!(
        out.contains("@supports selector([data-x=\"1\"]) {"),
        "valid @supports selector should be preserved:\n{out}"
    );
}

fn style_supports_separate_token_layer_and_rule_layer() {
    let source = r##"use std.console (Console, print)
use std.style (
  Style, VariantStyle, class_of, css, css_color, hex, keyframe, keyframes, mode_color, new_sheet,
  supports_class_of, transparent
)

fn main() <Console, Alloc> {
  surface = css_color("--surface", hex("#ffffff"), dark: .some(hex("#09090b")))
  card = Style(display: .some(.flex), bg: .some(surface))

  // 1. Default layer without token_layer: tokens and rules stay in one @layer utilities block.
  mut s_default = new_sheet(layer: "utilities")
  _ = class_of(mut s_default, card)
  print("DEFAULT_BEGIN")
  print("{css(s_default)}")
  print("DEFAULT_END")

  // 2. Separate token_layer ("theme") and rule layer ("utilities").
  mut s_split = new_sheet(layer: "utilities", token_layer: "theme", theme_attr: "data-theme")
  mode_color(mut s_split, "[data-xr=\"1\"]", surface, transparent())
  keyframes(mut s_split, "fade", [keyframe("from", VariantStyle(opacity: .some(0.0)))])
  _ = class_of(mut s_split, card)
  _ = supports_class_of(mut s_split, "(display: grid)", VariantStyle(opacity: .some(0.5)))
  print("SPLIT_BEGIN")
  print("{css(s_split)}")
  print("SPLIT_END")

  // 3. Same layer and token_layer: single @layer utilities block.
  mut s_same = new_sheet(layer: "utilities", token_layer: "utilities")
  _ = class_of(mut s_same, card)
  print("SAME_BEGIN")
  print("{css(s_same)}")
  print("SAME_END")

  // 4. token_layer set with empty rule layer: tokens in @layer theme, rules unlayered.
  mut s_unlayered_rules = new_sheet(token_layer: "theme")
  _ = class_of(mut s_unlayered_rules, card)
  print("UNLAYERED_RULES_BEGIN")
  print("{css(s_unlayered_rules)}")
  print("UNLAYERED_RULES_END")

  // 5. Separate token_layer with no tokens: omits empty @layer theme block.
  mut s_no_tokens = new_sheet(layer: "utilities", token_layer: "theme")
  _ = class_of(mut s_no_tokens, Style(display: .some(.flex)))
  print("NO_TOKENS_BEGIN")
  print("{css(s_no_tokens)}")
  print("NO_TOKENS_END")

  // 6. Sanitization blocks CSS injection in token_layer and layer.
  mut s_inject = new_sheet(
    layer: "utilities\}</style><script>",
    token_layer: "theme\";\}</style><script>alert(1)</script>",
  )
  _ = class_of(mut s_inject, card)
  print("INJECT_BEGIN")
  print("{css(s_inject)}")
  print("INJECT_END")
}
"##;

    let out = eval_stdout(source);
    let section = |name: &str| -> &str {
        let start_marker = format!("{name}_BEGIN\n");
        let end_marker = format!("\n{name}_END");
        let start = out
            .find(&start_marker)
            .unwrap_or_else(|| panic!("missing {start_marker} in:\n{out}"))
            + start_marker.len();
        let end = out[start..]
            .find(&end_marker)
            .unwrap_or_else(|| panic!("missing {end_marker} in:\n{out}"))
            + start;
        &out[start..end]
    };

    // 1. Default behavior unchanged.
    let def = section("DEFAULT");
    assert_eq!(def.matches("@layer utilities {").count(), 1, "def:\n{def}");
    assert!(def.contains(":root {"), "def:\n{def}");
    assert!(def.contains(".flex { display: flex; }"), "def:\n{def}");

    // 2. Separate @layer theme (tokens + dark + custom modes) and @layer utilities (rules + keyframes + supports).
    let split = section("SPLIT");
    let theme_idx = split.find("@layer theme {\n").expect("@layer theme");
    let utils_idx = split
        .find("@layer utilities {\n")
        .expect("@layer utilities");
    assert!(
        theme_idx < utils_idx,
        "@layer theme must precede @layer utilities:\n{split}"
    );
    let theme_block = &split[theme_idx..utils_idx];
    let utils_block = &split[utils_idx..];

    assert!(theme_block.contains(":root {"), "theme_block:\n{theme_block}");
    assert!(
        theme_block.contains(":root:not([data-theme=\"light\"]) {"),
        "theme_block:\n{theme_block}"
    );
    assert!(
        theme_block.contains(":root[data-theme=\"dark\"] {"),
        "theme_block:\n{theme_block}"
    );
    assert!(
        theme_block.contains("[data-xr=\"1\"] { --surface: transparent; }"),
        "theme_block:\n{theme_block}"
    );
    assert!(
        !theme_block.contains(".flex"),
        "atomic rule leaked into @layer theme:\n{theme_block}"
    );

    assert!(
        utils_block.contains(".flex { display: flex; }"),
        "utils_block:\n{utils_block}"
    );
    assert!(
        utils_block.contains(".bg-surface { background-color: var(--surface); }"),
        "utils_block:\n{utils_block}"
    );
    assert!(
        utils_block.contains("@keyframes fade {"),
        "utils_block:\n{utils_block}"
    );
    assert!(
        utils_block.contains("@supports (display: grid) {"),
        "utils_block:\n{utils_block}"
    );
    assert!(
        !utils_block.contains(":root"),
        "token declaration leaked into @layer utilities:\n{utils_block}"
    );

    // 3. Same layer and token_layer collapses into one @layer utilities block.
    let same = section("SAME");
    assert_eq!(same, def, "token_layer == layer should match single-layer output");

    // 4. token_layer set with empty rule layer: tokens in @layer theme, rules unlayered.
    let unlayered = section("UNLAYERED_RULES");
    assert_eq!(
        unlayered.matches("@layer ").count(),
        1,
        "only @layer theme expected:\n{unlayered}"
    );
    let close_theme = unlayered
        .find(":root.dark {\n  --surface: #09090b;\n}\n}\n")
        .expect("closing brace of @layer theme");
    let after_theme = &unlayered[close_theme..];
    assert!(
        after_theme.contains(".flex { display: flex; }"),
        "rules must follow @layer theme unlayered:\n{unlayered}"
    );

    // 5. No tokens: no empty @layer theme block emitted.
    let no_tokens = section("NO_TOKENS");
    assert!(
        !no_tokens.contains("@layer theme"),
        "empty @layer theme should not be emitted:\n{no_tokens}"
    );
    assert!(
        no_tokens.contains("@layer utilities {\n.flex { display: flex; }\n}"),
        "no_tokens:\n{no_tokens}"
    );

    // 6. Sanitization blocks CSS injection.
    let inject = section("INJECT");
    assert!(
        !inject.contains("</style>"),
        "CSS injection leaked </style>:\n{inject}"
    );
    assert!(
        !inject.contains("<script>"),
        "CSS injection leaked <script>:\n{inject}"
    );
    assert!(
        !inject.contains("\";}"),
        "CSS injection leaked quote/brace:\n{inject}"
    );
}

fn style_literals_and_updates_stay_compact_in_scalar_ir() {
    let mut src = String::from(
        r##"use std.console (Console, print)
use std.style (
  Style, VariantStyle, all, class_of, css, hex, new_sheet, px, xy
)

base_card = Style(
  display: .some(.flex),
  flex_dir: .some(.column),
  gap: .some(px(16.0)),
  padding: .some(all(px(24.0))),
  radius: .some(px(12.0)),
  bg: .some(hex("#111827")),
  hover: .some(VariantStyle(bg: .some(hex("#1f2937")))),
)

"##,
    );
    for i in 0..16 {
        src.push_str(&format!(
            "fn lit_{i}() -> Style {{\n  Style(display: .some(.flex), gap: .some(px({}.0)), padding: .some(xy(px({}.0), px(8.0))), hover: .some(VariantStyle(opacity: .some(0.9))))\n}}\n\n",
            i + 4,
            i + 8
        ));
    }
    for i in 0..16 {
        src.push_str(&format!(
            "fn upd_{i}() -> Style {{\n  Style(..base_card, width: .some(px({}.0)), margin: .some(all(px({}.0))))\n}}\n\n",
            100 + i * 10,
            i + 2
        ));
    }
    src.push_str("fn main() <Console, Alloc> {\n  mut sheet = new_sheet()\n");
    src.push_str("  _ = class_of(mut sheet, base_card)\n");
    for i in 0..16 {
        src.push_str(&format!("  _ = class_of(mut sheet, lit_{i}())\n"));
        src.push_str(&format!("  _ = class_of(mut sheet, upd_{i}())\n"));
    }
    src.push_str("  print(\"{css(sheet)}\")\n}\n");

    let program = lower(src.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("style_compact.smith", src.as_bytes(), &e)
        )
    });
    let total_ops: usize = program
        .functions
        .iter()
        .map(|f| f.blocks.iter().map(|b| b.instructions.len()).sum::<usize>())
        .sum();
    assert!(
        total_ops < 25_000,
        "expected compact scalar IR for 32 Style literals/updates, got {total_ops} ops"
    );
    for f in &program.functions {
        if f.name.ends_with(".lit_0") || f.name.ends_with(".upd_0") {
            assert!(
                f.results.len() <= 8,
                "expected boxed Style return for {}, got {} scalar results",
                f.name,
                f.results.len()
            );
        }
    }

    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        outcome.status,
        0,
        "status={} stdout={}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout)
    );
    let out = String::from_utf8(outcome.stdout).expect("utf-8 stdout");
    assert!(out.contains("display: flex;"), "missing display:\n{out}");
    assert!(out.contains("gap: 16px;"), "missing base gap:\n{out}");
    assert!(out.contains("padding: 24px;"), "missing base padding:\n{out}");
    assert!(
        out.contains("background-color: #1f2937;"),
        "missing hover bg:\n{out}"
    );
    assert!(out.contains("width: 250px;"), "missing updated width:\n{out}");
    assert!(out.contains("margin: 17px;"), "missing updated margin:\n{out}");
}

fn style_emits_component_properties_and_pseudo_variants() {
    let source = r##"use std.console (Console, print)
use std.style (
  Style, VariantStyle, class_of, css, css_color, hex, new_sheet, px
)

fn main() <Console, Alloc> {
  muted = css_color("--muted", hex("#71717a"))
  accent = css_color("--accent", hex("#2563eb"))

  mut sheet = new_sheet()
  textarea = Style(
    cursor: .some(.text),
    text_align: .some(.left),
    white_space: .some(.pre_wrap),
    overflow_wrap: .some(.anywhere),
    user_select: .some(.text),
    pointer_events: .some(.auto),
    resize: .some(.vertical),
    placeholder: .some(VariantStyle(
      color: .some(muted),
      user_select: .some(.none),
    )),
    focus_within: .some(VariantStyle(
      border_color: .some(accent),
      outline_width: .some(px(2.0)),
    )),
    disabled: .some(VariantStyle(
      cursor: .some(.not_allowed),
      pointer_events: .some(.none),
      opacity: .some(0.5),
    )),
  )
  btn = Style(
    ..textarea,
    cursor: .some(.pointer),
    text_align: .some(.center),
    white_space: .some(.nowrap),
    overflow_wrap: .some(.break_word),
    user_select: .some(.none),
    resize: .some(.none),
    hover: .some(VariantStyle(cursor: .some(.grab))),
    active: .some(VariantStyle(cursor: .some(.grabbing))),
  )
  extra = Style(
    cursor: .some(.default),
    text_align: .some(.right),
    white_space: .some(.break_spaces),
    overflow_wrap: .some(.normal),
    user_select: .some(.all),
    resize: .some(.horizontal),
  )

  c1 = class_of(mut sheet, textarea)
  c2 = class_of(mut sheet, btn)
  c3 = class_of(mut sheet, extra)
  print("C1:{c1}")
  print("C2:{c2}")
  print("C3:{c3}")
  print("{css(sheet)}")
}
"##;

    let out = eval_stdout(source);
    let c1 = out
        .lines()
        .find_map(|l| l.strip_prefix("C1:"))
        .expect("C1 line");
    let c2 = out
        .lines()
        .find_map(|l| l.strip_prefix("C2:"))
        .expect("C2 line");

    assert!(c1.contains("cursor-text"), "c1: {c1}");
    assert!(c1.contains("text-left"), "c1: {c1}");
    assert!(c1.contains("whitespace-pre-wrap"), "c1: {c1}");
    assert!(c1.contains("overflow-wrap-anywhere"), "c1: {c1}");
    assert!(c1.contains("select-text"), "c1: {c1}");
    assert!(c1.contains("pointer-events-auto"), "c1: {c1}");
    assert!(c1.contains("resize-vertical"), "c1: {c1}");
    assert!(c1.contains("placeholder:text-muted"), "c1: {c1}");
    assert!(c1.contains("placeholder:select-none"), "c1: {c1}");
    assert!(c1.contains("focus-within:border-accent"), "c1: {c1}");
    assert!(c1.contains("disabled:cursor-not-allowed"), "c1: {c1}");
    assert!(c1.contains("disabled:pointer-events-none"), "c1: {c1}");

    assert!(c2.contains("cursor-pointer"), "c2: {c2}");
    assert!(c2.contains("hover:cursor-grab"), "c2: {c2}");
    assert!(c2.contains("active:cursor-grabbing"), "c2: {c2}");

    assert!(out.contains(".cursor-text { cursor: text; }"), "out:\n{out}");
    assert!(
        out.contains(".cursor-pointer { cursor: pointer; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".cursor-default { cursor: default; }"),
        "out:\n{out}"
    );
    assert!(out.contains(".text-left { text-align: left; }"), "out:\n{out}");
    assert!(
        out.contains(".text-center { text-align: center; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".text-right { text-align: right; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".whitespace-pre-wrap { white-space: pre-wrap; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".whitespace-nowrap { white-space: nowrap; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".whitespace-break-spaces { white-space: break-spaces; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".overflow-wrap-anywhere { overflow-wrap: anywhere; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".overflow-wrap-break-word { overflow-wrap: break-word; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".overflow-wrap-normal { overflow-wrap: normal; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".select-text { user-select: text; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".select-none { user-select: none; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".select-all { user-select: all; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".pointer-events-auto { pointer-events: auto; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".resize-vertical { resize: vertical; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".resize-none { resize: none; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".resize-horizontal { resize: horizontal; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".placeholder\\:text-muted::placeholder { color: var(--muted); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".placeholder\\:select-none::placeholder { user-select: none; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".focus-within\\:border-accent:focus-within { border-color: var(--accent); }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".disabled\\:cursor-not-allowed:disabled { cursor: not-allowed; }"),
        "out:\n{out}"
    );
    assert!(
        out.contains(".disabled\\:pointer-events-none:disabled { pointer-events: none; }"),
        "out:\n{out}"
    );
    assert_eq!(
        out.matches(".disabled\\:cursor-not-allowed:disabled { cursor: not-allowed; }")
            .count(),
        1,
        "expected deduplicated :disabled rule across Style update in:\n{out}"
    );
}

fn style_emits_attr_variants_and_custom_media_queries_with_dedup_and_sanitization() {
    let source = r##"use std.console (Console, print)
use std.style (
  Style, VariantStyle, attr_variant, class_of, css, css_color, hex, media_variant, new_sheet, px
)

fn main() <Console, Alloc> {
  surface = css_color("--surface", hex("#18181b"))
  accent = css_color("--accent", hex("#2563eb"))

  mut sheet = new_sheet(layer: "components", token_layer: "theme")

  capsule = Style(
    display: .some(.flex),
    attr_variants: [
      attr_variant("[data-multiline=\"true\"]", VariantStyle(white_space: .some(.pre_wrap), padding: .none)),
      attr_variant("[aria-pressed=\"true\"]", VariantStyle(bg: .some(accent))),
      attr_variant("[open]", VariantStyle(border_color: .some(surface))),
      attr_variant("[open][data-active=\"true\"]", VariantStyle(opacity: .some(1.0))),
      // Malformed / injection selectors must be rejected cleanly.
      attr_variant("[open] \{ body \{ color: red \} \}", VariantStyle(opacity: .some(0.1))),
      attr_variant("[open], body", VariantStyle(opacity: .some(0.2))),
      attr_variant("[open]; </style><script>", VariantStyle(opacity: .some(0.3))),
      attr_variant("[]", VariantStyle(opacity: .some(0.4))),
      attr_variant("[unclosed", VariantStyle(opacity: .some(0.6))),
      attr_variant("[open\n]", VariantStyle(opacity: .some(0.7))),
      attr_variant("", VariantStyle(opacity: .some(0.8))),
    ],
    media_variants: [
      media_variant("(min-width: 300px)", VariantStyle(grid_cols: .some(2))),
      // Bare feature query without parens must normalize to (min-width: 300px) and share block + dedup!
      media_variant("min-width: 300px", VariantStyle(grid_cols: .some(2), gap: .some(px(12.0)))),
      media_variant("(min-width: 300px) and (max-width: 800px)", VariantStyle(padding: .none, opacity: .some(0.95))),
      media_variant("print", VariantStyle(display: .some(.none))),
      // Malformed / injection queries must be rejected cleanly.
      media_variant("(min-width: 300px) \{ body \{ color: red \} \}", VariantStyle(opacity: .some(0.11))),
      media_variant("min-width: 300px; \} </style>", VariantStyle(opacity: .some(0.22))),
      media_variant("min-width: 300px\nbody \{\}", VariantStyle(opacity: .some(0.33))),
      media_variant("(min-width: 300px", VariantStyle(opacity: .some(0.44))),
      media_variant("", VariantStyle(opacity: .some(0.55))),
    ],
  )

  c1 = class_of(mut sheet, capsule)
  // Second registration must deduplicate all attr and media rules.
  c2 = class_of(mut sheet, capsule)
  print("C1:{c1}")
  print("C2:{c2}")
  print("SHEET_BEGIN")
  print("{css(sheet)}")
  print("SHEET_END")

  // Sheet with only attr/media rules and separate token_layer must still emit @layer components.
  mut only_variants = new_sheet(layer: "components", token_layer: "theme")
  _ = class_of(mut only_variants, Style(
    attr_variants: [attr_variant("[open]", VariantStyle(cursor: .some(.pointer)))],
    media_variants: [media_variant("min-width: 420px", VariantStyle(grid_cols: .some(3)))],
  ))
  print("ONLY_BEGIN")
  print("{css(only_variants)}")
  print("ONLY_END")
}
"##;

    let out = eval_stdout(source);
    let c1 = out
        .lines()
        .find_map(|l| l.strip_prefix("C1:"))
        .expect("C1 line");
    let c2 = out
        .lines()
        .find_map(|l| l.strip_prefix("C2:"))
        .expect("C2 line");
    assert_eq!(c1, c2, "deterministic class names for attr/media variants");
    assert!(c1.contains("attr-"), "c1: {c1}");
    assert!(c1.contains("media-"), "c1: {c1}");

    let sheet_start = out.find("SHEET_BEGIN\n").expect("SHEET_BEGIN") + "SHEET_BEGIN\n".len();
    let sheet_end = out.find("\nSHEET_END").expect("SHEET_END");
    let sheet_css = &out[sheet_start..sheet_end];

    assert!(
        sheet_css.contains("@layer theme {"),
        "expected @layer theme:\n{sheet_css}"
    );
    assert!(
        sheet_css.contains("@layer components {"),
        "expected @layer components:\n{sheet_css}"
    );
    assert_eq!(
        sheet_css
            .matches("[data-multiline=\"true\"] { white-space: pre-wrap; }")
            .count(),
        1,
        "expected deduplicated [data-multiline=\"true\"] rule:\n{sheet_css}"
    );
    assert_eq!(
        sheet_css
            .matches("[aria-pressed=\"true\"] { background-color: var(--accent); }")
            .count(),
        1,
        "expected deduplicated [aria-pressed=\"true\"] rule:\n{sheet_css}"
    );
    assert_eq!(
        sheet_css
            .matches("[open] { border-color: var(--surface); }")
            .count(),
        1,
        "expected deduplicated [open] rule:\n{sheet_css}"
    );
    assert_eq!(
        sheet_css
            .matches("[open][data-active=\"true\"] { opacity: 1; }")
            .count(),
        1,
        "expected deduplicated chained attr rule:\n{sheet_css}"
    );

    // Custom @media (min-width: 300px) normalized and grouped into a single block with deduplicated grid-cols-2.
    assert_eq!(
        sheet_css.matches("@media (min-width: 300px) {").count(),
        1,
        "expected single grouped @media (min-width: 300px) block:\n{sheet_css}"
    );
    assert_eq!(
        sheet_css
            .matches("grid-template-columns: repeat(2, minmax(0, 1fr));")
            .count(),
        1,
        "expected deduplicated grid-cols-2 across paren and bare query:\n{sheet_css}"
    );
    assert!(
        sheet_css.contains("gap: 12px;"),
        "expected gap: 12px inside normalized @media (min-width: 300px):\n{sheet_css}"
    );
    assert!(
        sheet_css.contains("@media (min-width: 300px) and (max-width: 800px) {"),
        "expected compound @media query:\n{sheet_css}"
    );
    assert!(
        sheet_css.contains("@media print {"),
        "expected @media print:\n{sheet_css}"
    );

    // None of the rejected injection payloads may appear in the CSS.
    for forbidden in [
        "opacity: 0.1;",
        "opacity: 0.2;",
        "opacity: 0.3;",
        "opacity: 0.4;",
        "opacity: 0.6;",
        "opacity: 0.7;",
        "opacity: 0.8;",
        "opacity: 0.11;",
        "opacity: 0.22;",
        "opacity: 0.33;",
        "opacity: 0.44;",
        "opacity: 0.55;",
        "</style>",
        "<script>",
        "color: red",
    ] {
        assert!(
            !sheet_css.contains(forbidden),
            "injection payload `{forbidden}` leaked into CSS:\n{sheet_css}"
        );
    }

    // Separate token_layer with only attr/media rules still wraps them in @layer components.
    let only_start = out.find("ONLY_BEGIN\n").expect("ONLY_BEGIN") + "ONLY_BEGIN\n".len();
    let only_end = out.find("\nONLY_END").expect("ONLY_END");
    let only_css = &out[only_start..only_end];
    assert!(
        !only_css.contains("@layer theme"),
        "no tokens should omit @layer theme:\n{only_css}"
    );
    assert!(
        only_css.contains("@layer components {"),
        "attr/media rules must be wrapped in @layer components:\n{only_css}"
    );
    assert!(
        only_css.contains("[open] { cursor: pointer; }"),
        "only_css:\n{only_css}"
    );
    assert!(
        only_css.contains("@media (min-width: 420px) {"),
        "only_css:\n{only_css}"
    );
}


