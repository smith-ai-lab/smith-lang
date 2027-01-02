---
type: specification
title: Style
description: std.style, typed Style values, typed CSS custom property tokens, readable atomic class names, whole-app deduplicated content-hashed CSS emission, and direct std.view resolution.
status: partial
built:
  - "typed `Color` (`rgb`, `rgba`, `transparent`, `hex`, `css_color`, `resolve_color`), `Length` (`px`, `rem`, `em`, `pct`, `vw`, `vh`, `svh`, `dvh`, `auto_len`, `zero`, `calc`, `clamp`, `min_len`, `max_len`, `env`, `css_length`, `resolve_length_px`), `Edges` (`all`, `xy`, `trbl`), `Filter` (`blur`, `saturate`, `glass`), `Display`, `FlexDir`, `FlexWrap`, `Justify`, `Align` (including `baseline`), `Position`, `Overflow`, `FontWeight`, `FontVariantNumeric`, `TextTransform`, `TextDecoration`, `TextWrap`, `TextAlign`, `WhiteSpace`, `OverflowWrap`, `Cursor`, `UserSelect`, `PointerEvents`, `Resize`, `Shadow`, `Transition`, `AttrVariant` (`attr_variant`), `MediaVariant` (`media_variant`), and `KeyframeStop` (`keyframe`)"
  - "typed `Style` and `VariantStyle` structs with named defaults supporting layout, `flex_wrap`, `order`, grid, positioning, overflow, typography (`font_family`, `font_size`, `font_weight`, `line_height`, `letter_spacing`, `font_variant_numeric`, `text_transform`, `text_decoration`, `text_wrap`, `text_align`, `white_space`, `overflow_wrap`, `truncate`), visual, per-side border widths (`border_top_width`, `border_right_width`, `border_bottom_width`, `border_left_width`), `outline_offset`, interaction (`cursor`, `user_select`, `pointer_events`, `resize`), motion (`transition`, `animation`, `animation_timeline`), state/responsive variants (`placeholder`, `hover`, `focus`, `focus_visible`, `focus_within`, `active`, `disabled`, `dark`, `reduced_motion`, `sm`, `md`, `lg`), attribute variants (`attr_variants`), and custom `@media` variants (`media_variants`) composable via normal struct update (`Style(..base, ...)`)"
  - "deduplicated `Sheet` (`new_sheet`, `class_of`, `supports_class_of`, `keyframes`, `mode_color`, `mode_length`, `css`, `hash`, `asset_path`) emitting `:root`, configurable dark/light attribute selectors (`theme_attr`), `@media (prefers-color-scheme: dark)` / `:root.dark` (or `:root:not([<attr>=\"light\"])` / `:root[<attr>=\"dark\"]`), custom attribute modes, readable atomic class rules with CSS selector escaping, attribute selector rules, custom `@media` blocks, `@keyframes`, `@supports`, optional `@layer` (with separate `token_layer` for tokens and `layer` for rules) and class prefix, CSS value/selector/query sanitization, and deterministic 64-bit FNV-1a content hashing"
  - "`to_view_style(style; dark, root_px) -> view.Style` resolving concrete light/dark token values and dark variant overrides directly into `std.view.Style` with zero CSS parsing"
---

# Style

The module `std.style` provides typed styles and CSS custom property tokens for both strict-CSP browser HTML ([`std.html`](html.md)) and native GPU / AR layout ([`std.view`](view.md)) from one `Style` value.

```
use std.console (Console, print)
use std.html (div, p, render, text)
use std.style (Style, VariantStyle, all, class_of, css, css_color, css_length, hex, new_sheet, px)

surface_900 = css_color("--surface-900", hex("#ffffff"), dark: .some(hex("#18181b")))
surface_800 = css_color("--surface-800", hex("#f4f4f5"), dark: .some(hex("#27272a")))
space_md = css_length("--space-md", px(16.0))

card = Style(
  display: .some(.flex),
  flex_dir: .some(.column),
  gap: .some(px(12.0)),
  padding: .some(all(space_md)),
  bg: .some(surface_900),
  hover: .some(VariantStyle(bg: .some(surface_800))),
)

fn main() <Console, Alloc> {
  mut sheet = new_sheet()
  card_cls = class_of(mut sheet, card)
  page = render() {
    div(class: card_cls) {
      p { text("Hello") }
    }
  }
  print("{page}\n{css(sheet)}")
}
```

## Typed tokens

CSS custom property tokens carry both their property name and their concrete values, and remain distinct types at compile time:

- **`css_color(name, light; dark)`** returns a `Color` holding the custom property name (such as `"--surface-900"`) and concrete light and optional dark `Rgba` values. Passing a `Length` token where a `Color` is expected is refused at compile time.
- **`css_length(name, value)`** returns a `Length` holding the custom property name (such as `"--space-md"`) and its concrete `LengthVal`.
- **`resolve_color(c; dark)`** and **`resolve_length_px(l; root_px)`** read the concrete value directly without parsing CSS.

Because `Color`, `Length`, `Edges`, `VariantStyle`, `AttrVariant`, `MediaVariant`, and `Style` carry no effects and are `Copy`, theme tokens, fluid lengths (`em`, `vw`, `vh`, `svh`, `dvh`, `clamp`, `calc`, `min_len`, `max_len`, `env`), and reusable styles can be defined at the top level of a file and extended with normal struct update (`Style(..card, bg: .some(surface_800))`).

