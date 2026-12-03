//! `std.sql`: typed `|>` query builder with compile-time predicate/projection
//! lowering, linear `Tx` transactions, parameterized fragments, and swappable
//! `<Sql>` handlers (in-memory execution, SQLite `?` and PostgreSQL `$1`
//! dialect rendering).

use smith::scalar;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "query_builder_pipeline_runs_in_memory_and_renders_sqlite_and_postgres",
        query_builder_pipeline_runs_in_memory_and_renders_sqlite_and_postgres,
    ),
    (
        "parameterized_fragments_render_dialects_and_refuse_raw_dynamic_strings",
        parameterized_fragments_render_dialects_and_refuse_raw_dynamic_strings,
    ),
    (
        "compile_time_refusal_of_invalid_predicates_and_projections",
        compile_time_refusal_of_invalid_predicates_and_projections,
    ),
    (
        "linear_tx_handle_refuses_drop_and_double_use_and_transaction_commits_and_rolls_back",
        linear_tx_handle_refuses_drop_and_double_use_and_transaction_commits_and_rolls_back,
    ),
    (
        "property_where_matches_smith_filter_and_never_interpolates_params",
        property_where_matches_smith_filter_and_never_interpolates_params,
    ),
    (
        "trait_impl_lowering_and_first_class_function_value_refusal",
        trait_impl_lowering_and_first_class_function_value_refusal,
    ),
    (
        "null_comparisons_utf8_quoting_dml_rendering_and_edge_cases",
        null_comparisons_utf8_quoting_dml_rendering_and_edge_cases,
    ),
];

fn run_eval(source: &str) -> String {
    let program = lower(source.as_bytes())
        .unwrap_or_else(|e| panic!("expected program to compile, got errors:\n{e:#?}\n\n{source}"));
    let outcome = scalar::run(&program);
    assert_eq!(
        outcome.status,
        0,
        "program failed in evaluator with status {}\noutput so far:\n{}\n\n{source}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout)
    );
    String::from_utf8(outcome.stdout).expect("valid utf-8 output")
}

fn check_refused(source: &str, must_contain: &[&str]) {
    let err = check(source.as_bytes())
        .expect_err(&format!("expected compile-time refusal for:\n{source}"));
    let combined = err
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for needle in must_contain {
        assert!(
            combined.to_lowercase().contains(&needle.to_lowercase()),
            "expected diagnostic mentioning {needle:?}, got:\n{combined}\n\nsource:\n{source}"
        );
    }
}

fn query_builder_pipeline_runs_in_memory_and_renders_sqlite_and_postgres() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
  age: Int
  active: bool
}

fn active_adults(users: sql.Table[User], min_age: Int) -> Result[List[User], sql.Error] <Sql, Alloc> {
  sql.from(users)
    |> sql.where { u -> u.age >= min_age and u.active }
    |> sql.order_by(.asc) { u -> u.name }
    |> sql.limit(50)
    |> sql.all()
}

fn find_by_name(users: sql.Table[User], target: str) -> Result[List[User], sql.Error] <Sql, Alloc> {
  sql.from(users)
    |> sql.where { u -> u.name == target }
    |> sql.all()
}

