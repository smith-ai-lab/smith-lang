//! An element of a `mut` list is assigned with `xs[i] = e`, where `i` is
//! proven below the size, and the list changes where it is, seen through that
//! name alone. What a program prints is checked against a model the test keeps
//! beside it, in the evaluator and in every executable the machine can run.

use smith::diag::Pos;
use smith::lower;
use smith::scalar;

use crate::Test;
use crate::generate::{self, Gen};
use crate::programs::pos_after;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "an_element_assigned_in_a_list_is_what_the_model_holds_after_every_step",
        an_element_assigned_in_a_list_is_what_the_model_holds_after_every_step,
    ),
    (
        "an_element_of_a_list_is_assigned_only_where_it_is_proven_owned_and_droppable",
        an_element_of_a_list_is_assigned_only_where_it_is_proven_owned_and_droppable,
    ),
    (
        "a_list_copied_or_passed_before_an_element_is_assigned_is_as_it_was",
        a_list_copied_or_passed_before_an_element_is_assigned_is_as_it_was,
    ),
    (
        "an_element_of_a_moved_list_cannot_be_assigned",
        an_element_of_a_moved_list_cannot_be_assigned,
    ),
    (
        "an_element_assigned_in_a_field_list_without_discard_gives_one_error",
        an_element_assigned_in_a_field_list_without_discard_gives_one_error,
    ),
    (
        "element_assignment_preserves_list_size_facts",
        element_assignment_preserves_list_size_facts,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "every_executable_holds_what_the_model_holds_after_elements_of_lists_are_assigned",
        every_executable_holds_what_the_model_holds_after_elements_of_lists_are_assigned,
    ),
    (
        "every_executable_keeps_a_list_copied_or_passed_before_an_element_is_assigned",
        every_executable_keeps_a_list_copied_or_passed_before_an_element_is_assigned,
    ),
];

/// A list is copied, put in a struct as a copy, read by a function it is lent
/// to, and given as a copy to a function that changes its own, before an
/// element of it is assigned.
const BEFORE: &str = "use std.console (Console, print)
use std.list (copy)

struct Shelf {
  items: List[Byte]
}

fn first(xs: List[Byte]) -> Byte {
  if 0 < xs.size { xs[0] } else { 0 }
}

fn changed(xs: take List[Byte]) -> List[Byte] {
  mut ys = xs
  if 0 < ys.size { ys[0] = 99 }
  ys
}

fn main() <Console, Alloc> {
  mut xs: List[Byte] = [1, 2, 3]
  kept = copy(xs)
  s = Shelf(items: copy(xs))
  before = first(xs)
  other = changed(copy(xs))
  if 0 < xs.size { xs[0] = 7 }
  print(\"{xs} {kept} {s.items} {before} {other} {first(xs)}\")
}
";

/// What `BEFORE` prints: only `xs` and the list `changed` made are changed.
const BEFORE_SAID: &str = "[7, 2, 3] [1, 2, 3] [1, 2, 3] 1 [99, 2, 3] 7\n";

/// A list is a value: a copy, a copy held in a struct, and a copy another
/// function changed are each their own list, and what a function read of the
/// list before it changed stays what it read.
fn a_list_copied_or_passed_before_an_element_is_assigned_is_as_it_was() {
    let program = lower(BEFORE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), BEFORE_SAID);
    assert_eq!(outcome.status, 0);
}

fn every_executable_keeps_a_list_copied_or_passed_before_an_element_is_assigned() {
    let outcome = scalar::Outcome {
        stdout: BEFORE_SAID.as_bytes().to_vec(),
        status: 0,
    };
    for target in runnable() {
        runs_as(BEFORE.as_bytes(), target, &outcome);
    }
}

/// One step on the lists: a push, an element assigned at a place that may be
/// past the end, which the program checks first, or a copy of the list whose
/// element is assigned, which must leave the list as it was.
#[derive(Debug, Clone, Copy)]
enum Step {
    Push(u8),
    Set(usize, u8),
    SetInCopy(usize, u8),
    SetInField(usize, u8),
    SetThroughMut(usize, u8),
    SetText(usize, usize),
}

const TEXTS: &[&str] = &["ada", "alan", "", "grace"];

fn steps(g: &mut Gen) -> Vec<Step> {
    let byte = |g: &mut Gen| g.below(256) as u8;
    (0..1 + g.below(12))
        .map(|_| match g.below(6) {
            0 | 1 => Step::Push(byte(g)),
            2 => Step::Set(g.below(8), byte(g)),
            3 => Step::SetInCopy(g.below(8), byte(g)),
            4 => Step::SetInField(g.below(4), byte(g)),
            _ if g.one_in(2) => Step::SetThroughMut(g.below(8), byte(g)),
            _ => Step::SetText(g.below(4), g.below(TEXTS.len())),
        })
        .collect()
}

