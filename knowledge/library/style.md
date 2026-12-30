---
type: specification
title: Style
description: std.style, typed Style values, typed CSS custom property tokens, readable atomic class names, whole-app deduplicated content-hashed CSS emission, and direct std.view resolution.
status: partial
built:
  - "typed `Color` (`rgb`, `rgba`, `transparent`, `hex`, `css_color`, `resolve_color`), `Length` (`px`, `rem`, `pct`, `auto_len`, `zero`, `css_length`, `resolve_length_px`), `Edges` (`all`, `xy`, `trbl`), `Filter` (`blur`, `saturate`, `glass`), `Display`, `FlexDir`, `Justify`, `Align`, `Position`, `Overflow`, `FontWeight`, `Shadow`, and `Transition`"
  - "typed `Style` and `VariantStyle` structs with named defaults supporting layout, grid, positioning, overflow, typography, visual, motion, and state/responsive variants (`hover`, `focus`, `focus_visible`, `active`, `dark`, `reduced_motion`, `sm`, `md`, `lg`) composable via normal struct update (`Style(..base, ...)`)"
  - "deduplicated `Sheet` (`new_sheet`, `class_of`, `mode_color`, `mode_length`, `css`, `hash`, `asset_path`) emitting `:root`, `@media (prefers-color-scheme: dark)` / `:root.dark`, custom attribute modes, readable atomic class rules with CSS selector escaping, optional `@layer` and class prefix, and deterministic 64-bit FNV-1a content hashing"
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

Because `Color`, `Length`, `Edges`, `VariantStyle`, and `Style` carry no effects and are `Copy`, theme tokens and reusable styles can be defined at the top level of a file and extended with normal struct update (`Style(..card, bg: .some(surface_800))`).

## Stylesheet emission and deduplication

`Sheet` collects all referenced tokens and atomic rules across an application:

- **`new_sheet(; layer, prefix)`** creates an empty sheet. Optional `layer` wraps all rules in `@layer <name> { ... }`; optional `prefix` prepends a prefix to emitted atomic class names.
- **`class_of(mut sheet, style)`** registers every atomic rule and referenced CSS variable token once and returns the space-separated `class` string for `std.html` elements. Identical declarations across components deduplicate to a single rule.
- **`mode_color(mut sheet, selector, token, value)`** and **`mode_length(mut sheet, selector, token, value)`** emit custom attribute or mode overrides (such as `[data-xr-active="true"] { --surface-900: transparent; }`).
- **`css(sheet)`** renders `:root` variables, `@media (prefers-color-scheme: dark)` and `:root.dark` token overrides, custom mode overrides, base atomic rules, pseudo-class rules (`:hover`, `:focus`, `:focus-visible`, `:active`), dark variant rules, `@media (prefers-reduced-motion: reduce)` rules, and responsive `@media (min-width: ...)` rules (`sm` 640px, `md` 768px, `lg` 1024px) with CSS selector escaping.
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
| `px(n)` / `rem(n)` / `pct(n)` / `auto_len()` / `zero()` | Concrete `Length` values |
| `css_length("--space-md", px(16.0))` | Typed `Length` custom property token |
| `all(l)` / `xy(x, y)` / `trbl(t, r, b, l)` | Four-sided `Edges` for `padding` and `margin` |
| `blur(px)` / `saturate(pct)` / `glass(blur_px, sat_pct)` | `Filter` values for `backdrop_filter` |
| `Style(..base, bg: .some(color))` | Composed style using normal struct update |
| `new_sheet(; layer, prefix)` | Empty deduplicated `Sheet` |
| `class_of(mut sheet, style)` | Registers atomic rules and tokens, returns space-separated `class` string |
| `mode_color(mut sheet, sel, tok, val)` / `mode_length(...)` | Registers a custom selector override for a token |
| `css(sheet)` / `hash(sheet)` / `asset_path(sheet)` | Emitted stylesheet, FNV-1a hex hash, and content-hashed asset path |
| `to_view_style(style; dark, root_px)` | Concrete `std.view.Style` resolved for light or dark mode |
