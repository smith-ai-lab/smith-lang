//! A function whose result is a statement, a comparison of values written
//! where a type is, is a proof. It is checked whether or not anything reaches
//! it, its statement is a `bool` over its parameters, and it carries no
//! effect. Its body is steps, which the kernel checks: `same` proves `a == a`,
//! and a statement with nothing unknown by working it out.

use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "a_statement_is_read_where_a_result_type_is_written_and_is_checked_over_the_parameters",
        a_statement_is_read_where_a_result_type_is_written_and_is_checked_over_the_parameters,
    ),
    (
        "a_proof_function_is_checked_though_no_code_reaches_it",
        a_proof_function_is_checked_though_no_code_reaches_it,
    ),
    (
        "same_proves_a_statement_with_nothing_unknown_exactly_when_the_evaluator_gives_true",
        same_proves_a_statement_with_nothing_unknown_exactly_when_the_evaluator_gives_true,
    ),
    (
        "same_proves_a_equal_to_a_and_nothing_else_that_has_a_parameter_in_it",
        same_proves_a_equal_to_a_and_nothing_else_that_has_a_parameter_in_it,
    ),
    (
        "a_proof_splits_into_cases_with_an_if_and_each_block_proves_the_statement",
        a_proof_splits_into_cases_with_an_if_and_each_block_proves_the_statement,
    ),
    (
        "arith_proves_what_an_unfolded_body_says_exactly_when_the_numbers_agree",
        arith_proves_what_an_unfolded_body_says_exactly_when_the_numbers_agree,
    ),
    (
        "arith_proves_an_identity_of_products_and_refuses_one_that_is_not",
        arith_proves_an_identity_of_products_and_refuses_one_that_is_not,
    ),
    (
        "unfold_takes_the_block_of_the_case_it_is_in_and_asks_for_one_it_is_not",
        unfold_takes_the_block_of_the_case_it_is_in_and_asks_for_one_it_is_not,
    ),
    (
        "a_proof_that_calls_itself_on_a_smaller_value_proves_gauss_and_the_sum_of_a_double",
        a_proof_that_calls_itself_on_a_smaller_value_proves_gauss_and_the_sum_of_a_double,
    ),
    (
        "a_proof_that_changes_a_step_is_refused_and_says_the_statement_owed",
        a_proof_that_changes_a_step_is_refused_and_says_the_statement_owed,
    ),
    (
        "a_push_has_one_more_and_a_slice_has_the_difference_of_its_ends_only_where_it_is_made",
        a_push_has_one_more_and_a_slice_has_the_difference_of_its_ends_only_where_it_is_made,
    ),
    (
        "replace_puts_the_right_side_of_an_equality_where_the_left_side_is_written_in_a_proof",
        replace_puts_the_right_side_of_an_equality_where_the_left_side_is_written_in_a_proof,
    ),
    (
        "unfold_gives_a_name_the_body_binds_as_the_value_it_is_given",
        unfold_gives_a_name_the_body_binds_as_the_value_it_is_given,
    ),
    (
        "a_proof_function_is_in_no_executable",
        a_proof_function_is_in_no_executable,
    ),
    (
        "a_result_that_is_a_type_is_read_as_a_type_still",
        a_result_that_is_a_type_is_read_as_a_type_still,
    ),
    (
        "size_of_append_is_proven_by_induction_on_b_and_its_caller_has_the_fact",
        size_of_append_is_proven_by_induction_on_b_and_its_caller_has_the_fact,
    ),
    (
        "unclosed_effect_list_on_generic_function_reports_error_without_panicking",
        unclosed_effect_list_on_generic_function_reports_error_without_panicking,
    ),
    (
        "generic_struct_proof_field_call_uses_struct_scope_and_type_args",
        generic_struct_proof_field_call_uses_struct_scope_and_type_args,
    ),
];