const HEAD: &str = "use std.console (Console, print)
use std.list (copy, push)

struct Shelf {
  items: List[Byte]
  names: List[str]
}

fn put(xs: mut List[Byte], i: Nat, v: Byte) {
  if i < xs.size { xs[i] = v }
}
";

/// The program, and what the model says it prints.
fn program(steps: &[Step]) -> (String, String) {
    let mut xs: Vec<u8> = Vec::new();
    let mut shelf = [1u8, 2, 3];
    let mut names: Vec<&str> = vec!["a", "b", "c"];
    let mut main = String::from(
        "fn main() <Console, Alloc> {\n  mut xs: List[Byte] = []\n  mut s = Shelf(items: [1, 2, 3], names: [\"a\", \"b\", \"c\"])\n",
    );
    let mut said = String::new();
    let shown = |v: &[u8]| {
        let items: Vec<String> = v.iter().map(u8::to_string).collect();
        format!("[{}]", items.join(", "))
    };
    for step in steps {
        match *step {
            Step::Push(v) => {
                main += &format!("  push(mut xs, {v})\n");
                xs.push(v);
            }
            Step::Set(i, v) => {
                main += &format!("  if {i} < xs.size {{ xs[{i}] = {v} }}\n");
                if let Some(x) = xs.get_mut(i) {
                    *x = v;
                }
            }
            Step::SetInCopy(i, v) => {
                let k = said.len();
                main += &format!(
                    "  mut ys{k} = copy(xs)\n  if {i} < ys{k}.size {{ ys{k}[{i}] = {v} }}\n  print(\"{{ys{k}}}\")\n"
                );
                let mut ys = xs.clone();
                if let Some(y) = ys.get_mut(i) {
                    *y = v;
                }
                said += &format!("{}\n", shown(&ys));
            }
            Step::SetInField(i, v) => {
                main += &format!("  if {i} < s.items.size {{ s.items[{i}] = {v} }}\n");
                if let Some(x) = shelf.get_mut(i) {
                    *x = v;
                }
            }
            Step::SetThroughMut(i, v) => {
                main += &format!("  put(mut xs, {i}, {v})\n");
                if let Some(x) = xs.get_mut(i) {
                    *x = v;
                }
            }
            Step::SetText(i, t) => {
                main += &format!("  if {i} < s.names.size {{ s.names[{i}] = \"{}\" }}\n", TEXTS[t]);
                if let Some(x) = names.get_mut(i) {
                    *x = TEXTS[t];
                }
            }
        }
        main += "  print(\"{xs} {s.items} {s.names}\")\n";
        let quoted: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
        said += &format!("{} {} [{}]\n", shown(&xs), shown(&shelf), quoted.join(", "));
    }
    main += "}\n";
    (format!("{HEAD}\n{main}"), said)
}

/// After every push and every element assigned, in a `mut`, in a field, through
/// a `mut` parameter, and in a copy, the lists print what the model holds, and
/// the copy's change is not seen in the list it was copied from.
fn an_element_assigned_in_a_list_is_what_the_model_holds_after_every_step() {
    generate::check(1, 16, steps, |steps| {
        let (source, said) = program(steps);
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
        let outcome = scalar::run(&scalar::passes(&program));
        assert_eq!(String::from_utf8_lossy(&outcome.stdout), said, "for {source}");
        assert_eq!(outcome.status, 0);
    });
}

fn every_executable_holds_what_the_model_holds_after_elements_of_lists_are_assigned() {
    let (source, said) = program(&generate::sample(1, 0, steps));
    let outcome = scalar::Outcome {
        stdout: said.into_bytes(),
        status: 0,
    };
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}

/// An assignment of an element: proven by a `requires` of a bound or not, of a list
/// the function owns or is lent, of elements that can be dropped or cannot.
#[derive(Debug)]
struct Assigned {
    bound: Option<usize>,
    lent: bool,
    kept: bool,
    mutable: bool,
}

