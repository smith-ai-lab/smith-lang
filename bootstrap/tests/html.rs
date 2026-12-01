//! `std.html` writes a page, and every text in it is written so that it is
//! text and nothing else.
//!
//! The generator builds the texts and the reference that says what each must
//! become is written here, so the tests share nothing with the library.

use smith::target::Target;
use smith::{compile, lower, scalar};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "the_five_bytes_of_the_page_are_written_as_entities_and_nothing_else_is",
        the_five_bytes_of_the_page_are_written_as_entities_and_nothing_else_is,
    ),
    (
        "a_text_is_escaped_as_the_reference_escapes_it_part_one",
        a_text_is_escaped_as_the_reference_escapes_it_part_one,
    ),
    (
        "a_text_is_escaped_as_the_reference_escapes_it_part_two",
        a_text_is_escaped_as_the_reference_escapes_it_part_two,
    ),
    (
        "an_escaped_text_holds_no_byte_of_markup_that_the_text_did_not_have_as_an_entity",
        an_escaped_text_holds_no_byte_of_markup_that_the_text_did_not_have_as_an_entity,
    ),
    (
        "text_writes_a_text_as_the_reference_escapes_it",
        text_writes_a_text_as_the_reference_escapes_it,
    ),
    (
        "what_text_writes_holds_no_byte_of_markup_that_the_text_did_not_have_as_an_entity",
        what_text_writes_holds_no_byte_of_markup_that_the_text_did_not_have_as_an_entity,
    ),
    (
        "the_examples_of_the_page_give_the_pages_the_page_says",
        the_examples_of_the_page_give_the_pages_the_page_says,
    ),
    (
        "a_text_given_to_an_element_or_an_attribute_is_escaped_as_the_reference_escapes_it",
        a_text_given_to_an_element_or_an_attribute_is_escaped_as_the_reference_escapes_it,
    ),
    (
        "an_operation_of_markup_is_refused_outside_std_html_to_import_and_markup_is_refused_to_handle",
        an_operation_of_markup_is_refused_outside_std_html_to_import_and_markup_is_refused_to_handle,
    ),
    (
        "the_examples_of_the_page_build_for_every_target",
        the_examples_of_the_page_build_for_every_target,
    ),
    (
        "a_link_is_made_from_a_text_exactly_when_the_reference_says_it_runs_no_code",
        a_link_is_made_from_a_text_exactly_when_the_reference_says_it_runs_no_code,
    ),
    (
        "a_link_written_out_that_runs_code_is_refused_where_it_is_written_and_the_others_are_not",
        a_link_written_out_that_runs_code_is_refused_where_it_is_written_and_the_others_are_not,
    ),
    (
        "a_link_that_is_written_out_is_written_in_href_escaped",
        a_link_that_is_written_out_is_written_in_href_escaped,
    ),
    (
        "a_text_is_refused_where_a_link_is_taken",
        a_text_is_refused_where_a_link_is_taken,
    ),
    (
        "an_element_given_a_text_is_refused_and_so_is_one_given_no_block",
        an_element_given_a_text_is_refused_and_so_is_one_given_no_block,
    ),
    (
        "no_in_function_is_left_and_br_and_input_take_no_block",
        no_in_function_is_left_and_br_and_input_take_no_block,
    ),
    (
        "every_element_and_text_carry_markup_without_alloc",
        every_element_and_text_carry_markup_without_alloc,
    ),
    (
        "div_renders_with_attributes_children_and_beside_division",
        div_renders_with_attributes_children_and_beside_division,
    ),
];

/// What the page says a text becomes: `<`, `>`, `&`, `"`, and `'` are
/// written as the entities HTML writes them as, and every other character as
/// it is.
fn reference_escape(text: &str) -> String {
    let mut written = String::new();
    for c in text.chars() {
        match c {
            '<' => written += "&lt;",
            '>' => written += "&gt;",
            '&' => written += "&amp;",
            '"' => written += "&quot;",
            '\'' => written += "&#39;",
            c => written.push(c),
        }
    }
    written
}

