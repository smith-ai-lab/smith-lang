---
type: specification
title: Markdown
description: std.markdown, an XSS-hardened CommonMark-essentials-to-HTML renderer built on std.html.
status: built
built:
  - "`std.markdown`, written in Smith, with `render_html`, `render`, and `write` rendering headings, paragraphs, inline formatting, fenced code blocks, lists, links, blockquotes, horizontal rules, and GFM pipe tables through `std.html`"
---

# Markdown

The module `std.markdown` renders Markdown text into safe HTML through [`std.html`](html.md). Every text node and attribute is HTML-escaped, raw HTML tags in the input are escaped as text, and link destinations are validated with `check_link` so unsafe schemes never appear in an `href`.

```
fn write(src: str) <Markup, Alloc>
fn render(src: str) -> Html <Alloc>
fn render_html(src: str) -> str <Alloc>
```

```
use std.html (article, render as render_page)
use std.markdown (render, render_html, write)

fn demo() <Alloc> {
  text = render_html("# Hello\n\n**Safe** [docs](https://smith.dev)")
  frag = render("Inline `code` and *emphasis*.")
  page = render_page() {
    article(class: "prose") {
      write("> Quoted **Markdown** inside a page.")
    }
  }
}
```

`text` is `"<h1>Hello</h1><p><strong>Safe</strong> <a href=\"https://smith.dev\">docs</a></p>"`.

## Safety

- **Raw HTML is always escaped.** All text and code content is written through `std.html.text`, so `&`, `<`, `>`, `"`, and `'` become `&amp;`, `&lt;`, `&gt;`, `&quot;`, and `&#39;`. Raw tags such as `<script>` or `<img onerror=...>` are never emitted as HTML.
- **Link destinations are allowlisted.** Each `[label](url)` link trims whitespace around `url` (and strips optional enclosing `<...>`), then checks it with `std.html.check_link`. Only `https:`, `http:`, `mailto:`, and relative URLs without whitespace or control characters become `<a href="...">`. Links with rejected schemes (such as `javascript:`, `data:`, or `vbscript:`) or empty destinations render their label safely without an `<a>` tag.
- **Bounded nesting.** Recursive blockquotes and inline formatting are capped at a fixed nesting depth, preventing stack or arena exhaustion on adversarially nested input.

## Supported syntax

- **Headings:** ATX headings `#` through `######` (`<h1>`..`<h6>`), with optional closing `#` sequences stripped.
- **Paragraphs:** Consecutive non-blank lines joined into `<p>...</p>`.
- **Inline formatting:** `**bold**` and `__bold__` (`<strong>`), `*italic*` and `_italic_` (`<em>`, avoiding intraword `_`), `` `code` `` and multi-backtick code spans (`<code>`), `~~strikethrough~~` (`<del>`), and backslash escapes for ASCII punctuation.
- **Fenced code blocks:** Three or more `` ` `` or `~` delimiters, emitting `<pre><code class="language-...">...</code></pre>` when a language word is given (with the attribute escaped) or `<pre><code>...</code></pre>` otherwise.
- **Lists:** Unordered lists (`- `, `* `, `+ ` -> `<ul><li>...</li></ul>`) and ordered lists (`1. `, `2) ` -> `<ol><li>...</li></ol>`).
- **Links:** `[label](url)` with nested inline formatting in the label and balanced parentheses in the destination.
- **Blockquotes:** `> ...` lines (`<blockquote>...</blockquote>`), including nested blockquotes.
- **Horizontal rules:** `---`, `***`, or `___` (`<hr>`).
- **GFM pipe tables:** Header row, delimiter row (`| --- | :--- | :---: | ---: |`), and body rows (`<table><thead>...</thead><tbody>...</tbody></table>`).

## The forms

| Written | Gives |
| --- | --- |
| `render_html(src)` | XSS-hardened HTML as a `str` |
| `render(src)` | XSS-hardened HTML as a `std.html.Html` |
| `write(src)` | Writes rendered Markdown directly into an active `std.html.Markup` block |