/// The program, and the place and a name of each error it must give.
fn assigned(t: &Assigned) -> (String, Vec<(Pos, &'static str)>) {
    // Without `Discard`, a `T` may be a type that cannot be dropped.
    let bound = if t.kept { "" } else { ": Discard" };
    // A list the function owns is given back, so nothing drops it.
    let (param, gives, end) = match t.lent {
        true => ("xs: List[T]", "Nat", "ys.size"),
        false => ("xs: take List[T]", "List[T]", "ys"),
    };
    let binding = if t.mutable { "mut ys" } else { "ys" };
    let requires = match t.bound {
        Some(b) => format!("\n  requires {b} <= xs.size\n"),
        None => " ".to_string(),
    };
    let before = format!(
        "use std.console (Console, print)\n\nfn set[T{bound}]({param}, v: take T) -> {gives}{requires}{{\n  {binding} = xs\n  "
    );
    let call = match t.lent {
        true => "  zs: List[Byte] = [1, 2, 3]\n  print(\"{set(zs, 2)}\")\n",
        false => "  zs: List[Byte] = [1, 2, 3]\n  ws = set(take zs, 2)\n  print(\"{ws}\")\n",
    };
    let source = format!(
        "{before}ys[1] = v\n  {end}\n}}\n\nfn main() <Console, Alloc> {{\n{call}}}\n"
    );
    let at = pos_after(&before);
    let mut wanted = Vec::new();
    // An element of a name that is not a `mut` is refused as a field of one is.
    if !t.mutable {
        wanted.push((at, "is not a `mut`"));
        return (source, wanted);
    }
    // What is owned and lent is checked once the program is proven.
    if t.bound.is_none_or(|b| b < 2) {
        wanted.push((at, "ys.size"));
        return (source, wanted);
    }
    // A place has one error, and a list that is lent is said first.
    if t.lent {
        wanted.push((at, "lent"));
    } else if t.kept {
        wanted.push((at, "dropped"));
    }
    (source, wanted)
}

/// `ys[1] = e` of a `ys` that is not a `mut` is refused with the error a field
/// of one gets. Of a `mut`, it compiles where a `requires` proves
/// `1 < ys.size`, of a list the function owns whose elements can be dropped.
/// Otherwise it is one error at the list that names the size, or, once that is
/// proven, one that says the list is lent, or else that the element cannot be
/// dropped.
fn an_element_of_a_list_is_assigned_only_where_it_is_proven_owned_and_droppable() {
    generate::check(
        2,
        24,
        |g| Assigned {
            bound: (!g.one_in(3)).then(|| 1 + g.below(3)),
            lent: g.one_in(3),
            kept: g.one_in(3),
            mutable: !g.one_in(4),
        },
        |t| {
            let (source, wanted) = assigned(t);
            let errors = lower(source.as_bytes()).err().unwrap_or_default();
            assert_eq!(errors.len(), wanted.len(), "{errors:?} for {source}");
            for (at, names) in wanted {
                assert!(
                    errors.iter().any(|e| e.pos == at && e.message.contains(names)),
                    "no error at {at:?} naming {names}: {errors:?} for {source}"
                );
            }
        },
    );
}

/// Assigning an element of a list that was given away is refused, whether the
/// list is a `mut` local, a field of a `mut` struct whose field was taken, or
/// a field of a `mut` struct that was taken whole, and the assignment does not
/// bring the moved place back to life.
fn an_element_of_a_moved_list_cannot_be_assigned() {
    let cases = [
        (
            "use std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  mut xs: List[Byte] = [1, 2, 3]\n  zs = xs\n  ",
            "xs[0] = 99\n  print(\"{",
            "xs} {zs}\")\n}\n",
        ),
        (
            "use std.console (Console, print)\n\nstruct Shelf {\n  items: List[Byte]\n}\n\nfn main() <Console, Alloc> {\n  mut s = Shelf(items: [1, 2, 3])\n  if 0 < s.items.size {\n    zs = s.items\n    ",
            "s.items[0] = 99\n    print(\"{",
            "s.items} {zs}\")\n  }\n}\n",
        ),
        (
            "use std.console (Console, print)\n\nstruct Shelf {\n  items: List[Byte]\n}\n\nfn main() <Console, Alloc> {\n  mut s = Shelf(items: [1, 2, 3])\n  if 0 < s.items.size {\n    zs = s\n    ",
            "s.items[0] = 99\n    print(\"{",
            "s.items} {zs.items}\")\n  }\n}\n",
        ),
    ];
    for (before_assign, between, after_read) in cases {
        let source = format!("{before_assign}{between}{after_read}");
        let assign_at = pos_after(before_assign);
        let read_at = pos_after(&format!("{before_assign}{between}"));
        let errors = lower(source.as_bytes()).err().unwrap_or_default();
        assert_eq!(errors.len(), 2, "{errors:?} for {source}");
        for at in [assign_at, read_at] {
            assert!(
                errors.iter().any(|e| e.pos == at && e.message.contains("given away")),
                "no use-after-move error at {at:?}: {errors:?} for {source}"
            );
        }
    }
}

/// Assigning an element of a list held in a struct field whose elements lack
/// `Discard` gives one error at the list, and no second error claiming the
/// whole field is replaced.
fn an_element_assigned_in_a_field_list_without_discard_gives_one_error() {
    let before = "use std.console (Console, print)

struct Shelf[T] {
  items: List[T]
}

fn set[T](s: take Shelf[T], v: take T) -> (Shelf[T], Option[T]) {
  mut t = s
  if 1 < t.items.size {
    ";
    let source = format!(
        "{before}t.items[1] = v
    (t, .none)
  }} else {{
    (t, .some(v))
  }}
}}

fn main() <Console, Alloc> {{
  s = Shelf(items: [1, 2, 3])
  (t, _) = set(take s, 2)
  print(\"{{t.items}}\")
}}
"
    );
    let at = pos_after(before);
    let errors = lower(source.as_bytes()).err().unwrap_or_default();
    assert_eq!(errors.len(), 1, "{errors:?} for {source}");
    assert!(
        errors.iter().any(|e| e.pos == at && e.message.contains("dropped")),
        "no error at {at:?} naming dropped: {errors:?} for {source}"
    );
}