/// The text a text of the reference becomes when each entity is read as the
/// character it stands for, or none when a `&` begins no entity.
fn reference_unescape(written: &str) -> Option<String> {
    let mut text = String::new();
    let mut rest = written;
    while let Some(c) = rest.chars().next() {
        if c == '&' {
            let (entity, stands_for) = [
                ("&lt;", '<'),
                ("&gt;", '>'),
                ("&amp;", '&'),
                ("&quot;", '"'),
                ("&#39;", '\''),
            ]
            .into_iter()
            .find(|(entity, _)| rest.starts_with(entity))?;
            text.push(stands_for);
            rest = &rest[entity.len()..];
        } else {
            text.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    Some(text)
}

/// The source of a Smith text that is `text`.
fn literal(text: &str) -> String {
    let mut written = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => written += "\\\"",
            '\\' => written += "\\\\",
            '{' => written += "\\{",
            '}' => written += "\\}",
            '\t' => written += "\\t",
            '\n' => written += "\\n",
            c => written.push(c),
        }
    }
    written + "\""
}

/// The lines a program that prints `escape` of each text prints.
fn escaped(texts: &[String]) -> Vec<String> {
    let mut body = String::new();
    for text in texts {
        body += &format!("  print(escape({}))\n", literal(text));
    }
    let source = format!(
        "use std.console (console, print)\nuse std.html (escape)\n\nfn main() <console, alloc> {{\n{body}}}\n"
    );
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "for {source}");
    let printed = String::from_utf8(outcome.stdout).unwrap();
    let lines: Vec<String> = printed.lines().map(str::to_string).collect();
    assert_eq!(lines.len(), texts.len(), "for {source}");
    lines
}

/// A text of the five bytes that are escaped, of pieces that read as an
/// entity already, of characters of one to four bytes, and of plain ones.
fn any_text(g: &mut Gen) -> String {
    const PIECES: &[&str] = &[
        "<", ">", "&", "\"", "'", "&lt;", "&amp;", "&#39;", "a", "z", " ", "é", "日", "😀", "0",
        "/", "=",
    ];
    (0..g.below(12)).map(|_| *g.pick(PIECES)).collect()
}

fn the_five_bytes_of_the_page_are_written_as_entities_and_nothing_else_is() {
    let texts: Vec<String> = ["<", ">", "&", "\"", "'", "", "plain", "a<b>c", "é<日>😀"]
        .map(String::from)
        .to_vec();
    assert_eq!(
        escaped(&texts),
        ["&lt;", "&gt;", "&amp;", "&quot;", "&#39;", "", "plain", "a&lt;b&gt;c", "é&lt;日&gt;😀"]
    );
}

fn a_text_is_escaped_as_the_reference_escapes_it(part: u64) {
    generate::check_part(
        8301,
        40,
        part,
        2,
        |g| (0..10).map(|_| any_text(g)).collect::<Vec<_>>(),
        |texts| {
            let expected: Vec<String> = texts.iter().map(|t| reference_escape(t)).collect();
            assert_eq!(escaped(texts), expected);
        },
    );
}

fn a_text_is_escaped_as_the_reference_escapes_it_part_one() {
    a_text_is_escaped_as_the_reference_escapes_it(0);
}

fn a_text_is_escaped_as_the_reference_escapes_it_part_two() {
    a_text_is_escaped_as_the_reference_escapes_it(1);
}

fn an_escaped_text_holds_no_byte_of_markup_that_the_text_did_not_have_as_an_entity() {
    generate::check(
        8302,
        8,
        |g| (0..10).map(|_| any_text(g)).collect::<Vec<_>>(),
        |texts| {
            for (text, written) in texts.iter().zip(escaped(texts)) {
                assert!(
                    !written.contains(['<', '>', '"', '\'']),
                    "{written:?} holds a byte of markup"
                );
                // Every `&` begins an entity, and reading them back gives the text.
                assert_eq!(reference_unescape(&written).as_deref(), Some(text.as_str()));
            }
        },
    );
}

fn text_writes_a_text_as_the_reference_escapes_it() {
    generate::check(
        8303,
        6,
        |g| (0..8).map(|_| any_text(g)).collect::<Vec<_>>(),
        |texts| {
            let calls: Vec<String> = texts.iter().map(|t| format!("text({})", literal(t))).collect();
            let expected: Vec<String> = texts.iter().map(|t| reference_escape(t)).collect();
            assert_eq!(shown("", &calls), expected);
        },
    );
}

