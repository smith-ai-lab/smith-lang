//! `std.markdown` XSS-hardened CommonMark-essentials-to-HTML rendering.

use smith::{lower, scalar};

use crate::Test;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "markdown_headings_paragraphs_and_hr",
        markdown_headings_paragraphs_and_hr,
    ),
    (
        "markdown_inline_formatting_and_escapes",
        markdown_inline_formatting_and_escapes,
    ),
    (
        "markdown_code_blocks_lists_blockquotes_and_tables",
        markdown_code_blocks_lists_blockquotes_and_tables,
    ),
    (
        "markdown_links_and_xss_hardening",
        markdown_links_and_xss_hardening,
    ),
    (
        "markdown_html_integration_and_edge_cases",
        markdown_html_integration_and_edge_cases,
    ),
];

pub const MACHINE: &[Test] = &[("markdown_cross_target_parity", markdown_cross_target_parity)];

fn run_stdout(source: &str) -> scalar::Outcome {
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for:\n{source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "non-zero status for:\n{source}");
    outcome
}

fn printed(source: &str) -> Vec<String> {
    let outcome = run_stdout(source);
    String::from_utf8(outcome.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

fn markdown_headings_paragraphs_and_hr() {
    let source = r########"
use std.console (Console, print)
use std.markdown (render_html)

fn main() <Console, Alloc> {
  print(render_html(""))
  print(render_html("   \n\t\n  "))
  print(render_html("# H1\n## H2 ##\n### H3\n#### H4\n##### H5\n###### H6"))
  print(render_html("####### Not a heading"))
  print(render_html("First line\nsecond line\n\nSecond paragraph"))
  print(render_html("---\n***\n___\n- - -"))
  print(render_html("# Title\r\n\r\nHello\r\nworld"))
}
"########;
    assert_eq!(
        printed(source),
        vec![
            "",
            "",
            "<h1>H1</h1><h2>H2</h2><h3>H3</h3><h4>H4</h4><h5>H5</h5><h6>H6</h6>",
            "<p>####### Not a heading</p>",
            "<p>First line",
            "second line</p><p>Second paragraph</p>",
            "<hr><hr><hr><hr>",
            "<h1>Title</h1><p>Hello",
            "world</p>",
        ]
    );
}

fn markdown_inline_formatting_and_escapes() {
    let source = r###"
use std.console (Console, print)
use std.markdown (render_html)

fn main() <Console, Alloc> {
  print(render_html("**bold** and __also bold__"))
  print(render_html("*italic* and _also italic_"))
  print(render_html("***bold italic*** and **bold with *italic* inside**"))
  print(render_html("~~struck~~ and `inline code`"))
  print(render_html("``code with ` backtick`` and ` <b>raw</b> `"))
  print(render_html("snake_case_name and foo__bar__baz"))
  print(render_html("escaped \\*not italic\\* and \\`not code\\`"))
  print(render_html("5 < 6 & 7 > 4 \"quoted\" 'single'"))
}
"###;
    assert_eq!(
        printed(source),
        vec![
            "<p><strong>bold</strong> and <strong>also bold</strong></p>",
            "<p><em>italic</em> and <em>also italic</em></p>",
            "<p><strong><em>bold italic</em></strong> and <strong>bold with <em>italic</em> inside</strong></p>",
            "<p><del>struck</del> and <code>inline code</code></p>",
            "<p><code>code with ` backtick</code> and <code>&lt;b&gt;raw&lt;/b&gt;</code></p>",
            "<p>snake_case_name and foo__bar__baz</p>",
            "<p>escaped *not italic* and `not code`</p>",
            "<p>5 &lt; 6 &amp; 7 &gt; 4 &quot;quoted&quot; &#39;single&#39;</p>",
        ]
    );
}

fn markdown_code_blocks_lists_blockquotes_and_tables() {
    let source = r###"
use std.console (Console, print)
use std.markdown (render_html)

fn main() <Console, Alloc> {
  print(render_html("```smith\nfn f() \{ a < b \}\n```"))
  print(render_html("~~~\nplain\n~~~"))
  print(render_html("```\n```"))
  print(render_html("- one\n* two\n+ **three**"))
  print(render_html("1. first\n2. second\n3. `third`"))
  print(render_html("> quoted line\n> > nested quote"))
  print(render_html("| Name | Score |\n| :--- | ---: |\n| **Ada** | `100` |\n| Bob | 90 |"))
}
"###;
    assert_eq!(
        printed(source),
        vec![
            "<pre><code class=\"language-smith\">fn f() { a &lt; b }",
            "</code></pre>",
            "<pre><code>plain",
            "</code></pre>",
            "<pre><code></code></pre>",
            "<ul><li>one</li><li>two</li><li><strong>three</strong></li></ul>",
            "<ol><li>first</li><li>second</li><li><code>third</code></li></ol>",
            "<blockquote><p>quoted line</p><blockquote><p>nested quote</p></blockquote></blockquote>",
            "<table><thead><tr><th>Name</th><th>Score</th></tr></thead><tbody><tr><td><strong>Ada</strong></td><td><code>100</code></td></tr><tr><td>Bob</td><td>90</td></tr></tbody></table>",
        ]
    );
}

fn markdown_links_and_xss_hardening() {
    let source = r###"
use std.console (Console, print)
use std.markdown (render_html)

fn main() <Console, Alloc> {
  // Safe link schemes and relative URLs
  print(render_html("[web](https://example.com/a?x=1&y=2)"))
  print(render_html("[http](http://example.com)"))
  print(render_html("[mail](mailto:hi@example.com)"))
  print(render_html("[abs](/docs/intro) [dot](./a.md) [up](../b.md) [frag](#top)"))
  print(render_html("[wiki](https://en.wikipedia.org/wiki/Smith_(language))"))
  print(render_html("[**bold** link](https://example.com)"))

  // XSS payloads: raw HTML tags must always be escaped
  print(render_html("<script>alert(1)</script>"))
  print(render_html("<img src=x onerror=alert(1)>"))
  print(render_html("<svg onload=\"alert(1)\">"))

  // XSS payloads: unsafe link schemes must be rejected
  print(render_html("[click](javascript:alert(1))"))
  print(render_html("[mixed](JaVaScRiPt:alert(1))"))
  print(render_html("[data](data:text/html,<script>alert(1)</script>)"))
  print(render_html("[vb](vbscript:msgbox(1))"))
  print(render_html("[tab](java\tscript:alert(1))"))
  print(render_html("[space](https://example.com\" onclick=\"alert(1))"))
  print(render_html("[quote](https://example.com\"onclick=\"alert(1))"))
  print(render_html("[empty]()"))

  // XSS payload in fenced code block language attribute
  print(render_html("```rust\"onclick=\"alert(1)\ncode\n```"))
}
"###;
    assert_eq!(
        printed(source),
        vec![
            "<p><a href=\"https://example.com/a?x=1&amp;y=2\">web</a></p>",
            "<p><a href=\"http://example.com\">http</a></p>",
            "<p><a href=\"mailto:hi@example.com\">mail</a></p>",
            "<p><a href=\"/docs/intro\">abs</a> <a href=\"./a.md\">dot</a> <a href=\"../b.md\">up</a> <a href=\"#top\">frag</a></p>",
            "<p><a href=\"https://en.wikipedia.org/wiki/Smith_(language)\">wiki</a></p>",
            "<p><a href=\"https://example.com\"><strong>bold</strong> link</a></p>",
            "<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>",
            "<p>&lt;img src=x onerror=alert(1)&gt;</p>",
            "<p>&lt;svg onload=&quot;alert(1)&quot;&gt;</p>",
            "<p>click</p>",
            "<p>mixed</p>",
            "<p>data</p>",
            "<p>vb</p>",
            "<p>tab</p>",
            "<p>space</p>",
            "<p><a href=\"https://example.com&quot;onclick=&quot;alert(1)\">quote</a></p>",
            "<p>empty</p>",
            "<pre><code class=\"language-rust&quot;onclick=&quot;alert(1)\">code",
            "</code></pre>",
        ]
    );
}

fn markdown_html_integration_and_edge_cases() {
    let source = r###"
use std.console (Console, print)
use std.html (article, insert, render as render_html_page)
use std.markdown (render, write)

fn main() <Console, Alloc> {
  frag = render("# Hi\n\n**Safe** <tag>")
  page = render_html_page() {
    article(class: "prose") {
      insert(frag)
    }
  }
  print("{page}")

  streamed = render_html_page() {
    article(class: "doc") {
      write("## Streamed\n\n- a\n- b")
    }
  }
  print("{streamed}")

  // UTF-8 multibyte text alongside Markdown syntax
  utf8_doc = render("# Café 🚀\n\n**日本語** and `λ`")
  print("{utf8_doc}")

  // Deeply nested blockquotes stay bounded and safe
  deep = render("> > > > > > > > > > > > > > > > > > <script>x</script>")
  print("{deep}")
}
"###;
    assert_eq!(
        printed(source),
        vec![
            "<article class=\"prose\"><h1>Hi</h1><p><strong>Safe</strong> &lt;tag&gt;</p></article>",
            "<article class=\"doc\"><h2>Streamed</h2><ul><li>a</li><li>b</li></ul></article>",
            "<h1>Café 🚀</h1><p><strong>日本語</strong> and <code>λ</code></p>",
            "<blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><blockquote><p>&gt; &lt;script&gt;x&lt;/script&gt;</p></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote></blockquote>",
        ]
    );
}

fn markdown_cross_target_parity() {
    let source = r###"
use std.console (Console, print)
use std.markdown (render_html)

fn main() <Console, Alloc> {
  doc = "# Title\n\nHello **world** & *Smith* `code` ~~old~~ [ok](https://smith.dev) [bad](javascript:alert(1))\n\n- one\n- two\n\n> <script>x</script>\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\n```smith\nx < y\n```"
  print(render_html(doc))
}
"###;
    let said = run_stdout(source);
    assert_eq!(
        String::from_utf8(said.stdout.clone()).unwrap(),
        "<h1>Title</h1><p>Hello <strong>world</strong> &amp; <em>Smith</em> <code>code</code> <del>old</del> <a href=\"https://smith.dev\">ok</a> bad</p><ul><li>one</li><li>two</li></ul><blockquote><p>&lt;script&gt;x&lt;/script&gt;</p></blockquote><table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table><pre><code class=\"language-smith\">x &lt; y\n</code></pre>\n"
    );
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &said);
    }
}
