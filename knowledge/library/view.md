---
type: specification
title: View
description: std.view, a pure-Smith strict-subset HTML and inline SVG parser, Flexbox and Block CSS layout solver, deepest-first hit-tester, 2D/text/SVG GPU renderer, waveguide AR framebuffer mode, and event-driven native window shell.
status: partial
built:
  - "strict-subset HTML and inline SVG DOM parser (`parse`) with `Node`, `Element`, `Attr`, `ParseError`, HTML entity unescaping, void and self-closing tags, and lookup helpers (`attr`, `element_attr`, `node_id`, `node_tag`)"
  - "zero-allocation Flexbox and Block CSS inline style parser (`parse_style`, `default_style`, `parse_color`) with `Style`, `Display`, `FlexDirection`, `JustifyContent`, `AlignItems`, `Edges`, and `Color`"
  - "deterministic Flexbox and Block layout solver (`layout`) producing `LayoutBox` and `Rect` trees with block flow, flex row/column, `flex-grow`/`flex-shrink`, `gap`, `justify-content`, `align-items`, deterministic text wrapping, inline `<svg>` sizing, and `display: none` omission"
  - "deepest-first hit-tester (`hit_test`, `Hit`, `hit_attr`) returning matched element tag, `id`, `Rect`, and attributes"
  - "2D painter's-order vertex builder (`build_paint_vertices`, `PaintVertex`) emitting NDC triangles for backgrounds, 4-edge borders, 5x7 bitmap text glyphs with layout-matching wrapping, inline `<svg>` primitives (`<rect>`, `<circle>`, `<line>`, `<path>` `M`/`L`/`H`/`V`/`Z`, `viewBox`, `translate`/`scale`), and monochrome waveguide AR mode preserving True Black `#000000`"
  - "`std.gpu` offscreen and waveguide framebuffer rendering (`render_offscreen`, `render_html_offscreen`, `render_waveguide`) compiling typed `PaintVertex` shaders and returning `[h, w]Vec4` framebuffers on GPU or under `gpu.cpu()`"
  - "event-driven `std.window` shell (`run_window`) running at 0 FPS / 0% CPU when idle, redrawing only on `.resize` or interactive `on_hit` updates, and exiting cleanly on `.close` or `.key_down(.escape)`"
---

# View

The module `std.view` parses strict-subset HTML and inline SVG, parses Flexbox and Block CSS styles, computes exact bounding boxes, performs deepest-first hit-testing, tessellates 2D UI, text, and inline SVG into `std.gpu` triangle vertices, renders offscreen and True-Black `#000000` monochrome waveguide AR framebuffers, and drives an event-driven `std.window` shell at 0 FPS when idle.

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

## Painting and inline SVG

`build_paint_vertices(root: LayoutBox, viewport_w: f32, viewport_h: f32; monochrome: bool = false) -> List[PaintVertex] <Alloc>` walks `root` in painter's order and emits normalized device coordinate (`[-1, 1]`) triangles (`PaintVertex { pos: Vec2, color: Vec4 }`):

- **Backgrounds & borders**: emits quads for non-transparent `background` colors (respecting inherited `opacity`) and four crisp edge quads when `border_width > 0`.
- **Bitmap text glyphs**: renders text nodes using a built-in 5×7 bitmap font scaled by `font_size` with horizontal run coalescing and word wrapping identical to `layout`.
- **Inline `<svg>`**: tessellates `<rect>`, `<circle>` (20-segment polygon fan + optional stroke), `<line>` (thickened quad using `stroke-width`), and `<path>` (`M`/`m`, `L`/`l`, `H`/`h`, `V`/`v`, `Z`/`z` fill fan and stroke quads), mapping `viewBox` coordinates and composing `transform` (`translate`, `scale`) across `<g>` and shape elements.
- **Monochrome waveguide AR mode (`monochrome: true`)**: converts non-zero luminance colors to monochrome green `(0.0, lum, 0.0, a)` while omitting `#000000` True Black quads so optical waveguides remain transparent on black.

## Offscreen and waveguide AR rendering

- `render_offscreen[h: Pos, w: Pos](root: LayoutBox; clear: Vec4 = vec4(0.0, 0.0, 0.0, 1.0), monochrome: bool = false) -> [h, w]Vec4 <Gpu, Alloc>` builds paint vertices, dispatches them through a typed [`std.gpu`](gpu.md) graphics pipeline inside `gpu.offscreen[h, w]`, and returns the exact `[h, w]Vec4` pixel framebuffer (working both on hardware GPUs and under `gpu.cpu()`).
- `render_html_offscreen[h: Pos, w: Pos](html_str: str; clear: Vec4 = vec4(0.0, 0.0, 0.0, 1.0), monochrome: bool = false) -> Result[[h, w]Vec4, ParseError] <Gpu, Alloc>` parses, lays out, and renders HTML/SVG in one call.
- `render_waveguide[h: Pos, w: Pos](html_str: str) -> Result[[h, w]Vec4, ParseError] <Gpu, Alloc>` renders HTML/SVG directly into a True-Black `#000000` monochrome waveguide framebuffer (for example `render_waveguide[200, 640](html)` for a 640×200 optical waveguide display).

## Event-driven native window

`run_window(title: str, width: u32, height: u32, initial_html: str, on_hit: fn(Hit) -> Option[str] <Alloc>; clear: Vec4 = vec4(0.0, 0.0, 0.0, 1.0), monochrome: bool = false) -> Result[(), ParseError] <Window, Gpu, Alloc, Diverge>` opens a native [`std.window`](window.md) and runs an event-driven loop at 0 FPS / 0% CPU while idle:

- Renders `initial_html` on `.redraw` through the `std.gpu` `PaintVertex` pipeline.
- Re-layouts and requests a single redraw on `.resize`.
- On left-button pointer press, runs `hit_test` and invokes `on_hit(hit)`; only when `on_hit` returns `.some(next_html)` does it re-parse, re-layout, and call `window.request_redraw`.
- Exits cleanly on `.close` or `.key_down(.escape)`.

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
| `view.build_paint_vertices(box, w, h; monochrome)` | Emits painter's-order NDC `List[PaintVertex]` triangles |
| `view.render_offscreen[h, w](box; clear, monochrome)` | Renders a `LayoutBox` into `[h, w]Vec4` via `std.gpu` |
| `view.render_html_offscreen[h, w](html; clear, monochrome)` | Parses, lays out, and renders HTML/SVG into `[h, w]Vec4` |
| `view.render_waveguide[h, w](html)` | Renders HTML/SVG into a True-Black `#000000` monochrome waveguide `[h, w]Vec4` |
| `view.run_window(title, w, h, html, on_hit; clear, monochrome)` | Runs an event-driven 0-FPS-idle native `std.window` shell |
