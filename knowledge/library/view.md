---
type: specification
title: View
description: std.view, a pure-Smith strict-subset HTML and inline SVG parser, Flexbox and Block CSS layout solver, and deepest-first hit-tester.
status: partial
built:
  - "strict-subset HTML and inline SVG DOM parser (`parse`) with `Node`, `Element`, `Attr`, `ParseError`, HTML entity unescaping, void and self-closing tags, and lookup helpers (`attr`, `element_attr`, `node_id`, `node_tag`)"
  - "zero-allocation Flexbox and Block CSS inline style parser (`parse_style`, `default_style`, `parse_color`) with `Style`, `Display`, `FlexDirection`, `JustifyContent`, `AlignItems`, `Edges`, and `Color`"
  - "deterministic Flexbox and Block layout solver (`layout`) producing `LayoutBox` and `Rect` trees with block flow, flex row/column, `flex-grow`/`flex-shrink`, `gap`, `justify-content`, `align-items`, deterministic text wrapping, inline `<svg>` sizing, and `display: none` omission"
  - "deepest-first hit-tester (`hit_test`, `Hit`, `hit_attr`) returning matched element tag, `id`, `Rect`, and attributes"
---

# View

The module `std.view` parses strict-subset HTML and inline SVG, parses Flexbox and Block CSS styles, computes exact bounding boxes, and performs deepest-first hit-testing. It requires only `<Alloc>` (and `parse_style` requires no effects at all), so it runs identically on native targets, WebAssembly, and headless tests.

```
use std.console (Console, print)
use std.view

fn main() <Console, Alloc> {
  html = "<div style=\"display: flex; gap: 10px\"><button id=\"ok\" data-smith-click=\"/save\" style=\"width: 80px; height: 32px\">Save</button></div>"
  match view.parse(html) {
    .ok(root) {
      box = view.layout(root, 640.0, 200.0)
      match view.hit_test(box, 20.0, 10.0) {
        .some(hit) { print("{hit.tag}#{hit.id}") }
        .none { print("miss") }
      }
    }
    .err(e) { print("parse error: {e}") }
  }
}
```

## Parsing HTML and inline SVG

`parse(html: str) -> Result[Node, ParseError] <Alloc>` parses semantic HTML elements, void and self-closing tags (`br`, `hr`, `img`, `input`, and inline SVG geometry tags `rect`, `circle`, `line`, `path`, `polyline`, `polygon`, `ellipse`), inline `<svg>` elements, attributes (`id`, `class`, `style`, `data-*`, `hx-*`, SVG geometry attributes), and text nodes with entity unescaping (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&#39;`, `&apos;`, `&nbsp;`, and numeric entities).

- `attr(node, name)` and `element_attr(el, name)` look up an attribute by case-insensitive name.
- `node_id(node)` and `node_tag(node)` return a node's `id` attribute or tag name.
- Output produced by [`std.html`](html.md) parses directly into `Node` trees.

## CSS style parsing

`parse_style(css: str) -> Style` parses inline CSS declarations without allocating:

- **Layout**: `display` (`block`, `flex`, `none`), `flex-direction` (`row`, `column`), `justify-content` (`start`/`flex-start`, `center`, `end`/`flex-end`, `space-between`, `space-around`), `align-items` (`start`/`flex-start`, `center`, `end`/`flex-end`, `stretch`), `flex-grow`, `flex-shrink`, `flex`, `gap` (`row-gap`, `column-gap`).
- **Sizing & spacing**: `width`, `height`, `min-width`, `min-height`, `max-width`, `max-height`, `padding` (1/2/3/4-value shorthand and `padding-top`/`right`/`bottom`/`left`), `margin` (1/2/3/4-value shorthand and `margin-top`/`right`/`bottom`/`left`).
- **Visual**: `color`, `background`/`background-color` (hex `#rgb`, `#rrggbb`, `#rrggbbaa`, including `#000000` True Black for AR waveguides, and named colors), `border-width`, `border-color`, `font-size`, `opacity`.

## Layout solver

`layout(root: Node, viewport_w: f32, viewport_h: f32) -> LayoutBox <Alloc>` computes absolute `(x, y, width, height)` bounding boxes (`Rect`) for every visible node:

- Block containers stack visible children vertically with margins, padding, and borders.
- Flex containers distribute remaining space with `flex-grow`, shrink overflowing items with `flex-shrink`, apply `gap`, align along the main axis with `justify-content`, and align along the cross axis with `align-items`.
- Text nodes measure and wrap deterministically from `font_size` without OS font metrics.
- Inline `<svg>` elements size from `style`, `width`/`height` attributes, or `viewBox`.
- Nodes with `display: none` are omitted from the laid-out tree.

## Hit-testing

`hit_test(box: LayoutBox, x: f32, y: f32) -> Option[Hit] <Alloc>` walks the laid-out tree deepest-first (topmost child first), skips `display: none` and raw text boxes, and returns a `Hit` carrying `tag`, `id`, `rect`, and `attrs`. `hit_attr(hit, name)` looks up interactive attributes such as `data-smith-click`, `data-on-*`, `data-swap`, or `href`.

## The forms

| Written | Is |
| --- | --- |
| `view.parse(html)` | Parses HTML/SVG into `Result[Node, ParseError]` |
| `view.attr(node, name)` | Looks up an attribute on a `Node` |
| `view.parse_style(css)` | Parses inline CSS declarations into a `Style` |
| `view.parse_color(text)` | Parses a hex or named color into `Option[Color]` |
| `view.layout(root, w, h)` | Solves Flexbox and Block layout into a `LayoutBox` tree |
| `view.hit_test(box, x, y)` | Deepest-first hit-test returning `Option[Hit]` |
| `view.hit_attr(hit, name)` | Looks up an attribute on a `Hit` |