fn what_text_writes_holds_no_byte_of_markup_that_the_text_did_not_have_as_an_entity() {
    generate::check(
        8304,
        6,
        |g| (0..8).map(|_| any_text(g)).collect::<Vec<_>>(),
        |texts| {
            let calls: Vec<String> = texts.iter().map(|t| format!("text({})", literal(t))).collect();
            for (text, line) in texts.iter().zip(shown("", &calls)) {
                assert!(!line.contains(['<', '>', '"', '\'']), "{line:?} holds a byte of markup");
                assert_eq!(reference_unescape(&line).as_deref(), Some(text.as_str()));
            }
        },
    );
}

/// The elements and the names that the programs below use.
const IMPORTS: &str = "use std.console (console, print)
use std.html (Html, LinkError, a, article, b, body, br, check_link, div, h1, h2, head, html, input, insert, li, link, markup, p, render, span, text, title, ul)
";

/// The lines a program prints that has the functions `functions` and, for each
/// of `calls`, renders the call as a page and prints it, as a page is read
/// through `Fmt`.
fn shown(functions: &str, calls: &[String]) -> Vec<String> {
    let mut body = String::new();
    for (i, call) in calls.iter().enumerate() {
        body += &format!("  page{i} = render() {{\n    {call}\n  }}\n  print(\"{{page{i}}}\")\n");
    }
    let source = format!("{IMPORTS}\n{functions}\nfn main() <console, alloc> {{\n{body}}}\n");
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "for {source}");
    let printed = String::from_utf8(outcome.stdout).unwrap();
    let lines: Vec<String> = printed.lines().map(str::to_string).collect();
    assert_eq!(lines.len(), calls.len(), "for {source}");
    lines
}

/// The functions of the examples of the page, each a component, and a call
/// of each with what the page says it writes.
const EXAMPLES: &str = "struct Note {
  title: str
  body: str
  pinned: bool
}

