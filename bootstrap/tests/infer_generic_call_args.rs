//! A call argument whose own type parameters appear only in its return type
//! (such as a trait function `SqlTable.table("...") -> Table[Row]` or a
//! generic function `make[T]() -> Box[T]`) waits for later arguments or the
//! surrounding expected type to settle its type arguments. When nothing
//! settles them (or the expected type does not match), the checker reports a
//! diagnostic instead of letting an unresolved call reach lowering.

use smith::diag::Error;
use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "sql_insert_infers_inline_sql_table_from_row_argument",
        sql_insert_infers_inline_sql_table_from_row_argument,
    ),
    (
        "sql_insert_infers_inline_sql_table_from_bound_row",
        sql_insert_infers_inline_sql_table_from_bound_row,
    ),
    (
        "generic_call_infers_earlier_return_only_trait_arg_from_later_arg",
        generic_call_infers_earlier_return_only_trait_arg_from_later_arg,
    ),
    (
        "generic_call_infers_earlier_return_only_free_fn_arg_from_later_arg",
        generic_call_infers_earlier_return_only_free_fn_arg_from_later_arg,
    ),
    (
        "nested_generic_call_infers_from_expected_return_type",
        nested_generic_call_infers_from_expected_return_type,
    ),
    (
        "unconstrained_sql_table_and_count_report_errors_without_ice",
        unconstrained_sql_table_and_count_report_errors_without_ice,
    ),
    (
        "mismatched_expected_type_on_return_only_trait_call_reports_error_without_ice",
        mismatched_expected_type_on_return_only_trait_call_reports_error_without_ice,
    ),
    (
        "unconstrained_user_free_generic_return_only_reports_error_without_ice",
        unconstrained_user_free_generic_return_only_reports_error_without_ice,
    ),
];

fn errors(source: &str) -> Vec<Error> {
    check(source.as_bytes()).err().unwrap_or_default()
}

fn outcome(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    scalar::run(&program)
}

/// Issue #2093: passing an untyped inline `sql.table("...")` directly into
/// `sql.insert` alongside a row constructor infers `Table[Row]` and runs.
fn sql_insert_infers_inline_sql_table_from_row_argument() {
    let source = r#"
use std.console (Console, print)
use std.sql as sql

struct ConnectionRow {
  id: Nat
  name: str
}

fn main() <Console, Alloc> {
  sql.memory {
    _ = sql.insert(sql.table("connections"), ConnectionRow(id: 1, name: "primary"))
    _ = sql.insert(sql.table("connections"), ConnectionRow(id: 2, name: "replica"))
    t: sql.Table[ConnectionRow] = sql.table("connections")
    match sql.from(t) |> sql.all() {
      .ok(rows) { print("{rows.size}") }
      .err(e) { print("err:{e}") }
    }
  }
}
"#;
    let found = errors(source);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(outcome(source).stdout, b"2\n");
}

/// Passing an untyped inline `sql.table("...")` into `sql.insert` alongside a
/// local variable row infers `Table[Row]`.
fn sql_insert_infers_inline_sql_table_from_bound_row() {
    let source = r#"
use std.console (Console, print)
use std.sql as sql

struct Item {
  id: Nat
  label: str
}

fn main() <Console, Alloc> {
  row = Item(id: 7, label: "ok")
  sql.memory {
    _ = sql.insert(sql.table("items"), row)
    t: sql.Table[Item] = sql.table("items")
    match sql.from(t) |> sql.one() {
      .ok(found) { print("{found.id}:{found.label}") }
      .err(e) { print("err:{e}") }
    }
  }
}
"#;
    let found = errors(source);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(outcome(source).stdout, b"7:ok\n");
}

/// General bidirectional inference: an earlier trait call returning `Box[T]`
/// where `T` only appears in the return type is inferred from a later argument
/// of the enclosing generic call.
fn generic_call_infers_earlier_return_only_trait_arg_from_later_arg() {
    let source = r#"
use std.console (Console, print)

struct Box[T] {
  tag: str
  marker: Option[T]
}

trait MakeBox[T] {
  fn make_box(tag: str) -> Box[T]
}

impl[T] MakeBox[T] {
  fn make_box(tag: str) -> Box[T] {
    Box(tag: tag, marker: .none)
  }
}

struct Item {
  value: Nat
}

fn combine[T: Copy](b: Box[T], item: T) -> (str, T) {
  (b.tag, item)
}

fn main() <Console, Alloc> {
  (tag, item) = combine(make_box("a"), Item(value: 42))
  print("{tag}:{item.value}")
}
"#;
    let found = errors(source);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(outcome(source).stdout, b"a:42\n");
}

