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
    (
        "attr_and_bool_attr_render_escaped_values_and_flags",
        attr_and_bool_attr_render_escaped_values_and_flags,
    ),
    (
        "invalid_and_unsafe_attr_names_are_refused_at_compile_time",
        invalid_and_unsafe_attr_names_are_refused_at_compile_time,
    ),
    (
        "check_attr_and_check_bool_attr_validate_runtime_names",
        check_attr_and_check_bool_attr_validate_runtime_names,
    ),
    (
        "semantic_html_elements_render_without_alloc",
        semantic_html_elements_render_without_alloc,
    ),
    (
        "inline_svg_elements_render_valid_html5_and_without_alloc",
        inline_svg_elements_render_valid_html5_and_without_alloc,
    ),
    (
        "el_and_void_el_render_valid_tags_and_refuse_invalid_or_unsafe_tags",
        el_and_void_el_render_valid_tags_and_refuse_invalid_or_unsafe_tags,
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
        "use std.console (Console, print)\nuse std.html (escape)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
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
const IMPORTS: &str = "use std.console (Console, print)
use std.html (Html, LinkError, Markup, a, article, b, body, br, check_link, div, h1, h2, head, html, input, insert, li, link, p, render, span, text, title, ul)
";

/// The lines a program prints that has the functions `functions` and, for each
/// of `calls`, renders the call as a page and prints it, as a page is read
/// through `Fmt`.
fn shown(functions: &str, calls: &[String]) -> Vec<String> {
    let mut body = String::new();
    for (i, call) in calls.iter().enumerate() {
        body += &format!("  page{i} = render() {{\n    {call}\n  }}\n  print(\"{{page{i}}}\")\n");
    }
    let source = format!("{IMPORTS}\n{functions}\nfn main() <Console, Alloc> {{\n{body}}}\n");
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

fn hello(name: str) <Markup, Alloc> {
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

fn mixed(name: str) <Markup> {
  p() {
    text(\"Hello, \")
    b { text(name) }
    text(\"!\")
  }
}

fn links() <Markup> {
  a(href: link(\"/notes/7\"), class: \"button\") { text(\"Open\") }
  input(name: \"title\", placeholder: \"Title\")
  br()
}

fn note_card(note: Note) <Markup> {
  article(class: \"card\") {
    h2 { text(note.title) }
    p { text(note.body) }
    if note.pinned {
      span(class: \"badge\") { text(\"Pinned\") }
    }
  }
}

fn notes(all: List[Note]) <Markup> {
  ul() {
    loop note in all {
      li() {
        note_card(note)
      }
    }
  }
}

fn layout(heading: str, inside: fn() <Markup>) <Markup> {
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

fn about() <Markup> {
  layout(\"About\") {
    p { text(\"Smith is a programming language.\") }
  }
}

fn frame(inside: Html) <Markup> {
  span(class: \"frame\") {
    insert(inside)
  }
}

fn framed() <Markup, Alloc> {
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
    let source = "use std.html (Html, Markup, a, article, attr, b, body, bool_attr, br, button, check_link, h1, h2, head, html, input, insert, li, link, link_attr, p, path, render, section, span, svg, text, title, ul)

struct Note {
  title: str
  body: str
  pinned: bool
}

fn hello(name: str) -> Html <Alloc> {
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

fn links() -> Html <Alloc> {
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

fn note_card(note: Note) <Markup> {
  article(class: \"card\") {
    h2 { text(note.title) }
    p { text(note.body) }
    if note.pinned {
      span(class: \"badge\") { text(\"Pinned\") }
    }
  }
}

fn notes(all: List[Note]) -> Html <Alloc> {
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

fn layout(heading: str, inside: fn() <Markup>) -> Html <Alloc> {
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

fn about() -> Html <Alloc> {
  layout(\"About\") {
    p { text(\"Smith is a programming language.\") }
  }
}

fn frame(inside: Html) -> Html <Alloc> {
  render() {
    span(class: \"frame\") {
      insert(inside)
    }
  }
}

fn home() -> Html <Alloc> {
  render() {
    a(href: link(\"/\")) { text(\"Home\") }
  }
}

fn profile(site: str) -> Html <Alloc> {
  match check_link(site) {
    .ok(to) { render() { a(href: to) { text(\"Site\") } } }
    .err(e) { render() { p { text(\"{e}\") } } }
  }
}

fn interactive_widget() -> Html <Alloc> {
  render() {
    section(attrs: [attr(\"aria-label\", \"Actions\")]) {
      button(
        type: \"submit\",
        attrs: [
          attr(\"data-hx-post\", \"/items\"),
          bool_attr(\"disabled\"),
          link_attr(\"formaction\", link(\"/items\")),
        ],
      ) {
        svg(view_box: \"0 0 24 24\") {
          path(d: \"M0 0L24 24\", stroke: \"currentColor\")
        }
        text(\"Add\")
      }
    }
  }
}

fn main() <Alloc> {
  one = hello(\"Ana\")
  two = links()
  three = notes([])
  four = frame(about())
  five = home()
  six = profile(\"javascript:alert(1)\")
  seven = interactive_widget()
}
";
    for target in Target::ALL {
        if let Err(e) = compile(source.as_bytes(), *target) {
            panic!("{e:?} on {target:?}");
        }
    }
}

/// The operations of `markup`, which only `std.html` calls and handles.
const OPERATIONS: [&str; 7] = ["start", "attribute", "flag", "emit", "include", "void", "end"];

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
    let handler = "use std.html (Markup)

fn main() {
  with Markup(start: fn(tag) { }, attribute: fn(name, value) { }, flag: fn(name) { }, emit: fn(text) { }, include: fn(page) { }, void: { }, end: fn(tag) { })
}
";
    let said = refused(handler);
    assert!(said.iter().any(|m| m.contains("`Markup`") && m.contains("private")), "{said:?}");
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
    format!("{IMPORTS}\nfn main() <Console, Alloc> {{\n{body}}}\n")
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
                "use std.html (a, link, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    a(href: link({})) {{ }}\n  }}\n  same = page\n}}\n",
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
                "use std.html (a, a, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    a(href: {}) {{ }}\n    a(href: {}) {{ }}\n  }}\n  same = page\n}}\n",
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
                "use std.html ({element}, link, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    {element}(\"Hi\"{href}) {{ }}\n  }}\n  same = page\n}}\n"
            );
            let said = messages(&text);
            assert!(said.iter().any(|m| m.contains(&format!("of `{element}` is given by name"))), "{said:?} for {text}");
            let href = if *element == "a" { "href: link(\"/x\")" } else { "" };
            let neither = format!(
                "use std.html ({element}, link, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    {element}({href})\n  }}\n  same = page\n}}\n"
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
            "use std.html ({element}, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    {element}() {{ }}\n  }}\n  same = page\n}}\n"
        );
        let said = messages(&source);
        assert!(said.iter().any(|m| m.contains(&format!("`{element}`"))), "{said:?} for {source}");
    }
}

fn every_element_and_text_carry_markup_without_alloc() {
    let component = "fn all_elements(t: str, attr: str) <Markup> {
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
use std.console (Console, print)
use std.html (Html, Markup, div, p, render, text)

fn card(label: str) <Markup> {
  div(class: \"card\") {
    p { text(label) }
  }
}

fn page(a: i32, b: i32) -> Html <Alloc>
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

fn main() <Console, Alloc> {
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

fn attr_and_bool_attr_render_escaped_values_and_flags() {
    let source = "\
use std.console (Console, print)
use std.html (attr, bool_attr, button, dialog, div, input, link, link_attr, render, text)

fn main() <Console, Alloc> {
  p1 = render() {
    button(
      type: \"submit\",
      class: \"btn\",
      attrs: [
        attr(\"data-hx-post\", \"/items?a=1&b=\\\"2\\\"\"),
        attr(\"aria-label\", \"Add <item>\"),
        attr(\"role\", \"button\"),
        attr(\"tabindex\", \"0\"),
        bool_attr(\"disabled\"),
      ],
    ) {
      text(\"Save\")
    }
  }
  print(\"{p1}\")

  p2 = render() {
    dialog(attrs: [bool_attr(\"open\"), attr(\"aria-labelledby\", \"dlg-title\")]) {
      div(attrs: [attr(\"data-empty\", \"\")]) { text(\"Body\") }
    }
  }
  print(\"{p2}\")

  p3 = render() {
    input(
      type: \"checkbox\",
      name: \"done\",
      attrs: [bool_attr(\"checked\"), bool_attr(\"required\"), bool_attr(\"hidden\")],
    )
    button(attrs: [link_attr(\"formaction\", link(\"/submit?x=1&y=2\"))]) { text(\"Go\") }
  }
  print(\"{p3}\")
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
            "<button type=\"submit\" class=\"btn\" data-hx-post=\"/items?a=1&amp;b=&quot;2&quot;\" aria-label=\"Add &lt;item&gt;\" role=\"button\" tabindex=\"0\" disabled>Save</button>",
            "<dialog open aria-labelledby=\"dlg-title\"><div data-empty=\"\">Body</div></dialog>",
            "<input name=\"done\" type=\"checkbox\" checked required hidden><button formaction=\"/submit?x=1&amp;y=2\">Go</button>",
        ]
    );
}

fn invalid_and_unsafe_attr_names_are_refused_at_compile_time() {
    let bad_names = [
        "",
        "1data",
        "-data",
        "data id",
        "data=id",
        "data>id",
        "data/id",
        "data\"id",
        "data'id",
    ];
    for name in bad_names {
        let source = format!(
            "use std.html (attr, div, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    div(attrs: [attr({}, \"x\")]) {{ }}\n  }}\n  same = page\n}}\n",
            literal(name)
        );
        let said = messages(&source);
        assert!(
            said.iter().any(|m| m.contains("valid_attr_name")),
            "expected valid_attr_name refusal for {name:?}: {said:?}"
        );
    }

    let unsafe_names = [
        "onclick",
        "ONCLICK",
        "onLoad",
        "onmouseover",
        "on",
        "srcdoc",
        "SRCDOC",
        "style",
        "STYLE",
        "href",
        "HREF",
        "src",
        "action",
        "formaction",
        "xlink:href",
        "data",
        "DATA",
        "poster",
        "POSTER",
    ];
    for name in unsafe_names {
        let source = format!(
            "use std.html (attr, div, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    div(attrs: [attr({}, \"x\")]) {{ }}\n  }}\n  same = page\n}}\n",
            literal(name)
        );
        let said = messages(&source);
        assert!(
            said.iter().any(|m| m.contains("safe_attr_name")),
            "expected safe_attr_name refusal for {name:?}: {said:?}"
        );
    }

    // `bool_attr` also refuses event handlers and invalid names.
    let bad_bool = "use std.html (bool_attr, div, render)\n\nfn main() <Alloc> {\n  page = render() {\n    div(attrs: [bool_attr(\"onclick\")]) { }\n  }\n  same = page\n}\n";
    let said = messages(bad_bool);
    assert!(said.iter().any(|m| m.contains("safe_attr_name")), "{said:?}");

    // `link_attr` refuses event handlers, `srcdoc`, and `style`, and enforces `Link` safety.
    for bad_link_name in ["onclick", "srcdoc", "style"] {
        let bad_link_attr = format!(
            "use std.html (div, link, link_attr, render)\n\nfn main() <Alloc> {{\n  page = render() {{\n    div(attrs: [link_attr({}, link(\"/ok\"))]) {{ }}\n  }}\n  same = page\n}}\n",
            literal(bad_link_name)
        );
        let said = messages(&bad_link_attr);
        assert!(
            said.iter().any(|m| m.contains("safe_link_attr_name")),
            "expected safe_link_attr_name refusal for {bad_link_name:?}: {said:?}"
        );
    }
}

fn check_attr_and_check_bool_attr_validate_runtime_names() {
    let source = "\
use std.console (Console, print)
use std.html (AttrError, check_attr, check_bool_attr, div, render, text)

fn label_err(e: AttrError) -> str {
  match e {
    .invalid_name(_) { \"invalid\" }
    .unsafe_name(_) { \"unsafe\" }
  }
}

fn main() <Console, Alloc> {
  match check_attr(\"data-hx-swap\", \"outerHTML\") {
    .ok(a) {
      page = render() { div(attrs: [a]) { text(\"ok\") } }
      print(\"{page}\")
    }
    .err(e) { print(label_err(e)) }
  }
  match check_attr(\"bad name\", \"1\") {
    .ok(_) { print(\"ok\") }
    .err(e) { print(label_err(e)) }
  }
  match check_attr(\"onClick\", \"alert(1)\") {
    .ok(_) { print(\"ok\") }
    .err(e) { print(label_err(e)) }
  }
  match check_bool_attr(\"disabled\") {
    .ok(a) {
      page = render() { div(attrs: [a]) { text(\"off\") } }
      print(\"{page}\")
    }
    .err(e) { print(label_err(e)) }
  }
  match check_bool_attr(\"href\") {
    .ok(_) { print(\"ok\") }
    .err(e) { print(label_err(e)) }
  }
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
            "<div data-hx-swap=\"outerHTML\">ok</div>",
            "invalid",
            "unsafe",
            "<div disabled>off</div>",
            "unsafe",
        ]
    );
}

fn semantic_html_elements_render_without_alloc() {
    let source = "\
use std.console (Console, print)
use std.html (
  Markup, aside, button, details, dialog, footer, form, h3, h4, header, label,
  link, main as html_main, nav, option, render, section, select, small, strong,
  summary, table, tbody, td, text, textarea, th, thead, time, tr
)

fn page_body() <Markup> {
  header { nav { h3 { text(\"Nav\") } } }
  html_main {
    section {
      h4 { text(\"Sub\") }
      strong { text(\"Bold\") }
      small { text(\"Note\") }
      time(datetime: \"2026-12-28\") { text(\"Today\") }
    }
    aside {
      details {
        summary { text(\"More\") }
        dialog { text(\"Hi\") }
      }
    }
    form(action: .some(link(\"/save\")), method: \"post\") {
      label(for_id: \"n\") { text(\"Name\") }
      textarea(name: \"bio\", placeholder: \"Bio\") { text(\"A\") }
      select(name: \"role\") {
        option(value: \"dev\") { text(\"Dev\") }
      }
      button(type: \"submit\", name: \"go\", value: \"1\") { text(\"Send\") }
    }
    form {
      button { text(\"NoAction\") }
    }
    table {
      thead { tr { th { text(\"K\") } } }
      tbody { tr { td { text(\"V\") } } }
    }
  }
  footer { text(\"End\") }
}

fn main() <Console, Alloc> {
  p = render() { page_body() }
  print(\"{p}\")
}
";
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "for {source}");
    let printed = String::from_utf8(outcome.stdout).unwrap();
    assert_eq!(
        printed.trim_end(),
        "<header><nav><h3>Nav</h3></nav></header>\
         <main>\
         <section><h4>Sub</h4><strong>Bold</strong><small>Note</small><time datetime=\"2026-12-28\">Today</time></section>\
         <aside><details><summary>More</summary><dialog>Hi</dialog></details></aside>\
         <form action=\"/save\" method=\"post\"><label for=\"n\">Name</label><textarea name=\"bio\" placeholder=\"Bio\">A</textarea><select name=\"role\"><option value=\"dev\">Dev</option></select><button type=\"submit\" name=\"go\" value=\"1\">Send</button></form>\
         <form><button>NoAction</button></form>\
         <table><thead><tr><th>K</th></tr></thead><tbody><tr><td>V</td></tr></tbody></table>\
         </main>\
         <footer>End</footer>"
    );
}

fn inline_svg_elements_render_valid_html5_and_without_alloc() {
    let source = "\
use std.console (Console, print)
use std.html (Markup, circle, g, line, path, polygon, polyline, rect, render, svg)

fn icon() <Markup> {
  svg(view_box: \"0 0 24 24\", width: \"24\", height: \"24\", class: \"ico\") {
    g(class: \"shapes\") {
      path(d: \"M0 0L24 24\", fill: \"none\", stroke: \"currentColor\")
      rect(x: \"1\", y: \"2\", width: \"10\", height: \"8\", rx: \"2\", fill: \"red\")
      circle(cx: \"12\", cy: \"12\", r: \"5\", stroke: \"blue\")
      line(x1: \"0\", y1: \"0\", x2: \"24\", y2: \"24\", stroke: \"black\")
      polyline(points: \"0,0 10,10\", fill: \"none\", stroke: \"green\")
      polygon(points: \"0,0 10,0 5,10\", fill: \"gold\")
    }
  }
}

fn main() <Console, Alloc> {
  p = render() { icon() }
  print(\"{p}\")
}
";
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "for {source}");
    let printed = String::from_utf8(outcome.stdout).unwrap();
    assert_eq!(
        printed.trim_end(),
        "<svg viewBox=\"0 0 24 24\" width=\"24\" height=\"24\" class=\"ico\">\
         <g class=\"shapes\">\
         <path d=\"M0 0L24 24\" fill=\"none\" stroke=\"currentColor\"></path>\
         <rect x=\"1\" y=\"2\" width=\"10\" height=\"8\" rx=\"2\" fill=\"red\"></rect>\
         <circle cx=\"12\" cy=\"12\" r=\"5\" stroke=\"blue\"></circle>\
         <line x1=\"0\" y1=\"0\" x2=\"24\" y2=\"24\" stroke=\"black\"></line>\
         <polyline points=\"0,0 10,10\" fill=\"none\" stroke=\"green\"></polyline>\
         <polygon points=\"0,0 10,0 5,10\" fill=\"gold\"></polygon>\
         </g>\
         </svg>"
    );
}

fn el_and_void_el_render_valid_tags_and_refuse_invalid_or_unsafe_tags() {
    let source = "\
use std.console (Console, print)
use std.html (attr, el, link, link_attr, render, text, void_el)

fn main() <Console, Alloc> {
  page = render() {
    el(\"custom-card\", class: \"c\", attrs: [attr(\"data-v\", \"1\")]) {
      text(\"Hello\")
      void_el(\"hr\", class: \"sep\")
    }
    el(\"object\", attrs: [link_attr(\"data\", link(\"/doc.pdf\"))]) { }
  }
  print(\"{page}\")
}
";
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&lowered);
    assert_eq!(outcome.status, 0, "for {source}");
    let printed = String::from_utf8(outcome.stdout).unwrap();
    assert_eq!(
        printed.trim_end(),
        "<custom-card class=\"c\" data-v=\"1\">Hello<hr class=\"sep\"></custom-card><object data=\"/doc.pdf\"></object>"
    );

    for bad_tag in ["", "1div", "-div", "div class", "div>x", "div/x"] {
        let s = format!(
            "use std.html (el, render)\n\nfn main() <Alloc> {{\n  p = render() {{ el({}) {{ }} }}\n  same = p\n}}\n",
            literal(bad_tag)
        );
        let said = messages(&s);
        assert!(
            said.iter().any(|m| m.contains("valid_tag_name")),
            "expected valid_tag_name refusal for {bad_tag:?}: {said:?}"
        );
    }

    for unsafe_tag in ["script", "SCRIPT", "style", "Style", "plaintext", "PLAINTEXT"] {
        let s1 = format!(
            "use std.html (el, render)\n\nfn main() <Alloc> {{\n  p = render() {{ el({}) {{ }} }}\n  same = p\n}}\n",
            literal(unsafe_tag)
        );
        let said1 = messages(&s1);
        assert!(
            said1.iter().any(|m| m.contains("safe_tag_name")),
            "expected safe_tag_name refusal for el({unsafe_tag:?}): {said1:?}"
        );
        let s2 = format!(
            "use std.html (render, void_el)\n\nfn main() <Alloc> {{\n  p = render() {{ void_el({}) }}\n  same = p\n}}\n",
            literal(unsafe_tag)
        );
        let said2 = messages(&s2);
        assert!(
            said2.iter().any(|m| m.contains("safe_tag_name")),
            "expected safe_tag_name refusal for void_el({unsafe_tag:?}): {said2:?}"
        );
    }
}