## Stylesheet emission and deduplication

`Sheet` collects all referenced tokens and atomic rules across an application:

- **`new_sheet(; layer, prefix, theme_attr, token_layer)`** creates an empty sheet. Optional `layer` wraps rules (and tokens when `token_layer` is empty) in `@layer <name> { ... }`; optional `token_layer` wraps `:root`, dark-mode, and custom mode token declarations in a separate `@layer <token_layer> { ... }` block; optional `prefix` prepends a prefix to emitted atomic class names; optional `theme_attr` (such as `"data-theme"`) scopes dark-mode media queries to `:root:not([<attr>="light"])` and explicit dark overrides to `:root[<attr>="dark"]` instead of `:root` and `:root.dark`.
- **`class_of(mut sheet, style)`** registers every atomic rule and referenced CSS variable token once and returns the space-separated `class` string for `std.html` elements. Identical declarations across components deduplicate to a single rule.
- **`supports_class_of(mut sheet, condition, style)`** registers atomic rules wrapped in `@supports <condition> { ... }` (such as `"(animation-timeline: view())"`) and returns their space-separated `class` string.
- **`keyframes(mut sheet, name, stops)`** registers a deduplicated `@keyframes <name> { ... }` rule from typed `KeyframeStop` entries (`keyframe(offset, VariantStyle(...))`).
- **`mode_color(mut sheet, selector, token, value)`** and **`mode_length(mut sheet, selector, token, value)`** emit custom attribute or mode overrides (such as `[data-xr-active="true"] { --surface-900: transparent; }`).
- **`css(sheet)`** renders `:root` variables, dark token overrides, custom mode overrides, base atomic rules, pseudo-element and pseudo-class rules (`::placeholder`, `:hover`, `:focus`, `:focus-visible`, `:focus-within`, `:active`, `:disabled`), attribute variant rules (`.class[attr]`), dark variant rules, `@media (prefers-reduced-motion: reduce)` rules, responsive `@media (min-width: ...)` rules (`sm` 640px, `md` 768px, `lg` 1024px), custom `@media` rules (`media_variants`), `@keyframes` rules, and `@supports` rules with CSS selector escaping and value/selector/query sanitization (stripping or rejecting `{`, `}`, `;`, `<`, `>`, `\`, comment delimiters, and control bytes; `attr_variants` accepts only balanced `[...]` attribute selectors; `media_variants` normalizes bare `prop: val` queries such as `"min-width: 300px"` to `"(min-width: 300px)"`).
- **`hash(sheet)`** returns a deterministic 16-character lowercase hex FNV-1a content hash of `css(sheet)`.
- **`asset_path(sheet; prefix)`** returns `"{prefix}.{hash}.css"` (default prefix `"/assets/app"`).

HTML rendered with `class_of` uses only `class="..."` attributes, emitting zero inline `style="..."` attributes and zero `<style>` tags for strict Content Security Policy compliance.

## Native layout with `std.view`

`to_view_style(style; dark: false, root_px: 16.0) -> view.Style` converts a `Style` directly into a [`std.view.Style`](view.md) with zero allocation and zero CSS parsing. When `dark` is `true`, color tokens resolve to their dark values and any fields set in `style.dark` override the base style.

## The forms

| Written | Is |
| --- | --- |
| `hex("#18181b")` / `rgb(r, g, b)` / `rgba(r, g, b, a)` / `transparent()` | Concrete `Color` values |
| `css_color("--surface-900", light; dark)` | Typed `Color` custom property token with concrete light/dark values |
| `px(n)` / `rem(n)` / `em(n)` / `pct(n)` / `vw(n)` / `vh(n)` / `svh(n)` / `dvh(n)` / `auto_len()` / `zero()` | Concrete `Length` values |
| `calc(expr)` / `clamp(min, pref, max)` / `min_len(a, b)` / `max_len(a, b)` / `env(name; fallback)` | Fluid and CSS-expression `Length` values |
| `css_length("--space-md", px(16.0))` | Typed `Length` custom property token |
| `all(l)` / `xy(x, y)` / `trbl(t, r, b, l)` | Four-sided `Edges` for `padding` and `margin` |
| `blur(px)` / `saturate(pct)` / `glass(blur_px, sat_pct)` | `Filter` values for `backdrop_filter` |
| `attr_variant("[open]", VariantStyle(...))` | Attribute-scoped `AttrVariant` for `Style.attr_variants` |
| `media_variant("(min-width: 300px)", VariantStyle(...))` | Custom `@media` `MediaVariant` for `Style.media_variants` |
| `Style(..base, bg: .some(color))` | Composed style using normal struct update |
| `new_sheet(; layer, prefix, theme_attr, token_layer)` | Empty deduplicated `Sheet` |
| `class_of(mut sheet, style)` / `supports_class_of(mut sheet, cond, style)` | Registers atomic or `@supports` rules and tokens, returns space-separated `class` string |
| `keyframes(mut sheet, name, [keyframe("from", ...), keyframe("to", ...)])` | Registers a deduplicated `@keyframes` rule |
| `mode_color(mut sheet, sel, tok, val)` / `mode_length(...)` | Registers a custom selector override for a token |
| `css(sheet)` / `hash(sheet)` / `asset_path(sheet)` | Emitted stylesheet, FNV-1a hex hash, and content-hashed asset path |
| `to_view_style(style; dark, root_px)` | Concrete `std.view.Style` resolved for light or dark mode |
