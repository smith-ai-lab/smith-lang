//! `contains`, `index_of`, `find`, `starts_with`, `ends_with`, and `append` of
//! `std.list`, checked on `List[Byte]`, on a struct with `Eq`, and on `str`.

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "examples_of_list_functions_md_compile_and_give_what_the_page_says",
        examples_of_list_functions_md_compile_and_give_what_the_page_says,
    ),
    (
        "byte_list_functions_match_plain_loops",
        byte_list_functions_match_plain_loops,
    ),
    (
        "struct_list_functions_match_plain_loops",
        struct_list_functions_match_plain_loops,
    ),
    (
        "each_function_takes_a_str_and_gives_the_same_answer_as_for_its_bytes",
        each_function_takes_a_str_and_gives_the_same_answer_as_for_its_bytes,
    ),
    (
        "no_function_but_append_carries_alloc_or_copies_a_list_it_reads",
        no_function_but_append_carries_alloc_or_copies_a_list_it_reads,
    ),
    (
        "a_program_function_with_the_same_name_is_called_as_written",
        a_program_function_with_the_same_name_is_called_as_written,
    ),
];

fn prints(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0, "nonzero status for {source}");
    String::from_utf8(outcome.stdout).unwrap()
}

fn examples_of_list_functions_md_compile_and_give_what_the_page_says() {
    let source = r#"use std.console (Console, print)
use std.list (append, contains, ends_with, find, index_of, starts_with)

fn is_arrow(source: str) -> bool { starts_with(source, "->") }

fn demo_element() -> (bool, Option[Nat], Option[Nat]) <Alloc> {
  xs: List[Nat] = [3, 5, 8]
  ys: List[Nat] = [3, 5, 8, 5]
  (contains(xs, 5), index_of(ys, 5), index_of("a=b", '='))
}

fn demo_part() -> (Option[Nat], bool, bool) <Alloc> {
  xs: List[Nat] = [1, 2, 3]
  (find("let x = 1", "x ="), starts_with(xs, [1, 2]), ends_with("main.smith", ".smith"))
}

fn demo_append() -> (List[Nat], List[Nat]) <Alloc> {
  mut a: List[Nat] = [1, 2]
  append(mut a, [3])
  mut b: List[Nat] = []
  append(mut b, [3])
  (a, b)
}

fn main() <Console, Alloc> {
  empty: List[Nat] = []
  xs12: List[Nat] = [1, 2]
  xs1: List[Nat] = [1]
  print("{is_arrow("->x")} {is_arrow("-")}")
  print("{demo_element()}")
  print("{contains(empty, 5)} {index_of(empty, 5)}")
  print("{demo_part()}")
  print("{find("abab", "ab")} {find(xs12, [])} {find("", "")}")
  print("{starts_with(xs12, [])} {ends_with(xs12, [])} {starts_with(empty, [])} {ends_with(empty, [])}")
  print("{find(xs1, [1, 2])} {starts_with(xs1, [1, 2])} {ends_with(xs1, [1, 2])}")
  print("{demo_append()}")
}
"#;
    let expected = concat!(
        "true false\n",
        "(true, .some(1), .some(1))\n",
        "false .none\n",
        "(.some(4), true, true)\n",
        ".some(0) .some(0) .some(0)\n",
        "true true true true\n",
        ".none false false\n",
        "([1, 2, 3], [3])\n",
    );
    assert_eq!(prints(source), expected);
}

fn model_contains<T: PartialEq>(xs: &[T], x: &T) -> bool {
    for item in xs {
        if item == x {
            return true;
        }
    }
    false
}

fn model_index_of<T: PartialEq>(xs: &[T], x: &T) -> Option<usize> {
    for (i, item) in xs.iter().enumerate() {
        if item == x {
            return Some(i);
        }
    }
    None
}

fn model_starts_with<T: PartialEq>(xs: &[T], prefix: &[T]) -> bool {
    if prefix.len() > xs.len() {
        return false;
    }
    for i in 0..prefix.len() {
        if xs[i] != prefix[i] {
            return false;
        }
    }
    true
}

fn model_ends_with<T: PartialEq>(xs: &[T], suffix: &[T]) -> bool {
    if suffix.len() > xs.len() {
        return false;
    }
    let offset = xs.len() - suffix.len();
    for i in 0..suffix.len() {
        if xs[offset + i] != suffix[i] {
            return false;
        }
    }
    true
}

fn model_find<T: PartialEq>(xs: &[T], part: &[T]) -> Option<usize> {
    if part.len() > xs.len() {
        return None;
    }
    if part.is_empty() {
        return Some(0);
    }
    for at in 0..=(xs.len() - part.len()) {
        let mut same = true;
        for j in 0..part.len() {
            if xs[at + j] != part[j] {
                same = false;
                break;
            }
        }
        if same {
            return Some(at);
        }
    }
    None
}

fn fmt_opt(v: Option<usize>) -> String {
    match v {
        Some(i) => format!(".some({i})"),
        None => ".none".to_string(),
    }
}