fn messages(source: &str) -> Vec<String> {
    match check(with_header(source.to_string()).as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

const MAIN: &str = "fn main() <Console, Alloc> { print(\"{1}\") }\n";

/// For each way a statement is written, what is refused is what `same` cannot
/// prove of it, and nothing about how it is written: the statement is a `bool`.
fn a_statement_is_read_where_a_result_type_is_written_and_is_checked_over_the_parameters() {
    for statement in [
        "n == 0",
        "n + 1 == 1 + n",
        "n < 10 and n >= 1",
        "n < 10 or n > 20",
        "not (n == 3)",
        "2 * n == n + n",
    ] {
        let found = messages(&format!("fn p(n: u64) -> {statement} {{ same }}\n\n{MAIN}"));
        assert_eq!(found.len(), 1, "{statement}: {found:?}");
        assert!(found[0].contains("`same` proves"), "{statement}: {found:?}");
    }
    // A name that is no parameter is refused where the statement is written.
    let found = messages(&format!("fn p(n: u64) -> n == m {{ same }}\n\n{MAIN}"));
    assert!(
        found.iter().any(|m| m.contains("there is no name `m`")),
        "{found:?}"
    );
    // A statement is a `bool`: a number is not one.
    let found = messages(&format!(
        "fn p(n: u64) -> n + 1 == 2 and n {{ same }}\n\n{MAIN}"
    ));
    assert!(
        found.iter().any(|m| !m.contains("`same` proves")),
        "{found:?}"
    );
}

/// A function that no code calls is not checked, but a proof is.
fn a_proof_function_is_checked_though_no_code_reaches_it() {
    let found = messages(&format!(
        "fn plain(n: u64) -> u64 {{ n + missing }}\n\nfn p(n: u64) -> n == no_such {{ same }}\n\n{MAIN}"
    ));
    assert!(
        found.iter().any(|m| m.contains("no name `no_such`")),
        "{found:?}"
    );
}

/// A result that is not a comparison is read as the type it is, so no program
/// that built before is read another way.
fn a_result_that_is_a_type_is_read_as_a_type_still() {
    let found = messages(
        "fn a(n: u64) -> u64 { n }\n\nfn b(n: u64) -> List[u64] <Alloc> { [n] }\n\nfn c(n: u64) -> r: u64 ensures r == n { n }\n\nfn main() <Console, Alloc> {\n  print(\"{a(1)}\")\n  print(\"{b(1).size}\")\n  print(\"{c(1)}\")\n}\n"
    );
    assert!(found.is_empty(), "{found:?}");
}

/// A comparison as it is written, and what it says of two numbers.
type Comparison = (&'static str, fn(i128, i128) -> bool);

const OPERATIONS: [Comparison; 6] = [
    ("<", |a, b| a < b),
    ("<=", |a, b| a <= b),
    (">", |a, b| a > b),
    (">=", |a, b| a >= b),
    ("==", |a, b| a == b),
    ("!=", |a, b| a != b),
];

#[derive(Debug)]
struct Closed {
    source: String,
    /// How many of its two proofs prove something false.
    false_ones: usize,
}

/// Two proofs by `same` of a statement that has no parameter: one over a sum of
/// two numbers, and one over a call of a function of the file.
fn closed(g: &mut Gen) -> Closed {
    let (x, y) = (g.below(20) as i128, g.below(20) as i128);
    // A number that the type of the other side may be neither above nor below
    // for ever, as a comparison that it decides is refused.
    let (z, above) = (1 + g.below(20) as i128, y + 1 + g.below(20) as i128);
    let (op, holds) = OPERATIONS[g.below(6)];
    // `identity` gives its argument, so the second proof says the same of `x`.
    Closed {
        source: format!(
            "fn identity(n: u64) -> u64 {{ n }}\n\nfn p() -> identity({x}) + {y} {op} {above} {{ same }}\n\nfn q() -> identity({x}) {op} {z} {{ same }}\n\n{MAIN}"
        ),
        false_ones: usize::from(!holds(x + y, above)) + usize::from(!holds(x, z)),
    }
}

/// `same` proves a statement with nothing unknown in it exactly when the
/// evaluator gives `true`, and says that it is false where it is not.
fn same_proves_a_statement_with_nothing_unknown_exactly_when_the_evaluator_gives_true() {
    generate::check(140, 150, closed, |c| {
        let found = messages(&c.source);
        let false_ones = found.iter().filter(|m| m.contains("which is false")).count();
        assert_eq!(false_ones, c.false_ones, "{found:?}");
        assert_eq!(found.len(), c.false_ones, "{found:?}");
    });
}

/// `a == a` is proven with a parameter in it, whatever `a` is, and a statement
/// that has a parameter and is not that is refused naming the parameter.
fn same_proves_a_equal_to_a_and_nothing_else_that_has_a_parameter_in_it() {
    for same in ["n == n", "n + 1 == n + 1", "n * 2 + 3 == n * 2 + 3"] {
        let found = messages(&format!("fn p(n: u64) -> {same} {{ same }}\n\n{MAIN}"));
        assert!(found.is_empty(), "{same}: {found:?}");
    }
    for other in ["n == 1 + n - 1", "n + 1 == 1 + n", "n >= n"] {
        let found = messages(&format!("fn p(n: u64) -> {other} {{ same }}\n\n{MAIN}"));
        assert_eq!(found.len(), 1, "{other}: {found:?}");
        assert!(found[0].contains("`n` unknown"), "{other}: {found:?}");
    }
}

/// An `if` splits a proof into cases, and each block proves the statement.
fn a_proof_splits_into_cases_with_an_if_and_each_block_proves_the_statement() {
    let found = messages(&format!(
        "fn p(n: u64) -> n == n {{\n  if n == 0 {{ same }} else {{ same }}\n}}\n\n{MAIN}"
    ));
    assert!(found.is_empty(), "{found:?}");
    let found = messages(&format!(
        "fn p(n: u64) -> n == 0 {{\n  if n == 0 {{ same }} else {{ same }}\n}}\n\n{MAIN}"
    ));
    // No block proves it, as the cases do not use what they split on yet, and
    // the first one that does not is what is said.
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("`n == 0` has `n` unknown"), "{found:?}");
}

#[derive(Debug)]
struct Linear {
    source: String,
    right: bool,
}

/// `line(n)` is `a * n + b`, and a proof by `unfold` and `arith` says so, or
/// says it is `a * n + b + 1`, which is not so.
fn linear(g: &mut Gen) -> Linear {
    let (a, b) = (g.below(9), g.below(9));
    let right = g.one_in(2);
    let said = if right {
        format!("{a} * n + {b}")
    } else {
        format!("{a} * n + {b} + 1")
    };
    Linear {
        source: format!(
            "fn line(n: Byte) -> Int {{ {a} * n + {b} }}\n\nfn p(n: Byte) -> line(n) == {said} {{\n  opened = unfold(line(n))\n  arith(opened)\n}}\n\n{MAIN}"
        ),
        right,
    }
}

/// The body of a function is what `unfold` gives, and `arith` gets a statement
/// from it exactly when the two sides differ by what it says.
fn arith_proves_what_an_unfolded_body_says_exactly_when_the_numbers_agree() {
    generate::check(141, 150, linear, |c| {
        let found = messages(&c.source);
        if c.right {
            assert!(found.is_empty(), "{found:?}");
        } else {
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("`arith` cannot get `line(n) =="), "{found:?}");
            assert!(found[0].contains("`opened`"), "{found:?}");
        }
    });
}

/// A product of unknowns is one unknown of its own, and `arith` multiplies out.
fn arith_proves_an_identity_of_products_and_refuses_one_that_is_not() {
    for (statement, holds) in [
        ("(n + 1) * (n + 1) == n * n + 2 * n + 1", true),
        ("(a + b) * (a + b) == a * a + 2 * a * b + b * b", true),
        ("a * (b + 1) == a * b + a", true),
        ("(n + 1) * (n + 1) == n * n + 2 * n + 2", false),
        ("a * b == b * a + 1", false),
    ] {
        let found = messages(&format!(
            "fn p(n: u64, a: u64, b: u64) -> {statement} {{ arith() }}\n\n{MAIN}"
        ));
        assert_eq!(found.is_empty(), holds, "{statement}: {found:?}");
    }
}

/// `unfold` takes the block of a case the proof is in, and asks for one when
/// the proof is not in any.
fn unfold_takes_the_block_of_the_case_it_is_in_and_asks_for_one_it_is_not() {
    let body = "fn pick(n: u64) -> u64 {\n  if n == 0 { 0 } else { n }\n}\n\n";
    let found = messages(&format!(
        "{body}fn p(n: u64) -> pick(n) == n {{\n  if n == 0 {{\n    same\n  }} else {{\n    opened = unfold(pick(n))\n    arith(opened)\n  }}\n}}\n\n{MAIN}"
    ));
    assert!(found.is_empty(), "{found:?}");
    // Outside the case, which block is taken is not known.
    let found = messages(&format!(
        "{body}fn p(n: u64) -> pick(n) == n {{\n  opened = unfold(pick(n))\n  arith(opened)\n}}\n\n{MAIN}"
    ));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("`unfold` needs `n == 0`"), "{found:?}");
    // In the case where `n` is 0, `same` works the statement out for it.
    let found = messages(&format!(
        "{body}fn p(n: u64) -> pick(n) == n + 1 {{\n  if n == 0 {{\n    same\n  }} else {{\n    opened = unfold(pick(n))\n    arith(opened)\n  }}\n}}\n\n{MAIN}"
    ));
    assert!(found.iter().any(|m| m.contains("which is false")), "{found:?}");
    // A name that is no proof is not handed to `arith`.
    let found = messages(&format!(
        "{body}fn p(n: u64) -> pick(n) == n {{ arith(nothing_here) }}\n\n{MAIN}"
    ));
    assert!(found.iter().any(|m| m.contains("names of proofs")), "{found:?}");
}