/// Assigning an element in place (`xs[i] = e` or `v.f[i] = e`) never changes
/// the list's `size`, so facts about `xs.size` hold across loops and
/// consecutive element writes, while whole-list reassignment and `push(mut xs, ...)`
/// still invalidate `xs.size`.
fn element_assignment_preserves_list_size_facts() {
    let source = "use std.console (Console, print)

struct Board {
  flags: List[bool]
  scores: List[Byte]
}

fn mark_all(visited: mut List[bool]) {
  loop i in 0..visited.size {
    visited[i] = true
  }
}

fn main() <Console, Alloc> {
  mut visited: List[bool] = [false, false, false]
  loop i in 0..visited.size {
    visited[i] = true
  }
  mut param: List[bool] = [false, false]
  mark_all(mut param)

  mut xs: List[Byte] = [0, 0, 0]
  xs[0] = 1
  xs[1] = 2
  xs[2] = 3

  mut b = Board(flags: [false, false], scores: [0, 0])
  loop i in 0..b.flags.size {
    b.flags[i] = true
  }
  if 1 < b.scores.size {
    b.scores[0] = 10
    b.scores[1] = 20
  }

  mut grid: List[List[Byte]] = [[1], [2, 3]]
  loop i in 0..grid.size {
    grid[i] = [9]
  }

  print(\"{visited} {param} {xs} {b.flags} {b.scores} {grid.size}\")
}
";
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        String::from_utf8_lossy(&outcome.stdout),
        "[true, true, true] [true, true] [1, 2, 3] [true, true] [10, 20] 2\n"
    );
    assert_eq!(outcome.status, 0);

    let refused_cases = [
        // Whole-list reassignment invalidates `xs.size`.
        "fn main() <Alloc> {
  mut xs: List[Byte] = [1, 2, 3]
  if 0 < xs.size {
    xs = []
    xs[0] = 9
  }
}
",
        // Passing `mut xs` to `push` invalidates `xs.size`.
        "use std.list (push)
fn main() <Alloc> {
  mut xs: List[Byte] = [1, 2, 3]
  k: Nat = 1
  if k < xs.size {
    push(mut xs, 4)
    xs[k] = 9
  }
}
",
        // Whole-field list reassignment invalidates `b.scores.size`.
        "struct Board { scores: List[Byte] }
fn main() <Alloc> {
  mut b = Board(scores: [1, 2])
  if 0 < b.scores.size {
    b.scores = []
    b.scores[0] = 9
  }
}
",
        // Replacing a row in `grid` does not prove inner row size.
        "use std.console (Console, print)
fn main() <Console, Alloc> {
  mut grid: List[List[Byte]] = [[1], [2]]
  loop i in 0..grid.size {
    grid[i] = []
    print(\"{grid[i][0]}\")
  }
}
",
    ];
    for bad in refused_cases {
        let errors = smith::check(bad.as_bytes())
            .err()
            .unwrap_or_else(|| panic!("expected refusal for:\n{bad}"));
        assert!(
            errors.iter().any(|e| e.message.contains("cannot prove")),
            "expected proof error, got {errors:?} for:\n{bad}"
        );
    }
}