fn render_with_sqlite[T](body: fn() -> T <Sql>) -> (T, str, Nat) <Alloc> {
  mut last_sql = ""
  mut last_count: Nat = 0
  res = sql.Sql(
    query: fn(stmt) {
      r = sql.render_sqlite(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok([])
    },
    execute: fn(stmt) {
      r = sql.render_sqlite(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok(0)
    },
    begin: { .ok(sql.make_tx(1)) },
    commit: fn(tx) {
      _ = sql.release_tx(take tx)
      .ok(())
    },
    rollback: fn(tx) {
      _ = sql.release_tx(take tx)
      .ok(())
    },
    body: body,
  )
  (res, last_sql, last_count)
}

fn render_with_postgres[T](body: fn() -> T <Sql>) -> (T, str, Nat) <Alloc> {
  mut last_sql = ""
  mut last_count: Nat = 0
  res = sql.Sql(
    query: fn(stmt) {
      r = sql.render_postgres(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok([])
    },
    execute: fn(stmt) {
      r = sql.render_postgres(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok(0)
    },
    begin: { .ok(sql.make_tx(1)) },
    commit: fn(tx) {
      _ = sql.release_tx(take tx)
      .ok(())
    },
    rollback: fn(tx) {
      _ = sql.release_tx(take tx)
      .ok(())
    },
    body: body,
  )
  (res, last_sql, last_count)
}

fn main() <Console, Alloc> {
  users: sql.Table[User] = sql.table("users")

  // 1. Run under in-memory handler
  sql.memory {
    _ = sql.insert(users, User(id: 1, name: "Zoe", age: 30, active: true))
    _ = sql.insert(users, User(id: 2, name: "Ada", age: 25, active: true))
    _ = sql.insert(users, User(id: 3, name: "Bob", age: 17, active: true))
    _ = sql.insert(users, User(id: 4, name: "Cal", age: 40, active: false))

    match active_adults(users, 21) {
      .ok(rows) {
        print("mem:{rows.size}")
        loop i in 0..rows.size {
          print("row:{rows[i].name}:{rows[i].age}")
        }
      }
      .err(e) { print("err:{e}") }
    }

    // one() succeeds on unique match
    one_res = sql.from(users) |> sql.where { u -> u.id == 2 } |> sql.one()
    match one_res {
      .ok(u) { print("one:{u.name}") }
      .err(e) { print("one_err:{e}") }
    }

    // delete() removes matching rows
    del_res = sql.from(users) |> sql.where { u -> not u.active } |> sql.delete()
    match del_res {
      .ok(n) { print("deleted:{n}") }
      .err(e) { print("del_err:{e}") }
    }
    match sql.from(users) |> sql.all() {
      .ok(rest) { print("remaining:{rest.size}") }
      .err(e) { print("rest_err:{e}") }
    }
  }

  // 2. Run the exact same <Sql> function under SQLite & PostgreSQL renderers
  (_, sqlite_sql, sqlite_n) = render_with_sqlite { active_adults(users, 21) }
  (_, pg_sql, pg_n) = render_with_postgres { active_adults(users, 21) }
  print("sqlite:{sqlite_n}:{sqlite_sql}")
  print("pg:{pg_n}:{pg_sql}")

  // 3. Injection payload as captured parameter is bound, never interpolated
  evil = "'; DROP TABLE users; --"
  (_, evil_sqlite, evil_sn) = render_with_sqlite { find_by_name(users, evil) }
  (_, evil_pg, evil_pn) = render_with_postgres { find_by_name(users, evil) }
  print("evil_sqlite:{evil_sn}:{evil_sqlite}")
  print("evil_pg:{evil_pn}:{evil_pg}")
}
"#;

    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "mem:2");
    assert_eq!(lines[1], "row:Ada:25");
    assert_eq!(lines[2], "row:Zoe:30");
    assert_eq!(lines[3], "one:Ada");
    assert_eq!(lines[4], "deleted:1");
    assert_eq!(lines[5], "remaining:3");
    assert_eq!(
        lines[6],
        "sqlite:1:SELECT * FROM \"users\" WHERE (\"age\" >= ? AND \"active\") ORDER BY \"name\" ASC LIMIT 50"
    );
    assert_eq!(
        lines[7],
        "pg:1:SELECT * FROM \"users\" WHERE (\"age\" >= $1 AND \"active\") ORDER BY \"name\" ASC LIMIT 50"
    );
    assert_eq!(
        lines[8],
        "evil_sqlite:1:SELECT * FROM \"users\" WHERE \"name\" = ?"
    );
    assert_eq!(
        lines[9],
        "evil_pg:1:SELECT * FROM \"users\" WHERE \"name\" = $1"
    );
    assert!(!lines[8].contains("DROP TABLE"));
    assert!(!lines[9].contains("DROP TABLE"));
}

fn parameterized_fragments_render_dialects_and_refuse_raw_dynamic_strings() {
    let ok_source = r#"
use std.console (Console, print)
use std.sql

fn main() <Console, Alloc> {
  min_age: Int = 21
  evil = "'; DROP TABLE users; --"
  frag = sql.fragment("WITH ranked AS (SELECT *, ROW_NUMBER() OVER (ORDER BY age DESC) AS rn FROM users WHERE age >= ")
    |> sql.param(min_age)
    |> sql.sql_text(" AND name <> ")
    |> sql.param(evil)
    |> sql.sql_text(") SELECT * FROM ranked WHERE rn <= ")
    |> sql.param(10)

  s = sql.render_fragment_sqlite(frag)
  p = sql.render_fragment_postgres(frag)
  print("sqlite:{s.params.size}:{s.sql}")
  print("pg:{p.params.size}:{p.sql}")
}
"#;
    let out = run_eval(ok_source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        "sqlite:3:WITH ranked AS (SELECT *, ROW_NUMBER() OVER (ORDER BY age DESC) AS rn FROM users WHERE age >= ? AND name <> ?) SELECT * FROM ranked WHERE rn <= ?"
    );
    assert_eq!(
        lines[1],
        "pg:3:WITH ranked AS (SELECT *, ROW_NUMBER() OVER (ORDER BY age DESC) AS rn FROM users WHERE age >= $1 AND name <> $2) SELECT * FROM ranked WHERE rn <= $3"
    );
    assert!(!lines[0].contains("DROP TABLE"));
    assert!(!lines[1].contains("DROP TABLE"));

    // Interpolated string in fragment() is refused at compile time
    let interp_frag = r#"
use std.sql

fn bad(name: str) -> sql.Fragment <Alloc> {
  sql.fragment("SELECT * FROM users WHERE name = '{name}'")
}

fn main() <Alloc> {
  _ = bad("alice")
}
"#;
    check_refused(interp_frag, &["fragment", "literal"]);

    // Variable (non-literal) in fragment() is refused at compile time
    let var_frag = r#"
use std.sql

fn bad(raw: str) -> sql.Fragment <Alloc> {
  sql.fragment(raw)
}

fn main() <Alloc> {
  _ = bad("SELECT 1")
}
"#;
    check_refused(var_frag, &["fragment", "literal"]);

    // Interpolated string in sql_text() is refused at compile time
    let interp_append = r#"
use std.sql

fn bad(name: str) -> sql.Fragment <Alloc> {
  sql.fragment("SELECT * FROM users")
    |> sql.sql_text(" WHERE name = '{name}'")
}

fn main() <Alloc> {
  _ = bad("alice")
}
"#;
    check_refused(interp_append, &["sql_text", "literal"]);
}

fn compile_time_refusal_of_invalid_predicates_and_projections() {
    // 1. Type-mismatched predicate (`u.age >= "oops"`) refused by Smith's normal typechecker
    let type_mismatch = r#"
use std.sql

struct User {
  age: Int
}

fn bad(users: sql.Table[User]) -> sql.Query[User] <Alloc> {
  sql.from(users)
    |> sql.where { u -> u.age >= "oops" }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  _ = bad(t)
}
"#;
    check_refused(type_mismatch, &["Int"]);

    // 2. Unsupported function call in predicate (`helper(u.age) > 0`)
    let call_in_where = r#"
use std.sql

struct User {
  age: Int
}

fn helper(x: Int) -> Int { x }

fn bad(users: sql.Table[User]) -> sql.Query[User] <Alloc> {
  sql.from(users)
    |> sql.where { u -> helper(u.age) > 0 }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  _ = bad(t)
}
"#;
    check_refused(call_in_where, &["helper", "sql.where"]);

    // 3. Indexing a list inside predicate
    let index_in_where = r#"
use std.sql

struct User {
  age: Int
}

fn bad(users: sql.Table[User], xs: List[Int]) -> sql.Query[User] <Alloc> {
  sql.from(users)
    |> sql.where { u -> xs.size > 0 and u.age == xs[0] }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  _ = bad(t, [1])
}
"#;
    check_refused(index_in_where, &["indexing", "sql.where"]);

    // 4. Local binding / multi-statement body inside predicate
    let multi_stmt_where = r#"
use std.sql

struct User {
  age: Int
}

fn bad(users: sql.Table[User]) -> sql.Query[User] <Alloc> {
  sql.from(users)
    |> sql.where { u ->
      x = u.age
      x > 10
    }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  _ = bad(t)
}
"#;
    check_refused(multi_stmt_where, &["sql.where"]);

    // 5. Unsupported expression in order_by
    let bad_order_by = r#"
use std.sql

struct User {
  name: str
}

fn helper(s: str) -> str { s }

fn bad(users: sql.Table[User]) -> sql.Query[User] <Alloc> {
  sql.from(users)
    |> sql.order_by(.asc) { u -> helper(u.name) }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  _ = bad(t)
}
"#;
    check_refused(bad_order_by, &["sql.order_by"]);
}

fn linear_tx_handle_refuses_drop_and_double_use_and_transaction_commits_and_rolls_back() {
    // 1. Dropped Tx refused at compile time
    let dropped_tx = r#"
use std.sql
use std.sql (Sql)

fn bad() -> Result[(), sql.Error] <Sql> {
  tx = try sql.begin()
  .ok(())
}

fn main() <Alloc> {
  sql.memory { _ = bad() }
}
"#;
    check_refused(dropped_tx, &["tx"]);

    // 2. Double-used Tx refused at compile time
    let double_tx = r#"
use std.sql
use std.sql (Sql)

fn bad() -> Result[(), sql.Error] <Sql> {
  tx = try sql.begin()
  try sql.commit(take tx)
  sql.rollback(take tx)
}

fn main() <Alloc> {
  sql.memory { _ = bad() }
}
"#;
    check_refused(double_tx, &["tx"]);

    // 3. Tx only consumed on one branch refused at compile time
    let partial_tx = r#"
use std.sql
use std.sql (Sql)

fn bad(ok: bool) -> Result[(), sql.Error] <Sql> {
  tx = try sql.begin()
  if ok {
    sql.commit(take tx)
  } else {
    .ok(())
  }
}

fn main() <Alloc> {
  sql.memory { _ = bad(true) }
}
"#;
    check_refused(partial_tx, &["tx"]);

    // 4. `sql.transaction` commits on `.ok` and rolls back on `.err`
    let tx_runtime = r#"
use std.console (Console, print)
use std.sql

struct Item {
  id: Int
  label: str
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  sql.memory {
    // Transaction that succeeds -> committed
    r1: Result[(), sql.Error] = sql.transaction {
      _ = try sql.insert(items, Item(id: 1, label: "kept"))
      .ok(())
    }
    _ = r1

    // Transaction that fails -> rolled back
    r2: Result[(), sql.Error] = sql.transaction {
      _ = try sql.insert(items, Item(id: 2, label: "rolled_back"))
      .err(.query("abort"))
    }
    _ = r2

    all_res = sql.from(items) |> sql.order_by(.asc) { i -> i.id } |> sql.all()
    match all_res {
      .ok(rows) {
        print("count:{rows.size}")
        loop i in 0..rows.size {
          print("item:{rows[i].id}:{rows[i].label}")
        }
      }
      .err(e) { print("err:{e}") }
    }
  }
}
"#;
    let out = run_eval(tx_runtime);
    assert_eq!(out, "count:1\nitem:1:kept\n");
}

#[derive(Clone, Debug)]
struct RowCase {
    name: String,
    age: i64,
    active: bool,
}

#[derive(Debug)]
struct QueryCase {
    rows: Vec<RowCase>,
    min_age: i64,
    excluded_name: String,
    require_active: bool,
    desc: bool,
    limit: usize,
}

fn gen_query_case(g: &mut Gen) -> QueryCase {
    let names = [
        "ada",
        "bob",
        "cal",
        "dan",
        "eve",
        "'; DROP TABLE users; --",
    ];
    let n = 3 + g.below(4);
    let mut rows = Vec::with_capacity(n);
    for i in 0..n {
        rows.push(RowCase {
            name: names[(i + g.below(names.len())) % names.len()].to_string(),
            age: 10 + g.below(50) as i64,
            active: g.one_in(2),
        });
    }
    let min_age = 15 + g.below(35) as i64;
    let excluded_name = g
        .pick(&[
            "'; DROP TABLE users; --",
            "x' OR '1'='1",
            "bob",
            "sentinel_never_in_sql",
        ])
        .to_string();
    QueryCase {
        rows,
        min_age,
        excluded_name,
        require_active: g.one_in(2),
        desc: g.one_in(2),
        limit: 1 + g.below(5),
    }
}

fn property_where_matches_smith_filter_and_never_interpolates_params() {
    generate::check(
        1411,
        2,
        |g| (0..6).map(|_| gen_query_case(g)).collect::<Vec<_>>(),
        |cases| {
            let mut body = String::new();
            let mut expectations = Vec::new();

            for (idx, c) in cases.iter().enumerate() {
                let mut expected: Vec<&RowCase> = c
                    .rows
                    .iter()
                    .filter(|r| {
                        r.age >= c.min_age
                            && r.name != c.excluded_name
                            && (!c.require_active || r.active)
                    })
                    .collect();
                expected.sort_by(|a, b| {
                    let ord = a.age.cmp(&b.age);
                    if c.desc { ord.reverse() } else { ord }
                });
                expected.truncate(c.limit);
                expectations.push((c, expected));

                let mut inserts = String::new();
                for (i, r) in c.rows.iter().enumerate() {
                    inserts.push_str(&format!(
                        "    _ = sql.insert(users, User(id: {}, name: {:?}, age: {}, active: {}))\n",
                        i + 1,
                        r.name,
                        r.age,
                        r.active
                    ));
                }

                let dir = if c.desc { ".desc" } else { ".asc" };

                body.push_str(&format!(
                    r#"
  users_{idx}: sql.Table[User] = sql.table("users_{idx}")
  min_age_{idx}: Int = {min_age}
  excluded_{idx} = {excluded:?}

  q_{idx} = sql.from(users_{idx})
    |> sql.where {pred}
    |> sql.order_by({dir}) {{ u -> u.age }}
    |> sql.limit({limit})

  rs_{idx} = sql.render_query_sqlite(q_{idx})
  rp_{idx} = sql.render_query_postgres(q_{idx})
  print("SQLITE:{idx}:{{rs_{idx}.params.size}}:{{rs_{idx}.sql}}")
  print("PG:{idx}:{{rp_{idx}.params.size}}:{{rp_{idx}.sql}}")
{inserts}
  match sql.all(q_{idx}) {{
    .ok(rows) {{
      print("COUNT:{idx}:{{rows.size}}")
      loop i in 0..rows.size {{
        print("ROW:{idx}:{{rows[i].age}}:{{rows[i].active}}")
      }}
    }}
    .err(e) {{ print("ERR:{idx}:{{e}}") }}
  }}
"#,
                    idx = idx,
                    min_age = c.min_age,
                    excluded = c.excluded_name,
                    pred = if c.require_active {
                        format!(
                            "{{ u -> u.age >= min_age_{idx} and u.name != excluded_{idx} and u.active }}"
                        )
                    } else {
                        format!("{{ u -> u.age >= min_age_{idx} and u.name != excluded_{idx} }}")
                    },
                    dir = dir,
                    limit = c.limit,
                    inserts = inserts.replace("sql.insert(users,", &format!("sql.insert(users_{idx},")),
                ));
            }

            let source = format!(
                r#"
use std.console (Console, print)
use std.sql

struct User {{
  id: Int
  name: str
  age: Int
  active: bool
}}

fn main() <Console, Alloc> {{
  sql.memory {{
{body}  }}
}}
"#
            );

            let out = run_eval(&source);
            let lines: Vec<&str> = out.lines().collect();
            let mut cursor = 0;

            for (idx, (c, expected)) in expectations.iter().enumerate() {
                let sqlite_line = lines[cursor];
                cursor += 1;
                let pg_line = lines[cursor];
                cursor += 1;

                assert!(
                    sqlite_line.starts_with(&format!("SQLITE:{idx}:2:")),
                    "expected 2 bound params in SQLite, got {sqlite_line}"
                );
                assert!(
                    pg_line.starts_with(&format!("PG:{idx}:2:")),
                    "expected 2 bound params in Postgres, got {pg_line}"
                );
                assert!(
                    !sqlite_line.contains(&c.excluded_name),
                    "parameter value leaked into SQLite SQL: {sqlite_line}"
                );
                assert!(
                    !pg_line.contains(&c.excluded_name),
                    "parameter value leaked into Postgres SQL: {pg_line}"
                );
                assert!(pg_line.contains("$1") && pg_line.contains("$2"));

                assert_eq!(lines[cursor], format!("COUNT:{idx}:{}", expected.len()));
                cursor += 1;
                for row in expected {
                    assert_eq!(
                        lines[cursor],
                        format!("ROW:{idx}:{}:{}", row.age, row.active)
                    );
                    cursor += 1;
                }
            }
        },
    );
}

fn trait_impl_lowering_and_first_class_function_value_refusal() {
    // 1. Valid `sql.where`, `sql.order_by`, `sql.fragment`, and named-arg `sql.sql_text` inside a trait `impl`
    let impl_ok = r#"
use std.console (Console, print)
use std.sql

struct User {
  id: Int
  name: str
  age: Int
}

trait UserRepo[T] {
  fn adults(repo: T, min_age: Int) -> sql.Query[User] <Alloc>
  fn frag(repo: T, min_age: Int) -> sql.Fragment <Alloc>
}

struct Repo {
  users: sql.Table[User]
}

impl UserRepo[Repo] {
  fn adults(repo: Repo, min_age: Int) -> sql.Query[User] <Alloc> {
    sql.from(repo.users)
      |> sql.where { u -> u.age >= min_age }
      |> sql.order_by(.asc) { u -> u.name }
  }

  fn frag(repo: Repo, min_age: Int) -> sql.Fragment <Alloc> {
    base = sql.fragment("SELECT * FROM users WHERE age >= ") |> sql.param(min_age)
    sql.sql_text(text: " AND 1 = 1", f: base)
  }
}

fn main() <Console, Alloc> {
  users: sql.Table[User] = sql.table("users")
  repo = Repo(users: users)

  rf = sql.render_fragment_postgres(UserRepo.frag(repo, 21))
  print("frag:{rf.params.size}:{rf.sql}")

  sql.memory {
    _ = sql.insert(users, User(id: 1, name: "Zoe", age: 30))
    _ = sql.insert(users, User(id: 2, name: "Ada", age: 18))
    _ = sql.insert(users, User(id: 3, name: "Cal", age: 25))
    match sql.all(UserRepo.adults(repo, 21)) {
      .ok(rows) {
        print("count:{rows.size}")
        loop i in 0..rows.size {
          print("row:{rows[i].name}")
        }
      }
      .err(e) { print("err:{e}") }
    }
  }
}
"#;
    let out = run_eval(impl_ok);
    assert_eq!(
        out,
        "frag:1:SELECT * FROM users WHERE age >= $1 AND 1 = 1\ncount:2\nrow:Cal\nrow:Zoe\n"
    );

    // 2. Dynamic `sql.fragment(raw)` inside a trait `impl` is refused at compile time
    let impl_bad_frag = r#"
use std.sql

trait Bad[T] {
  fn make(x: T, raw: str) -> sql.Fragment <Alloc>
}

struct S {
  n: Int
}

impl Bad[S] {
  fn make(x: S, raw: str) -> sql.Fragment <Alloc> {
    sql.fragment(raw)
  }
}

fn main() <Alloc> {
  _ = Bad.make(S(n: 1), "SELECT 1")
}
"#;
    check_refused(impl_bad_frag, &["fragment", "literal"]);

    // 3. Named-arg dynamic `sql.sql_text(text: ..., f: ...)` is refused at compile time
    let named_bad_text = r#"
use std.sql

fn bad(name: str) -> sql.Fragment <Alloc> {
  base = sql.fragment("SELECT * FROM users")
  sql.sql_text(text: " WHERE name = '{name}'", f: base)
}

fn main() <Alloc> {
  _ = bad("alice")
}
"#;
    check_refused(named_bad_text, &["sql_text", "literal"]);

    // 4. First-class function value bypasses are refused at compile time
    let first_class_fragment = r#"
use std.sql

fn apply(f: fn(str) -> sql.Fragment <Alloc>, s: str) -> sql.Fragment <Alloc> {
  f(s)
}

fn main() <Alloc> {
  _ = apply(sql.fragment, "SELECT 1")
}
"#;
    check_refused(first_class_fragment, &["fragment", "compile time"]);

    let first_class_sql_text = r#"
use std.sql

fn apply(f: fn(sql.Fragment, str) -> sql.Fragment <Alloc>, base: sql.Fragment, s: str) -> sql.Fragment <Alloc> {
  f(base, s)
}

fn main() <Alloc> {
  _ = apply(sql.sql_text, sql.fragment("SELECT 1"), " WHERE 1=1")
}
"#;
    check_refused(first_class_sql_text, &["sql_text", "compile time"]);

    let first_class_where = r#"
use std.sql

struct User {
  age: Int
}

fn main() <Alloc> {
  f = sql.where
  _ = f
}
"#;
    check_refused(first_class_where, &["where", "compile time"]);

    let first_class_order_by = r#"
use std.sql

struct User {
  age: Int
}

fn main() <Alloc> {
  f = sql.order_by
  _ = f
}
"#;
    check_refused(first_class_order_by, &["order_by", "compile time"]);
}

fn null_comparisons_utf8_quoting_dml_rendering_and_edge_cases() {
    let source = r#"
use std.console (Console, print)
use std.sql

struct Note {
  id: Int
  label: str
  bio: Option[str]
}

fn main() <Console, Alloc> {
  notes: sql.Table[Note] = sql.table("notes")
  quoted_tbl: sql.Table[Note] = sql.table("tâble\"name")
  missing_bio: Option[str] = .none

  // 1. Right-hand, left-hand, and Option(.none) parameter NULL comparisons
  q_is_null = sql.from(notes) |> sql.where { n -> n.bio == .none }
  q_not_null = sql.from(notes) |> sql.where { n -> n.bio != .none }
  q_left_null = sql.from(notes) |> sql.where { n -> missing_bio == n.bio }
  q_left_not_null = sql.from(notes) |> sql.where { n -> missing_bio != n.bio }
  q_param_null = sql.from(notes) |> sql.where { n -> n.bio == missing_bio }

  print("rnull:{sql.render_query_sqlite(q_is_null).sql}")
  print("rnnull:{sql.render_query_sqlite(q_not_null).sql}")
  print("lnull:{sql.render_query_postgres(q_left_null).sql}")
  print("lnnull:{sql.render_query_postgres(q_left_not_null).sql}")
  rp_null = sql.render_query_postgres(q_param_null)
  print("pnull:{rp_null.params.size}:{rp_null.sql}")

  // 2. Non-ASCII UTF-8 string literal + identifier + `"` escaping
  q_utf8 = sql.from(quoted_tbl) |> sql.where { n -> n.label == "café" }
  print("utf8_s:{sql.render_query_sqlite(q_utf8).sql}")
  print("utf8_p:{sql.render_query_postgres(q_utf8).sql}")

  // 3. INSERT and DELETE rendering for SQLite and PostgreSQL
  ins_stmt = sql.Statement.insert(sql.InsertPlan(
    table: "tâble\"name",
    row: sql.encode_row(Note(id: 1, label: "café", bio: .none)),
  ))
  ins_s = sql.render_sqlite(ins_stmt)
  ins_p = sql.render_postgres(ins_stmt)
  print("ins_s:{ins_s.params.size}:{ins_s.sql}")
  print("ins_p:{ins_p.params.size}:{ins_p.sql}")

  q_del = sql.from(notes) |> sql.where { n -> n.bio == missing_bio }
  del_stmt = sql.Statement.delete(sql.DeletePlan(
    table: "notes",
    filters: q_del.filters,
  ))
  del_s = sql.render_sqlite(del_stmt)
  del_p = sql.render_postgres(del_stmt)
  print("del_s:{del_s.params.size}:{del_s.sql}")
  print("del_p:{del_p.params.size}:{del_p.sql}")

  // 4. Runtime checks in sql.memory: NULL matching, one() errors, limit(0), tx_id mismatch
  sql.memory {
    // one() on 0 rows -> not_found
    match sql.from(notes) |> sql.one() {
      .err(.not_found(_)) { print("one0:not_found") }
      _ { print("one0:unexpected") }
    }

    _ = sql.insert(notes, Note(id: 1, label: "café", bio: .none))
    _ = sql.insert(notes, Note(id: 2, label: "tea", bio: .some("green")))

    // one() on >1 rows -> multiple_rows
    match sql.from(notes) |> sql.one() {
      .err(.multiple_rows(_)) { print("one2:multiple_rows") }
      _ { print("one2:unexpected") }
    }

    // NULL param query matches in memory
    match sql.all(q_param_null) {
      .ok(rows) {
        if rows.size > 0 {
          print("null_mem:{rows.size}:{rows[0].id}")
        }
      }
      .err(e) { print("null_mem_err:{e}") }
    }

    // limit(0) returns 0 rows
    match sql.from(notes) |> sql.limit(0) |> sql.all() {
      .ok(rows) { print("lim0:{rows.size}") }
      .err(e) { print("lim0_err:{e}") }
    }

    // Forged tx_id is rejected and does NOT pop active transaction snapshot
    match sql.begin() {
      .ok(real_tx) {
        _ = sql.insert(notes, Note(id: 3, label: "temp", bio: .none))
        forged = sql.make_tx(999)
        match sql.commit(take forged) {
          .err(.transaction(_)) { print("forged:rejected") }
          _ { print("forged:unexpected") }
        }
        // Active transaction is still intact and rolls back id=3
        _ = sql.rollback(take real_tx)
      }
      .err(e) { print("begin_err:{e}") }
    }
    match sql.from(notes) |> sql.all() {
      .ok(rows) { print("after_rb:{rows.size}") }
      .err(e) { print("after_rb_err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        "rnull:SELECT * FROM \"notes\" WHERE \"bio\" IS NULL"
    );
    assert_eq!(
        lines[1],
        "rnnull:SELECT * FROM \"notes\" WHERE \"bio\" IS NOT NULL"
    );
    assert_eq!(
        lines[2],
        "lnull:SELECT * FROM \"notes\" WHERE \"bio\" IS NULL"
    );
    assert_eq!(
        lines[3],
        "lnnull:SELECT * FROM \"notes\" WHERE \"bio\" IS NOT NULL"
    );
    assert_eq!(
        lines[4],
        "pnull:0:SELECT * FROM \"notes\" WHERE \"bio\" IS NULL"
    );
    assert_eq!(
        lines[5],
        "utf8_s:SELECT * FROM \"tâble\"\"name\" WHERE \"label\" = 'café'"
    );
    assert_eq!(
        lines[6],
        "utf8_p:SELECT * FROM \"tâble\"\"name\" WHERE \"label\" = 'café'"
    );
    assert_eq!(
        lines[7],
        "ins_s:3:INSERT INTO \"tâble\"\"name\" (\"id\", \"label\", \"bio\") VALUES (?, ?, ?)"
    );
    assert_eq!(
        lines[8],
        "ins_p:3:INSERT INTO \"tâble\"\"name\" (\"id\", \"label\", \"bio\") VALUES ($1, $2, $3)"
    );
    assert_eq!(
        lines[9],
        "del_s:0:DELETE FROM \"notes\" WHERE \"bio\" IS NULL"
    );
    assert_eq!(
        lines[10],
        "del_p:0:DELETE FROM \"notes\" WHERE \"bio\" IS NULL"
    );
    assert_eq!(lines[11], "one0:not_found");
    assert_eq!(lines[12], "one2:multiple_rows");
    assert_eq!(lines[13], "null_mem:1:1");
    assert_eq!(lines[14], "lim0:0");
    assert_eq!(lines[15], "forged:rejected");
    assert_eq!(lines[16], "after_rb:2");
}