fn hello(name: str) <markup, alloc> {
  html() {
    head() {
      title { text(\"Hello\") }
    }
    body() {
      h1 { text(\"Hello, {name}\") }
      p { text(\"This page is written in Smith.\") }
    }
  }
}

fn mixed(name: str) <markup> {
  p() {
    text(\"Hello, \")
    b { text(name) }
    text(\"!\")
  }
}

fn links() <markup> {
  a(href: link(\"/notes/7\"), class: \"button\") { text(\"Open\") }
  input(name: \"title\", placeholder: \"Title\")
  br()
}

fn note_card(note: Note) <markup> {
  article(class: \"card\") {
    h2 { text(note.title) }
    p { text(note.body) }
    if note.pinned {
      span(class: \"badge\") { text(\"Pinned\") }
    }
  }
}

fn notes(all: List[Note]) <markup> {
  ul() {
    loop note in all {
      li() {
        note_card(note)
      }
    }
  }
}

fn layout(heading: str, inside: fn() <markup>) <markup> {
  html() {
    head() {
      title { text(heading) }
    }
    body() {
      h1 { text(heading) }
      inside()
    }
  }
}

fn about() <markup> {
  layout(\"About\") {
    p { text(\"Smith is a programming language.\") }
  }
}

fn frame(inside: Html) <markup> {
  span(class: \"frame\") {
    insert(inside)
  }
}

fn framed() <markup, alloc> {
  inside = render() {
    about()
  }
  frame(inside)
}
";

fn the_examples_of_the_page_give_the_pages_the_page_says() {
    let calls: Vec<String> = [
        "hello(\"Ana\")",
        "mixed(\"Ana\")",
        "links()",
        "notes([Note(title: \"a\", body: \"x\", pinned: true), Note(title: \"b\", body: \"y\", pinned: false)])",
        "about()",
        "framed()",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        shown(EXAMPLES, &calls),
        [
            "<html><head><title>Hello</title></head><body><h1>Hello, Ana</h1><p>This page is written in Smith.</p></body></html>",
            "<p>Hello, <b>Ana</b>!</p>",
            "<a href=\"/notes/7\" class=\"button\">Open</a><input name=\"title\" placeholder=\"Title\"><br>",
            "<ul><li><article class=\"card\"><h2>a</h2><p>x</p><span class=\"badge\">Pinned</span></article></li><li><article class=\"card\"><h2>b</h2><p>y</p></article></li></ul>",
            "<html><head><title>About</title></head><body><h1>About</h1><p>Smith is a programming language.</p></body></html>",
            "<span class=\"frame\"><html><head><title>About</title></head><body><h1>About</h1><p>Smith is a programming language.</p></body></html></span>",
        ]
    );
}

fn a_text_given_to_an_element_or_an_attribute_is_escaped_as_the_reference_escapes_it() {
    generate::check(
        8305,
        6,
        |g| (0..6).map(|_| any_text(g)).collect::<Vec<_>>(),
        |texts| {
            let mut calls = Vec::new();
            let mut expected = Vec::new();
            for t in texts {
                let (lit, e) = (literal(t), reference_escape(t));
                calls.push(format!("h1 {{ text({lit}) }}"));
                expected.push(format!("<h1>{e}</h1>"));
                // A text that is empty is what a parameter has by default, so it writes nothing.
                let attribute = |name: &str| if t.is_empty() { String::new() } else { format!(" {name}=\"{e}\"") };
                calls.push(format!("p(class: {lit}) {{ text(\"x\") }}"));
                expected.push(format!("<p{}>x</p>", attribute("class")));
                calls.push(format!("a(href: link(\"/x?a=1&b=2\"), id: {lit}) {{ text({lit}) }}"));
                expected.push(format!("<a href=\"/x?a=1&amp;b=2\"{}>{e}</a>", attribute("id")));
            }
            // An attribute that is the empty text is not written.
            calls.push("p(class: \"\") { text(\"x\") }".to_string());
            expected.push("<p>x</p>".to_string());
            assert_eq!(shown("", &calls), expected);
        },
    );
}

/// The examples of the page, written with `render` as the page writes them,
/// and `main` reaching each, so that every target builds them.
fn the_examples_of_the_page_build_for_every_target() {
    let source = "use std.html (Html, a, article, b, body, br, check_link, h1, h2, head, html, input, insert, li, link, markup, p, render, span, text, title, ul)

struct Note {
  title: str
  body: str
  pinned: bool
}

fn hello(name: str) -> Html <alloc> {
  render() {
    html() {
      head() {
        title { text(\"Hello\") }
      }
      body() {
        h1 { text(\"Hello, {name}\") }
        p { text(\"This page is written in Smith.\") }
      }
    }
  }
}

fn links() -> Html <alloc> {
  render() {
    p() {
      text(\"Hello, \")
      b { text(\"Ana\") }
    }
    a(href: link(\"/notes/7\"), class: \"button\") { text(\"Open\") }
    input(name: \"title\", placeholder: \"Title\")
    br()
  }
}

fn note_card(note: Note) <markup> {
  article(class: \"card\") {
    h2 { text(note.title) }
    p { text(note.body) }
    if note.pinned {
      span(class: \"badge\") { text(\"Pinned\") }
    }
  }
}

fn notes(all: List[Note]) -> Html <alloc> {
  render() {
    ul() {
      loop note in all {
        li() {
          note_card(note)
        }
      }
    }
  }
}

fn layout(heading: str, inside: fn() <markup>) -> Html <alloc> {
  render() {
    html() {
      head() {
        title { text(heading) }
      }
      body() {
        h1 { text(heading) }
        inside()
      }
    }
  }
}

fn about() -> Html <alloc> {
  layout(\"About\") {
    p { text(\"Smith is a programming language.\") }
  }
}

fn frame(inside: Html) -> Html <alloc> {
  render() {
    span(class: \"frame\") {
      insert(inside)
    }
  }
}

fn home() -> Html <alloc> {
  render() {
    a(href: link(\"/\")) { text(\"Home\") }
  }
}

fn profile(site: str) -> Html <alloc> {
  match check_link(site) {
    .ok(to) { render() { a(href: to) { text(\"Site\") } } }
    .err(e) { render() { p { text(\"{e}\") } } }
  }
}

fn main() <alloc> {
  one = hello(\"Ana\")
  two = links()
  three = notes([])
  four = frame(about())
  five = home()
  six = profile(\"javascript:alert(1)\")
}
";
    for target in Target::ALL {
        if let Err(e) = compile(source.as_bytes(), *target) {
            panic!("{e:?} on {target:?}");
        }
    }
}

/// The operations of `markup`, which only `std.html` calls and handles.
const OPERATIONS: [&str; 6] = ["start", "attribute", "emit", "include", "void", "end"];

/// The messages a program is refused with.
fn refused(source: &str) -> Vec<String> {
    match lower(source.as_bytes()) {
        Ok(_) => panic!("the program is accepted:\n{source}"),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

/// No function writes a text as HTML: an operation of `markup` is not imported
/// by a program, and the effect is not handled by one, so `render` is the only
/// handler.
fn an_operation_of_markup_is_refused_outside_std_html_to_import_and_markup_is_refused_to_handle() {
    for operation in OPERATIONS {
        let source = format!("use std.html ({operation})\n\nfn main() {{\n}}\n");
        let said = refused(&source);
        assert!(
            said.iter().any(|m| m.contains(&format!("`{operation}`")) && m.contains("private")),
            "{operation}: {said:?}"
        );
    }
    let handler = "use std.html (markup)

fn main() {
  with markup(start: fn(tag) { }, attribute: fn(name, value) { }, emit: fn(text) { }, include: fn(page) { }, void: { }, end: fn(tag) { })
}
";
    let said = refused(handler);
    assert!(said.iter().any(|m| m.contains("`markup`") && m.contains("private")), "{said:?}");
    // Every operation is named as one that is private, so none was left out.
    for operation in OPERATIONS {
        assert!(said.iter().any(|m| m.contains(&format!("`{operation}`"))), "{operation}: {said:?}");
    }
}

/// Whether the reference says a text is a link: it holds no space and no
/// control character, and it has no scheme, or its scheme is `http`, `https`,
/// or `mailto` in any case of its letters. A scheme is what stands before a
/// `:` that comes before any `/`, `?`, or `#`.
fn reference_is_a_link(text: &str) -> bool {
    if text.bytes().any(|b| b <= 32 || b == 127) {
        return false;
    }
    match text.find([':', '/', '?', '#']) {
        Some(at) if text.as_bytes()[at] == b':' => {
            matches!(text[..at].to_ascii_lowercase().as_str(), "http" | "https" | "mailto")
        }
        _ => true,
    }
}

/// A text that may be a link: with a scheme that runs code or that does not,
/// in any case of its letters, or with none, and the rest of a link, a space,
/// or a break.
fn any_link(g: &mut Gen) -> String {
    const SCHEMES: &[&str] = &[
        "", "http", "https", "mailto", "HTTP", "MailTo", "javascript", "JavaScript", "JAVASCRIPT", "data",
        "vbscript", "ftp", "tel", "a", "java\tscript", "httpx", "htt",
    ];
    const REST: &[&str] = &[
        "//x.org/a", "/notes/7", "?a:b", "#top", "x@y.org", "alert(1)", "é", "a:b", "x y", "\n", "",
    ];
    let rest = *g.pick(REST);
    match g.below(3) {
        0 => rest.to_string(),
        _ => format!("{}:{rest}", g.pick(SCHEMES)),
    }
}

/// A program that has `functions` and runs `lines` in a function with `alloc`
/// and `console`, whose own imports are those of the tests above.
fn program_of(lines: &[String]) -> String {
    let mut body = String::new();
    for line in lines {
        body += &format!("  {line}\n");
    }
    format!("{IMPORTS}\nfn main() <console, alloc> {{\n{body}}}\n")
}

fn a_link_is_made_from_a_text_exactly_when_the_reference_says_it_runs_no_code() {
    generate::check(
        8306,
        3,
        |g| (0..8).map(|_| any_link(g)).collect::<Vec<_>>(),
        |texts| {
            let lines: Vec<String> = texts
                .iter()
                .map(|t| {
                    format!(
                        "match check_link({}) {{\n    .ok(l) {{ print(\"made\") }}\n    .err(e) {{ print(why(e)) }}\n  }}",
                        literal(t)
                    )
                })
                .collect();
            let source = program_of(&lines).replace(
                "\nfn main()",
                "\nfn why(e: LinkError) -> str {\n  match e {\n    .not_plain(t) { \"not_plain\" }\n    .scheme(t) { \"scheme\" }\n  }\n}\n\nfn main()",
            );
            let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
            let outcome = scalar::run(&lowered);
            assert_eq!(outcome.status, 0, "for {source}");
            let printed = String::from_utf8(outcome.stdout).unwrap();
            for (text, line) in texts.iter().zip(printed.lines()) {
                let plain = !text.bytes().any(|b| b <= 32 || b == 127);
                let expected = match (reference_is_a_link(text), plain) {
                    (true, _) => "made",
                    (false, false) => "not_plain",
                    (false, true) => "scheme",
                };
                assert_eq!(line, expected, "{text:?}");
            }
            assert_eq!(printed.lines().count(), texts.len(), "for {source}");
        },
    );
}

/// The messages a program is refused with, or none when it is built.
fn messages(source: &str) -> Vec<String> {
    smith::check(source.as_bytes())
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.message)
        .collect()
}

fn a_link_written_out_that_runs_code_is_refused_where_it_is_written_and_the_others_are_not() {
    generate::check(
        8307,
        10,
        any_link,
        |text| {
            let source = format!(
                "use std.html (a, link, render)\n\nfn main() <alloc> {{\n  page = render() {{\n    a(href: link({})) {{ }}\n  }}\n  same = page\n}}\n",
                literal(text)
            );
            let said = messages(&source);
            if reference_is_a_link(text) {
                assert!(said.iter().all(|m| !m.contains("runs_no_code") && !m.contains("plain")), "{said:?} for {source}");
            } else {
                assert!(
                    said.iter().any(|m| m.contains("runs_no_code") || m.contains("plain")),
                    "{said:?} for {source}"
                );
            }
        },
    );
}

fn a_link_that_is_written_out_is_written_in_href_escaped() {
    let calls: Vec<String> = [
        "a(href: link(\"/notes/7?a=1&b=2\")) { text(\"Open\") }",
        "a(href: link(\"mailto:ana@example.org\")) { text(\"Write\") }",
        "a(href: link(\"HTTPS://example.org/\\\"x\"), class: \"button\") { text(\"Open\") }",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        shown("", &calls),
        [
            "<a href=\"/notes/7?a=1&amp;b=2\">Open</a>",
            "<a href=\"mailto:ana@example.org\">Write</a>",
            "<a href=\"HTTPS://example.org/&quot;x\" class=\"button\">Open</a>",
        ]
    );
}

fn a_text_is_refused_where_a_link_is_taken() {
    generate::check(
        8308,
        6,
        any_link,
        |text| {
            let source = format!(
                "use std.html (a, a, render)\n\nfn main() <alloc> {{\n  page = render() {{\n    a(href: {}) {{ }}\n    a(href: {}) {{ }}\n  }}\n  same = page\n}}\n",
                literal(text),
                literal(text)
            );
            let said = messages(&source);
            assert!(said.iter().filter(|m| m.contains("`Link`")).count() >= 2, "{said:?} for {source}");
        },
    );
}

const ELEMENTS: &[&str] =
    &["html", "head", "title", "body", "h1", "h2", "p", "b", "span", "div", "ul", "li", "article", "a"];

fn an_element_given_a_text_is_refused_and_so_is_one_given_no_block() {
    generate::check(
        8309,
        10,
        |g| *g.pick(ELEMENTS),
        |element| {
            let href = if *element == "a" { ", href: link(\"/x\")" } else { "" };
            let text = format!(
                "use std.html ({element}, link, render)\n\nfn main() <alloc> {{\n  page = render() {{\n    {element}(\"Hi\"{href}) {{ }}\n  }}\n  same = page\n}}\n"
            );
            let said = messages(&text);
            assert!(said.iter().any(|m| m.contains(&format!("of `{element}` is given by name"))), "{said:?} for {text}");
            let href = if *element == "a" { "href: link(\"/x\")" } else { "" };
            let neither = format!(
                "use std.html ({element}, link, render)\n\nfn main() <alloc> {{\n  page = render() {{\n    {element}({href})\n  }}\n  same = page\n}}\n"
            );
            let said = messages(&neither);
            assert!(said.iter().any(|m| m.contains(&format!("`{element}`")) && m.contains("`block`")), "{said:?} for {neither}");
        },
    );
}

fn no_in_function_is_left_and_br_and_input_take_no_block() {
    for element in ELEMENTS {
        let source = format!("use std.html (in_{element})\n\nfn main() {{\n}}\n");
        let said = refused(&source);
        assert!(said.iter().any(|m| m.contains(&format!("`in_{element}`"))), "{said:?}");
    }
    for element in ["br", "input"] {
        let source = format!(
            "use std.html ({element}, render)\n\nfn main() <alloc> {{\n  page = render() {{\n    {element}() {{ }}\n  }}\n  same = page\n}}\n"
        );
        let said = messages(&source);
        assert!(said.iter().any(|m| m.contains(&format!("`{element}`"))), "{said:?} for {source}");
    }
}

fn every_element_and_text_carry_markup_without_alloc() {
    let component = "fn all_elements(t: str, attr: str) <markup> {
  html(class: attr) {
    head {
      title { text(t) }
    }
    body {
      h1 { text(t) }
      h2 { text(t) }
      article(class: attr) {
        div(class: attr, id: attr) {
          p {
            b { text(t) }
            span(id: attr) { text(t) }
          }
        }
        ul {
          li {
            a(href: link(\"/x?a=1&b=2\"), class: attr) { text(t) }
          }
        }
        br(class: attr)
        input(name: attr, value: t)
      }
    }
  }
}
";
    generate::check(
        8310,
        5,
        |g| (any_text(g), any_text(g)),
        |(t, attr)| {
            let et = reference_escape(t);
            let ea = reference_escape(attr);
            let a_attr = |name: &str, val: &str, esc: &str| {
                if val.is_empty() { String::new() } else { format!(" {name}=\"{esc}\"") }
            };
            let class = a_attr("class", attr, &ea);
            let id = a_attr("id", attr, &ea);
            let name = a_attr("name", attr, &ea);
            let value = a_attr("value", t, &et);
            let expected = format!(
                "<html{class}><head><title>{et}</title></head><body><h1>{et}</h1><h2>{et}</h2>\
                 <article{class}><div{class}{id}><p><b>{et}</b><span{id}>{et}</span></p></div>\
                 <ul><li><a href=\"/x?a=1&amp;b=2\"{class}>{et}</a></li></ul>\
                 <br{class}><input{name}{value}></article></body></html>"
            );
            let call = format!("all_elements({}, {})", literal(t), literal(attr));
            assert_eq!(shown(component, &[call]), [expected]);
        },
    );
}

fn div_renders_with_attributes_children_and_beside_division() {
    let source = "\
use std.bits (i32)
use std.console (console, print)
use std.html (Html, div, markup, p, render, text)

fn card(label: str) <markup> {
  div(class: \"card\") {
    p { text(label) }
  }
}

fn page(a: i32, b: i32) -> Html <alloc>
  requires b != 0
  requires not (a == -2147483648 and b == -1)
{
  q1 = a / b
  q2 = Div.div(a, b)
  render() {
    div(class: \"outer\", id: \"main\") {
      card(\"Hi\")
      div {
        p { text(\"{q1} {q2}\") }
      }
    }
  }
}

fn main() <console, alloc> {
  full = page(20, 4)
  print(\"{full}\")
  simple = render() {
    div(class: \"card\") { p { text(\"Hi\") } }
  }
  print(\"{simple}\")
}
";
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "for {source}");
    let printed = String::from_utf8(outcome.stdout).unwrap();
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(
        lines,
        [
            "<div class=\"outer\" id=\"main\"><div class=\"card\"><p>Hi</p></div><div><p>5 5</p></div></div>",
            "<div class=\"card\"><p>Hi</p></div>",
        ]
    );
}