#[derive(Debug)]
struct ByteCase {
    xs: Vec<u8>,
    ys: Vec<u8>,
    x: u8,
}

fn gen_byte_case(g: &mut Gen) -> ByteCase {
    let xs = (0..g.below(7)).map(|_| g.below(3) as u8).collect();
    let ys = (0..g.below(5)).map(|_| g.below(3) as u8).collect();
    let x = g.below(4) as u8;
    ByteCase { xs, ys, x }
}

fn byte_list_literal(xs: &[u8]) -> String {
    let parts: Vec<String> = xs.iter().map(|b| b.to_string()).collect();
    format!("[{}]", parts.join(", "))
}

fn byte_list_functions_match_plain_loops() {
    generate::check(3081, 12, |g| (0..4).map(|_| gen_byte_case(g)).collect::<Vec<_>>(), |cases| {
        let mut body = String::new();
        let mut expected = String::new();
        for (idx, c) in cases.iter().enumerate() {
            let xs_lit = byte_list_literal(&c.xs);
            let ys_lit = byte_list_literal(&c.ys);
            body += &format!(
                "  mut a{idx}: List[Byte] = {xs_lit}\n  b{idx}: List[Byte] = {ys_lit}\n  print(\"{{contains(a{idx}, {})}} {{index_of(a{idx}, {})}} {{starts_with(a{idx}, b{idx})}} {{ends_with(a{idx}, b{idx})}} {{find(a{idx}, b{idx})}}\")\n  append(mut a{idx}, b{idx})\n  print(\"{{a{idx}}}\")\n",
                c.x, c.x,
            );
            let mut joined = c.xs.clone();
            joined.extend_from_slice(&c.ys);
            expected += &format!(
                "{} {} {} {} {}\n{}\n",
                model_contains(&c.xs, &c.x),
                fmt_opt(model_index_of(&c.xs, &c.x)),
                model_starts_with(&c.xs, &c.ys),
                model_ends_with(&c.xs, &c.ys),
                fmt_opt(model_find(&c.xs, &c.ys)),
                byte_list_literal(&joined),
            );
        }
        let source = format!(
            "use std.console (Console, print)\nuse std.list (append, contains, ends_with, find, index_of, starts_with)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
        );
        assert_eq!(prints(&source), expected, "for {source}");
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tag {
    a: u8,
    b: u8,
}

#[derive(Debug)]
struct StructCase {
    xs: Vec<Tag>,
    ys: Vec<Tag>,
    x: Tag,
}

fn gen_tag(g: &mut Gen) -> Tag {
    Tag {
        a: g.below(2) as u8,
        b: g.below(2) as u8,
    }
}

fn gen_struct_case(g: &mut Gen) -> StructCase {
    let xs = (0..g.below(7)).map(|_| gen_tag(g)).collect();
    let ys = (0..g.below(5)).map(|_| gen_tag(g)).collect();
    let x = gen_tag(g);
    StructCase { xs, ys, x }
}

fn tag_literal(t: Tag) -> String {
    format!("Tag(a: {}, b: {})", t.a, t.b)
}

fn tag_list_literal(xs: &[Tag]) -> String {
    let parts: Vec<String> = xs.iter().map(|&t| tag_literal(t)).collect();
    format!("[{}]", parts.join(", "))
}

fn struct_list_functions_match_plain_loops() {
    generate::check(3082, 12, |g| (0..4).map(|_| gen_struct_case(g)).collect::<Vec<_>>(), |cases| {
        let mut body = String::new();
        let mut expected = String::new();
        for (idx, c) in cases.iter().enumerate() {
            let xs_lit = tag_list_literal(&c.xs);
            let ys_lit = tag_list_literal(&c.ys);
            let x_lit = tag_literal(c.x);
            body += &format!(
                "  mut a{idx}: List[Tag] = {xs_lit}\n  b{idx}: List[Tag] = {ys_lit}\n  x{idx} = {x_lit}\n  print(\"{{contains(a{idx}, x{idx})}} {{index_of(a{idx}, x{idx})}} {{starts_with(a{idx}, b{idx})}} {{ends_with(a{idx}, b{idx})}} {{find(a{idx}, b{idx})}}\")\n  append(mut a{idx}, b{idx})\n  print(\"{{a{idx}}}\")\n",
            );
            let mut joined = c.xs.clone();
            joined.extend_from_slice(&c.ys);
            expected += &format!(
                "{} {} {} {} {}\n{}\n",
                model_contains(&c.xs, &c.x),
                fmt_opt(model_index_of(&c.xs, &c.x)),
                model_starts_with(&c.xs, &c.ys),
                model_ends_with(&c.xs, &c.ys),
                fmt_opt(model_find(&c.xs, &c.ys)),
                tag_list_literal(&joined),
            );
        }
        let source = format!(
            "use std.console (Console, print)\nuse std.list (append, contains, ends_with, find, index_of, starts_with)\n\nstruct Tag {{\n  a: Byte\n  b: Byte\n}}\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
        );
        assert_eq!(prints(&source), expected, "for {source}");
    });
}

#[derive(Debug)]
struct StrCase {
    s: String,
    p: String,
    b: u8,
}

fn gen_str_case(g: &mut Gen) -> StrCase {
    const CHARS: &[char] = &['a', 'b', 'é', '語'];
    let s: String = (0..g.below(6)).map(|_| *g.pick(CHARS)).collect();
    let p: String = (0..g.below(4)).map(|_| *g.pick(CHARS)).collect();
    let b = *g.pick(&[b'a', b'b', b'c', 0xC3, 0xA9, 0xE8]);
    StrCase { s, p, b }
}

fn each_function_takes_a_str_and_gives_the_same_answer_as_for_its_bytes() {
    generate::check(3083, 12, |g| (0..4).map(|_| gen_str_case(g)).collect::<Vec<_>>(), |cases| {
        let mut body = String::new();
        let mut expected = String::new();
        for (idx, c) in cases.iter().enumerate() {
            let s_bytes = byte_list_literal(c.s.as_bytes());
            let p_bytes = byte_list_literal(c.p.as_bytes());
            body += &format!(
                "  sb{idx}: List[Byte] = {s_bytes}\n  pb{idx}: List[Byte] = {p_bytes}\n  mut ma{idx}: List[Byte] = {s_bytes}\n  mut mb{idx}: List[Byte] = {s_bytes}\n  append(mut ma{idx}, \"{}\")\n  append(mut mb{idx}, pb{idx})\n  print(\"{{contains(\"{}\", {}) == contains(sb{idx}, {})}} {{index_of(\"{}\", {}) == index_of(sb{idx}, {})}} {{starts_with(\"{}\", \"{}\") == starts_with(sb{idx}, pb{idx})}} {{ends_with(\"{}\", \"{}\") == ends_with(sb{idx}, pb{idx})}} {{find(\"{}\", \"{}\") == find(sb{idx}, pb{idx})}} {{ma{idx} == mb{idx}}}\")\n",
                c.p, c.s, c.b, c.b, c.s, c.b, c.b, c.s, c.p, c.s, c.p, c.s, c.p,
            );
            expected += "true true true true true true\n";
        }
        let source = format!(
            "use std.console (Console, print)\nuse std.list (append, contains, ends_with, find, index_of, starts_with)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
        );
        assert_eq!(prints(&source), expected, "for {source}");
    });
}

fn no_function_but_append_carries_alloc_or_copies_a_list_it_reads() {
    // None of the five read-only functions carries `alloc`, and all five run
    // with zero allocations on `str`.
    let pure_str = r#"use std.list (contains, ends_with, find, index_of, starts_with)

fn ask(s: str, p: str, b: Byte) -> bool {
  c = contains(s, b)
  i = index_of(s, b)
  sw = starts_with(s, p)
  ew = ends_with(s, p)
  f = find(s, p)
  c and sw and not ew and i == .some(1) and f == .some(0)
}

fn main() {
  ok = ask("abc", "ab", 'b')
  if not ok { }
}
"#;
    assert!(check(pure_str.as_bytes()).is_ok());
    let program = lower(pure_str.as_bytes()).unwrap();
    let (outcome, taken) = scalar::run_taking(&scalar::passes(&program), usize::MAX);
    assert_eq!(outcome.status, 0);
    assert!(taken.is_empty(), "read-only list functions allocated: {taken:?}");

    // None of the five copies a list it reads: a list of lists (not `Copy`) is
    // passed to all five in a row without `alloc`.
    let non_copy = r#"use std.list (contains, ends_with, find, index_of, starts_with)

fn ask(xs: List[List[Byte]], part: List[List[Byte]], elem: List[Byte]) -> bool {
  c = contains(xs, elem)
  i = index_of(xs, elem)
  sw = starts_with(xs, part)
  ew = ends_with(xs, part)
  f = find(xs, part)
  c and sw and not ew and i == .some(0) and f == .some(0)
}

fn main() <Alloc> {
  a: List[Byte] = [1, 2]
  b: List[Byte] = [3]
  xs: List[List[Byte]] = [a, b]
  p: List[Byte] = [1, 2]
  part: List[List[Byte]] = [p]
  e: List[Byte] = [1, 2]
  ok = ask(xs, part, e)
  if not ok { }
}
"#;
    assert_eq!(
        check(non_copy.as_bytes()).err().unwrap_or_default(),
        Vec::new(),
        "read-only list functions should not need Copy or alloc"
    );
}

fn a_program_function_with_the_same_name_is_called_as_written() {
    let source = r#"use std.console (Console, print)

fn contains(a: Byte, b: Byte) -> Byte { a }
fn index_of(a: Byte, b: Byte) -> Byte { b }
fn find(a: Byte, b: Byte) -> Byte { a }
fn starts_with(a: Byte, b: Byte) -> Byte { b }
fn ends_with(a: Byte, b: Byte) -> Byte { a }

fn main() <Console, Alloc> {
  print("{contains(1, 2)} {index_of(1, 2)} {find(3, 4)} {starts_with(3, 4)} {ends_with(5, 6)}")
}
"#;
    assert_eq!(prints(source), "1 2 3 4 5\n");
}