/// General bidirectional inference for a free generic function whose whole-number
/// type parameter only appears in its return type.
fn generic_call_infers_earlier_return_only_free_fn_arg_from_later_arg() {
    let source = r#"
use std.console (Console, print)

struct Box[most: Nat] {
  at: 0..most
}

fn top[most: Pos]() -> Box[most] {
  Box(at: most - 1)
}

fn sum_boxes[n: Nat](a: Box[n], b: Box[n]) -> Nat {
  a.at + b.at
}

fn main() <Console, Alloc> {
  b: Box[5] = Box(at: 2)
  print("{sum_boxes(top(), b)}")
}
"#;
    let found = errors(source);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(outcome(source).stdout, b"6\n");
}

/// Nested generic pass-through call `sql.from(sql.table("..."))` propagates an
/// expected `sql.Query[Row]` down to `sql.table(...)`.
fn nested_generic_call_infers_from_expected_return_type() {
    let source = r#"
use std.console (Console, print)
use std.sql as sql

struct User {
  id: Nat
  name: str
}

fn main() <Console, Alloc> {
  sql.memory {
    _ = sql.insert(sql.table("users"), User(id: 1, name: "ada"))
    q: sql.Query[User] = sql.from(sql.table("users"))
    match sql.all(q) {
      .ok(rows) {
        if rows.size > 0 {
          print("{rows.size}:{rows[0].name}")
        }
      }
      .err(e) { print("err:{e}") }
    }
  }
}
"#;
    let found = errors(source);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(outcome(source).stdout, b"1:ada\n");
}

/// Genuinely unconstrained `sql.table("...")` calls must report type errors
/// during checking and never panic in lowering.
fn unconstrained_sql_table_and_count_report_errors_without_ice() {
    let bare = r#"
use std.sql as sql

fn main() <Alloc> {
  t = sql.table("connections")
}
"#;
    let bare_errors = errors(bare);
    assert!(!bare_errors.is_empty(), "expected error for bare sql.table");
    assert!(
        bare_errors.iter().any(|e| e.message.contains("table")),
        "expected error naming `table`, got {bare_errors:?}"
    );

    let through_count = r#"
use std.sql as sql

fn main() <Alloc> {
  sql.memory {
    _ = sql.count(sql.from(sql.table("connections")))
  }
}
"#;
    let count_errors = errors(through_count);
    assert!(
        !count_errors.is_empty(),
        "expected error for unconstrained sql.count(sql.from(sql.table(...)))"
    );
    assert!(
        count_errors.iter().any(|e| e.message.contains("table")),
        "expected error naming `table`, got {count_errors:?}"
    );
}

/// A return-only trait call whose expected type does not match its return
/// constructor must report a type error instead of silently returning
/// `Ty::Unknown` and panicking in lowering.
fn mismatched_expected_type_on_return_only_trait_call_reports_error_without_ice() {
    let source = r#"
use std.sql as sql

fn main() <Alloc> {
  x: Nat = sql.table("connections")
}
"#;
    let found = errors(source);
    assert!(
        !found.is_empty(),
        "expected error for `x: Nat = sql.table(...)`"
    );
    assert!(
        found.iter().any(|e| e.message.contains("table")),
        "expected error naming `table`, got {found:?}"
    );
}

/// An unconstrained call to a user-defined free generic function whose type
/// parameter appears only in its return type (both with and without a
/// `requires` bound) must report a diagnostic and never panic in lowering.
fn unconstrained_user_free_generic_return_only_reports_error_without_ice() {
    let with_bound = r#"
struct Box[T] {
  tag: str
  marker: Option[T]
}

trait Make[T] {
  fn make(tag: str) -> Box[T]
}

impl[T] Make[T] {
  fn make(tag: str) -> Box[T] {
    Box(tag: tag, marker: .none)
  }
}

fn make_box[T](tag: str) -> Box[T]
  requires Make[T]
{
  Make.make(tag)
}

fn main() {
  _ = make_box("a")
}
"#;
    let bound_errors = errors(with_bound);
    assert!(
        !bound_errors.is_empty(),
        "expected error for unconstrained bounded free generic call"
    );
    assert!(
        bound_errors.iter().any(|e| e.message.contains("make_box")),
        "expected error naming `make_box`, got {bound_errors:?}"
    );
    assert!(lower(with_bound.as_bytes()).is_err());

    let without_bound = r#"
struct Box[T] {
  tag: str
  marker: Option[T]
}

fn make_box[T](tag: str) -> Box[T] {
  Box(tag: tag, marker: .none)
}

fn main() {
  _ = make_box("a")
}
"#;
    let plain_errors = errors(without_bound);
    assert!(
        !plain_errors.is_empty(),
        "expected error for unconstrained unbounded free generic call"
    );
    assert!(lower(without_bound.as_bytes()).is_err());
}