const INDUCTION: &str = include_str!("cases/proof_induction.smith");

/// `gauss` of `statements.md` and the sum of a double compile, each a proof
/// function that calls itself on a smaller value with its `decreases`.
fn a_proof_that_calls_itself_on_a_smaller_value_proves_gauss_and_the_sum_of_a_double() {
    let found = match check(INDUCTION.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    };
    assert!(found.is_empty(), "{found:?}");
}

fn refused(change: impl Fn(&str) -> String) -> Vec<String> {
    match check(change(INDUCTION).as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

/// A body with any one step changed to give another statement is refused,
/// and a call that is not on a smaller value is, as for any function.
fn a_proof_that_changes_a_step_is_refused_and_says_the_statement_owed() {
    // The statement is another one: the case of 0 is where it is false.
    let found = refused(|s| {
        s.replace(
            "2 * sum_to(n) == n * (n + 1)\n",
            "2 * sum_to(n) == n * (n + 1) + 1\n",
        )
    });
    assert!(found.iter().any(|m| m.contains("which is false")), "{found:?}");
    // `arith` is not handed what the step after needs.
    let found = refused(|s| s.replace("arith(earlier, opened)", "arith(opened)"));
    assert!(
        found
            .iter()
            .any(|m| m.contains("`arith` cannot get `(2 * sum_to(n))")),
        "{found:?}"
    );
    // The statement that is unfolded is for another number.
    let found = refused(|s| s.replace("unfold(sum_to(n))", "unfold(sum_to(n - 1))"));
    assert!(
        found.iter().any(|m| m.contains("`unfold` needs `(n - 1) == 0`")),
        "{found:?}"
    );
    // A call of the proof on a value that is not smaller does not end.
    let found = refused(|s| s.replace("earlier = gauss(n - 1)", "earlier = gauss(n)"));
    assert!(
        found.iter().any(|m| m.contains("`n` is smaller at this call")),
        "{found:?}"
    );
    // A proof that calls itself and has no `decreases` is refused.
    let found = refused(|s| {
        s.replace(
            "  requires n <= 255\n  decreases n\n{\n  if n == 0 {\n    same",
            "  requires n <= 255\n{\n  if n == 0 {\n    same",
        )
    });
    assert!(
        found.iter().any(|m| m.contains("decreases")),
        "{found:?}"
    );
}

/// A proof is erased: the program is the same with the proofs and without.
fn a_proof_function_is_in_no_executable() {
    let without: String = INDUCTION
        .split("\n\n")
        .filter(|part| !part.starts_with("fn twice_is_sum") && !part.starts_with("fn gauss"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let with = lower(INDUCTION.as_bytes()).expect("builds");
    let alone = lower(without.as_bytes()).expect("builds");
    // Where each instruction was written is the one thing that differs, as
    // the lines of the proofs are not in the program that has none.
    let unplaced = |text: String| {
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find("Place {") {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            rest = &rest[rest.find('}').map_or(rest.len(), |end| end + 1)..];
        }
        out.push_str(rest);
        out
    };
    assert_eq!(unplaced(format!("{with:?}")), unplaced(format!("{alone:?}")));
}

/// What a push and a slice are, written as proofs.
pub const LISTS: &str = "use std.list (push, freeze)\nuse std.console (Console, print)\n\n\
fn push_grows(xs: take List[Byte], x: take Byte) -> push(xs, x).size == xs.size + 1 {\n  arith()\n}\n\n\
fn slice_size(xs: Slice[Byte], a: u64, b: u64) -> xs[a..b].size == b - a\n  requires a <= b and b <= xs.size\n{\n  arith()\n}\n\n\
fn grown(xs: take List[Byte], x: take Byte) -> List[Byte] <Alloc> {\n  mut ys = xs\n  push(mut ys, x)\n  ys\n}\n\n\
fn cut(xs: Slice[Byte], a: u64, b: u64) -> u64\n  requires a <= b and b <= xs.size\n{\n  xs[a..b].size\n}\n\n\
fn main() <Console, Alloc> {\n  xs: List[Byte] = [1]\n  s: Slice[Byte] = freeze([1, 2, 3])\n  if 3 <= s.size {\n    print(\"{grown(take xs, 2).size} {cut(s, 1, 3)}\")\n  }\n}\n";

fn lists_refused(change: impl Fn(&str) -> String) -> Vec<String> {
    match check(change(LISTS).as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

/// A push is one more and a slice is the difference of its ends as the kernel's
/// evaluator works them out. The slice needs its range inside the list, and a
/// proof that does not say so has no size to use.
fn a_push_has_one_more_and_a_slice_has_the_difference_of_its_ends_only_where_it_is_made() {
    let found = lists_refused(|s| s.to_string());
    assert!(found.is_empty(), "{found:?}");
    // Another number than the evaluator gives.
    let found = lists_refused(|s| s.replace("xs.size + 1 {", "xs.size + 2 {"));
    assert!(found.iter().any(|m| m.contains("`arith` cannot get")), "{found:?}");
    let found = lists_refused(|s| s.replace("== b - a\n", "== b - a + 1\n"));
    assert!(found.iter().any(|m| m.contains("`arith` cannot get")), "{found:?}");
    // The range is not known to be inside the list: not the second end, not
    // the first.
    let found = lists_refused(|s| s.replace("requires a <= b and b <= xs.size\n{\n  arith()", "requires a <= b\n{\n  arith()"));
    assert!(found.iter().any(|m| m.contains("`arith` cannot get")), "{found:?}");
    let found = lists_refused(|s| s.replace("requires a <= b and b <= xs.size\n{\n  arith()", "requires b <= xs.size\n{\n  arith()"));
    assert!(found.iter().any(|m| m.contains("`arith` cannot get")), "{found:?}");
}

const BOUND: &str = "use std.console (Console, print)\n\n\
fn twice(n: u64) -> u64\n  requires n < 100\n{\n  k = n + n\n  k + 1\n}\n\n\
fn twice_and_one(n: u64) -> twice(n) == n + n + 1\n  requires n < 100\n{\n  opened = unfold(twice(n))\n  arith(opened)\n}\n\n\
fn main() <Console, Alloc> {\n  print(\"{twice(4)}\")\n}\n";

/// A name the body of a function binds is the value it is given, in what
/// `unfold` says, and what is said of it is checked as it is for any other.
fn unfold_gives_a_name_the_body_binds_as_the_value_it_is_given() {
    let found = match check(BOUND.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    };
    assert!(found.is_empty(), "{found:?}");
    let wrong = BOUND.replace("n + n + 1\n", "n + n + 2\n");
    let found = match check(wrong.as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    };
    assert!(found.iter().any(|m| m.contains("`arith` cannot get")), "{found:?}");
}

const CHAIN: &str = "fn b(n: u64) -> u64\n  requires n < 100\n{\n  n + 1\n}\n\n\
fn a(n: u64) -> u64\n  requires n < 100\n{\n  b(n)\n}\n\n\
fn small() -> b(1) < 3 { same }\n\n\
fn through(n: u64) -> a(n) == n + 1\n  requires n < 100\n{\n  opened_b = unfold(b(n))\n  opened_a = unfold(a(n))\n  q = replace(opened_b, opened_a)\n  arith(q)\n}\n\n";

/// `replace(eq, p)` gives the statement `p` proves with the right side of `eq`
/// put where its left side is written, so `a(n) == b(n)` with `b(n) == n + 1`
/// is `a(n) == n + 1`, which `arith` is handed as the only proof, and what
/// follows from a statement that was not rewritten is not what follows from it.
fn replace_puts_the_right_side_of_an_equality_where_the_left_side_is_written_in_a_proof() {
    let found = messages(&format!("{CHAIN}{MAIN}"));
    assert!(found.is_empty(), "{found:?}");
    // The statement that results is the one `arith` is handed: another number
    // is not got from it.
    let found = messages(&format!("{}{MAIN}", CHAIN.replace("a(n) == n + 1\n", "a(n) == n + 2\n")));
    assert!(found.iter().any(|m| m.contains("`arith` cannot get")), "{found:?}");
    // The other way round, `a(n)` is not written in `b(n) == (n + 1)`.
    let found = messages(&format!("{}{MAIN}", CHAIN.replace("replace(opened_b, opened_a)", "replace(opened_a, opened_b)")));
    assert!(
        found.iter().any(|m| m.contains("`a(n)` is not written in `b(n) == (n + 1)`")),
        "{found:?}"
    );
    // The first is a proof of an equality.
    let found = messages(&format!("{}{MAIN}", CHAIN.replace("q = replace(opened_b, opened_a)", "s = small()\n  q = replace(s, opened_a)")));
    assert!(found.iter().any(|m| m.contains("is not one")), "{found:?}");
    // What is handed is two names of proofs given before.
    for wrong in ["replace(opened_b)", "replace(opened_b, opened_a, opened_a)", "replace(opened_b, nothing_here)", "replace(opened_b, 1)"] {
        let found = messages(&format!("{}{MAIN}", CHAIN.replace("replace(opened_b, opened_a)", wrong)));
        assert!(found.iter().any(|m| m.contains("`replace` is handed two proofs given before it")), "{wrong}: {found:?}");
    }
    // A name given by `replace` is used after it and not before it.
    let found = messages(&format!("{}{MAIN}", CHAIN.replace("opened_a = unfold(a(n))\n  q = replace(opened_b, opened_a)", "q = replace(opened_b, opened_a)\n  opened_a = unfold(a(n))")));
    assert!(!found.is_empty(), "{found:?}");
}

const SIZE_OF_APPEND: &str = "use std.list (push, freeze)\nuse std.console (Console, print)\n\n\
fn append(a: take List[Byte], b: Slice[Byte]) -> List[Byte] <Alloc>\n  decreases b.size\n{\n  if b.size == 0 {\n    a\n  } else {\n    mut joined = append(take a, b[..b.size - 1])\n    push(mut joined, b[b.size - 1])\n    joined\n  }\n}\n\n\
fn size_of_append(a: List[Byte], b: Slice[Byte]) -> append(a, b).size == a.size + b.size\n  decreases b.size\n{\n  if b.size == 0 {\n    opened = unfold(append(a, b))\n    arith(opened)\n  } else {\n    earlier = size_of_append(a, b[..b.size - 1])\n    opened = unfold(append(a, b))\n    arith(earlier, opened)\n  }\n}\n\n\
fn size_of_append_three(a: List[Byte], b: Slice[Byte], c: Slice[Byte]) -> append(append(a, b), c).size == a.size + b.size + c.size {\n  first = size_of_append(a, b)\n  second = size_of_append(append(a, b), c)\n  arith(first, second)\n}\n\n\
fn needs_size(a: take List[Byte], b: Slice[Byte], p: append(a, b).size == a.size + b.size) -> List[Byte] <Alloc> {\n  append(take a, b)\n}\n\n\
fn main() <Console, Alloc> {\n  xs: List[Byte] = [1, 2]\n  ys: Slice[Byte] = freeze([3])\n  p = size_of_append(xs, ys)\n  joined = needs_size(take xs, ys, p)\n  print(\"{joined.size}\")\n}\n";

fn append_refused(change: impl Fn(&str) -> String) -> Vec<String> {
    match check(change(SIZE_OF_APPEND).as_bytes()) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.message).collect(),
    }
}

/// `size_of_append` compiles by induction on `b.size` using list-equality size
/// and case equalities/inequalities in `arith`, a caller has the proven fact,
/// any changed/dropped/swapped step is refused stating the statement owed, and
/// no executable holds the proof.
fn size_of_append_is_proven_by_induction_on_b_and_its_caller_has_the_fact() {
    let found = append_refused(|s| s.to_string());
    assert!(found.is_empty(), "{found:?}");

    // Flipping the condition to `if b.size != 0` also works in both cases:
    // `arith` uses `b.size != 0` in the first branch and `b.size == 0` in the second.
    let found = append_refused(|s| {
        s.replace(
            "  if b.size == 0 {\n    a\n  } else {\n    mut joined = append(take a, b[..b.size - 1])\n    push(mut joined, b[b.size - 1])\n    joined\n  }",
            "  if b.size != 0 {\n    mut joined = append(take a, b[..b.size - 1])\n    push(mut joined, b[b.size - 1])\n    joined\n  } else {\n    a\n  }",
        )
        .replace(
            "  if b.size == 0 {\n    opened = unfold(append(a, b))\n    arith(opened)\n  } else {\n    earlier = size_of_append(a, b[..b.size - 1])\n    opened = unfold(append(a, b))\n    arith(earlier, opened)\n  }",
            "  if b.size != 0 {\n    earlier = size_of_append(a, b[..b.size - 1])\n    opened = unfold(append(a, b))\n    arith(earlier, opened)\n  } else {\n    opened = unfold(append(a, b))\n    arith(opened)\n  }",
        )
    });
    assert!(found.is_empty(), "{found:?}");

    // Changing the statement owed to another number is refused by the kernel
    // stating the statement owed and the proof given, and a caller expecting
    // the original statement is also refused.
    let found = append_refused(|s| {
        s.replace(
            "-> append(a, b).size == a.size + b.size\n",
            "-> append(a, b).size == a.size + b.size + 1\n",
        )
    });
    assert!(
        found
            .iter()
            .any(|m| m.contains("`p` proves `append(xs, ys).size == xs.size + ys.size + 1`")
                && m.contains("which is not `append(xs, ys).size == xs.size + ys.size`")),
        "{found:?}"
    );
    let found = append_refused(|s| {
        s.replace(
            "append(a, b).size == a.size + b.size",
            "append(a, b).size == a.size + b.size + 1",
        )
    });
    assert!(
        found
            .iter()
            .any(|m| m.contains("`arith` cannot get `append(a, b).size == ((a.size + b.size) + 1)`")
                && m.contains("`opened`")),
        "{found:?}"
    );

    // Dropping `earlier` from the inductive step is refused, naming owed and given.
    let found = append_refused(|s| s.replace("arith(earlier, opened)", "arith(opened)"));
    assert!(
        found
            .iter()
            .any(|m| m.contains("`arith` cannot get `append(a, b).size == (a.size + b.size)`")
                && m.contains("`opened`")),
        "{found:?}"
    );

    // Dropping `opened` from the inductive step is refused, naming owed and given.
    let found = append_refused(|s| s.replace("arith(earlier, opened)", "arith(earlier)"));
    assert!(
        found
            .iter()
            .any(|m| m.contains("`arith` cannot get `append(a, b).size == (a.size + b.size)`")
                && m.contains("`earlier`")),
        "{found:?}"
    );

    // Dropping `opened` from the base case is refused.
    let found = append_refused(|s| s.replace("arith(opened)", "arith()"));
    assert!(
        found
            .iter()
            .any(|m| m.contains("`arith` cannot get `append(a, b).size == (a.size + b.size)`")
                && m.contains("no proof")),
        "{found:?}"
    );

    // Replacing `arith(opened)` with `opened` directly states owed and given.
    let found = append_refused(|s| s.replace("arith(opened)", "opened"));
    assert!(
        found
            .iter()
            .any(|m| m.contains("a proof of `append(a, b).size == (a.size + b.size)` is owed")
                && m.contains("`opened` proves `append(a, b) == a`")),
        "{found:?}"
    );

    // Replacing `arith(earlier, opened)` with `earlier` directly states owed and given.
    let found = append_refused(|s| s.replace("arith(earlier, opened)", "earlier"));
    assert!(
        found
            .iter()
            .any(|m| m.contains("a proof of `append(a, b).size == (a.size + b.size)` is owed")
                && m.contains("`earlier` proves")),
        "{found:?}"
    );

    // Replacing `arith(earlier, opened)` with `opened` directly states owed and
    // given, with indexing rendered cleanly rather than as internal core syntax.
    let found = append_refused(|s| s.replace("arith(earlier, opened)", "opened"));
    assert!(
        found.iter().any(|m| {
            m.contains("a proof of `append(a, b).size == (a.size + b.size)` is owed")
                && m.contains(
                    "`opened` proves `append(a, b) == push(append(a, b[0..b.size - 1]), b[b.size - 1])`",
                )
        }),
        "{found:?}"
    );

    // Unfolding a different call is refused.
    let found = append_refused(|s| {
        s.replace(
            "unfold(append(a, b))",
            "unfold(append(a, b[..b.size - 1]))",
        )
    });
    assert!(!found.is_empty(), "{found:?}");

    // Calling itself on a value that is not smaller is refused by termination.
    let found = append_refused(|s| {
        s.replace(
            "earlier = size_of_append(a, b[..b.size - 1])",
            "earlier = size_of_append(a, b)",
        )
    });
    assert!(
        found.iter().any(|m| m.contains("is smaller at this call")),
        "{found:?}"
    );

    // Soundness: `arith` cannot prove `a == b` for lists from `a.size == b.size`.
    let found = messages(&format!(
        "fn eq_lists(a: List[Byte], b: List[Byte]) -> a == b\n  requires a.size == b.size\n{{\n  arith()\n}}\n\n{MAIN}"
    ));
    assert!(
        found
            .iter()
            .any(|m| m.contains("`arith` proves an equality of whole numbers")),
        "{found:?}"
    );

    // Soundness: `unfold` avoids capturing a free variable under a local `Bind`.
    let capture_fn = "fn f(a: Nat) -> Nat\n  requires a < 100\n{\n  x = 1\n  a + x\n}\n\n";
    let found = messages(&format!(
        "{capture_fn}fn bad(x: Nat) -> f(x) == 2\n  requires x < 100\n{{\n  opened = unfold(f(x))\n  arith(opened)\n}}\n\n{MAIN}"
    ));
    assert!(
        found.iter().any(|m| m.contains("`arith` cannot get")),
        "{found:?}"
    );
    let found = messages(&format!(
        "{capture_fn}fn good(x: Nat) -> f(x) == x + 1\n  requires x < 100\n{{\n  opened = unfold(f(x))\n  arith(opened)\n}}\n\n{MAIN}"
    ));
    assert!(found.is_empty(), "{found:?}");

    // Soundness: a slice with a negative start bound gives no size in `arith`.
    let found = messages(&format!(
        "fn bad_neg(b: Slice[Byte], i: Int) -> b[i..0].size == 0 - i\n  requires i <= 0\n{{\n  arith()\n}}\n\n{MAIN}"
    ));
    assert!(
        found.iter().any(|m| m.contains("`arith` cannot get")),
        "{found:?}"
    );
    let found = messages(&format!(
        "fn good_int(b: Slice[Byte], i: Int) -> b[i..b.size].size == b.size - i\n  requires 0 <= i and i <= b.size\n{{\n  arith()\n}}\n\n{MAIN}"
    ));
    assert!(found.is_empty(), "{found:?}");

    // Erasure: no executable holds `size_of_append` or `size_of_append_three`.
    let without = "use std.list (push, freeze)\nuse std.console (Console, print)\n\n\
fn append(a: take List[Byte], b: Slice[Byte]) -> List[Byte] <Alloc>\n  decreases b.size\n{\n  if b.size == 0 {\n    a\n  } else {\n    mut joined = append(take a, b[..b.size - 1])\n    push(mut joined, b[b.size - 1])\n    joined\n  }\n}\n\n\
fn needs_size(a: take List[Byte], b: Slice[Byte]) -> List[Byte] <Alloc> {\n  append(take a, b)\n}\n\n\
fn main() <Console, Alloc> {\n  xs: List[Byte] = [1, 2]\n  ys: Slice[Byte] = freeze([3])\n  joined = needs_size(take xs, ys)\n  print(\"{joined.size}\")\n}\n";
    let with = lower(SIZE_OF_APPEND.as_bytes()).expect("builds");
    let alone = lower(without.as_bytes()).expect("builds");
    let unplaced = |text: String| {
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find("Place {") {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            rest = &rest[rest.find('}').map_or(rest.len(), |end| end + 1)..];
        }
        out.push_str(rest);
        out
    };
    assert_eq!(unplaced(format!("{with:?}")), unplaced(format!("{alone:?}")));
}

/// Regression test for seeded fuzzer panic (SMITH_SEED=10088841885225906210):
/// an unclosed effect list after a return type on a generic function is parsed
/// as a comparison statement, and calling that function must report a normal
/// diagnostic error with a valid source position instead of panicking in
/// `check_prop_call_args` when fitting `Ty::Param`.
fn unclosed_effect_list_on_generic_function_reports_error_without_panicking() {
    let source = "\
use std.console (Console, print)

struct Box[T] {
  item: T
}

fn f1[T](a: T) -> Box[str] <Console
  requires Copy[T]
  requires Discard[T]
{
  x1: T = a
  Box(item: \"hello\")
}

fn main() <Console> {
  y1 = f1(\"hello\")
}
";
    let errors = check(source.as_bytes()).expect_err("malformed unclosed effect list must fail");
    assert!(!errors.is_empty(), "expected at least one diagnostic");
    for e in &errors {
        assert!(e.pos.line >= 1 && e.pos.col >= 1, "invalid pos: {e:?}");
        assert!(!e.message.is_empty(), "empty message: {e:?}");
    }
}

fn generic_struct_proof_field_call_uses_struct_scope_and_type_args() {
    let good = "\
struct S[T] {
  p: fn(x: T, i: Nat) -> i == i
}

struct Wrap {
  s: S[i32]
}

fn use_nested(w: Wrap, x: i32, i: Nat) -> i == i {
  w.s.p(x, i)
}

fn main() {
  s: S[i32] = S(p: fn(x: i32, i: Nat) -> i == i { arith })
  s.p(42, 1)
  w = Wrap(s: s)
  w.s.p(7, 2)
}
";
    let errors = check(good.as_bytes());
    assert!(errors.is_ok(), "unexpected errors: {errors:?}");

    let bad = "\
struct S[T] {
  p: fn(x: T, i: Nat) -> i == i
}

fn main() {
  s: S[i32] = S(p: fn(x: i32, i: Nat) -> i == i { arith })
  s.p(\"wrong\", 1)
}
";
    assert!(
        check(bad.as_bytes()).is_err(),
        "passing str to S[i32].p(x: T, i: Nat) must fail type checking"
    );
}

