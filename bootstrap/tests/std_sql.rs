//! `std.sql`: typed `|>` query builder with compile-time predicate/projection
//! lowering, linear `Tx` transactions, parameterized fragments, and swappable
//! `<Sql>` handlers (pure-Smith `<Fs>` engine with `sql.open` and scoped
//! `sql.memory`, plus SQLite `?` and PostgreSQL `$1` dialect rendering).

use smith::scalar;
use smith::target::Target;
use smith::{check, lower};

use crate::Test;
use crate::arguments::output_of;
use crate::cli::{folder, smith, stderr};
use crate::generate::{self, Gen};
use crate::targets;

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
    (
        "open_persists_across_sessions_commits_rolls_back_and_deletes_under_fs_memory",
        open_persists_across_sessions_commits_rolls_back_and_deletes_under_fs_memory,
    ),
    (
        "open_rejects_corrupted_and_truncated_database_files_cleanly",
        open_rejects_corrupted_and_truncated_database_files_cleanly,
    ),
    (
        "memory_isolates_private_fs_from_callers_outer_fs",
        memory_isolates_private_fs_from_callers_outer_fs,
    ),
    (
        "property_open_and_memory_match_reference_model_across_sessions",
        property_open_and_memory_match_reference_model_across_sessions,
    ),
    (
        "pipeline_fallback_and_unit_insert",
        pipeline_fallback_and_unit_insert,
    ),
    (
        "with_sql_open_propagates_result_and_surfaces_open_errors",
        with_sql_open_propagates_result_and_surfaces_open_errors,
    ),
    (
        "max_aggregate_runs_renders_and_refuses_invalid_projections",
        max_aggregate_runs_renders_and_refuses_invalid_projections,
    ),
    (
        "property_max_next_id_is_strictly_increasing_and_unique",
        property_max_next_id_is_strictly_increasing_and_unique,
    ),
    (
        "wal_appends_incrementally_without_rewriting_base_and_skips_rollbacks",
        wal_appends_incrementally_without_rewriting_base_and_skips_rollbacks,
    ),
    (
        "wal_crash_recovery_ignores_truncated_and_corrupted_tail_frames",
        wal_crash_recovery_ignores_truncated_and_corrupted_tail_frames,
    ),
    (
        "wal_checkpoint_explicit_and_automatic_compaction",
        wal_checkpoint_explicit_and_automatic_compaction,
    ),
    (
        "index_primary_unique_composite_rendering_and_compile_time_refusals",
        index_primary_unique_composite_rendering_and_compile_time_refusals,
    ),
    (
        "index_property_parity_with_full_scan_across_mutations_rollbacks_and_wal_checkpoint",
        index_property_parity_with_full_scan_across_mutations_rollbacks_and_wal_checkpoint,
    ),
    (
        "index_wal_and_checkpoint_persist_and_recover_indexes",
        index_wal_and_checkpoint_persist_and_recover_indexes,
    ),
    (
        "index_sublinear_scaling_beats_full_table_scan",
        index_sublinear_scaling_beats_full_table_scan,
    ),
    (
        "sql_update_upsert_returning_and_compile_time_refusals",
        sql_update_upsert_returning_and_compile_time_refusals,
    ),
    (
        "sql_update_upsert_dialect_rendering_sqlite_and_postgres",
        sql_update_upsert_dialect_rendering_sqlite_and_postgres,
    ),
    (
        "sql_update_upsert_btree_index_consistency_and_tx_rollback",
        sql_update_upsert_btree_index_consistency_and_tx_rollback,
    ),
    (
        "sql_update_upsert_wal_persistence_crash_recovery_and_checkpoint",
        sql_update_upsert_wal_persistence_crash_recovery_and_checkpoint,
    ),
    (
        "sql_untouched_table_delete_update_and_select_match_sqlite",
        sql_untouched_table_delete_update_and_select_match_sqlite,
    ),
    (
        "sql_offset_distinct_and_chained_multi_column_order_by",
        sql_offset_distinct_and_chained_multi_column_order_by,
    ),
    (
        "sql_where_in_list_like_coalesce_and_compile_time_refusals",
        sql_where_in_list_like_coalesce_and_compile_time_refusals,
    ),
    (
        "sql_typed_select_projection_and_dialect_rendering",
        sql_typed_select_projection_and_dialect_rendering,
    ),
    (
        "sql_scalar_aggregates_count_sum_min_and_null_empty_semantics",
        sql_scalar_aggregates_count_sum_min_and_null_empty_semantics,
    ),
    (
        "sql_group_by_having_select_group_and_dialect_rendering",
        sql_group_by_having_select_group_and_dialect_rendering,
    ),
    (
        "sql_aggregates_and_group_by_compile_time_refusals",
        sql_aggregates_and_group_by_compile_time_refusals,
    ),
    (
        "sql_join_inner_left_chained_and_query_clauses",
        sql_join_inner_left_chained_and_query_clauses,
    ),
    (
        "sql_join_dialect_rendering_sqlite_and_postgres",
        sql_join_dialect_rendering_sqlite_and_postgres,
    ),
    (
        "sql_join_btree_index_parity",
        sql_join_btree_index_parity,
    ),
    (
        "sql_join_compile_time_refusals",
        sql_join_compile_time_refusals,
    ),
    (
        "sql_ro_open_ro_memory_ro_and_read_only_queries_and_indexes",
        sql_ro_open_ro_memory_ro_and_read_only_queries_and_indexes,
    ),
    (
        "sql_ro_open_ro_refuses_missing_and_corrupted_files_cleanly",
        sql_ro_open_ro_refuses_missing_and_corrupted_files_cleanly,
    ),
    (
        "sql_ro_compile_time_refusal_of_writes_and_transactions",
        sql_ro_compile_time_refusal_of_writes_and_transactions,
    ),
    (
        "sql_memory_reentrant_region_call_inside_spawn_and_empty_tx_return",
        sql_memory_reentrant_region_call_inside_spawn_and_empty_tx_return,
    ),
    (
        "sql_wal_v2_frames_and_v1_backward_compatibility",
        sql_wal_v2_frames_and_v1_backward_compatibility,
    ),
    (
        "sql_continuous_wal_replication_checkpoint_and_cold_boot_restore",
        sql_continuous_wal_replication_checkpoint_and_cold_boot_restore,
    ),
    (
        "sql_point_in_time_recovery_by_sequence_and_timestamp",
        sql_point_in_time_recovery_by_sequence_and_timestamp,
    ),
    (
        "sql_backup_generation_id_conditional_put_and_s3_sink",
        sql_backup_generation_id_conditional_put_and_s3_sink,
    ),
    (
        "sql_replication_non_blocking_retry_queue_telemetry_and_retention_pruning",
        sql_replication_non_blocking_retry_queue_telemetry_and_retention_pruning,
    ),
    (
        "sql_restore_rejects_corrupted_snapshot_and_wal_checksums",
        sql_restore_rejects_corrupted_snapshot_and_wal_checksums,
    ),
    (
        "sql_pruning_preserves_pitr_anchor_wal_segments",
        sql_pruning_preserves_pitr_anchor_wal_segments,
    ),
    (
        "sql_retry_queue_fifo_ordering_and_stalled_status",
        sql_retry_queue_fifo_ordering_and_stalled_status,
    ),
    (
        "sql_restore_rejects_sequence_gaps_and_handles_timestamp_pitr_multi_gen",
        sql_restore_rejects_sequence_gaps_and_handles_timestamp_pitr_multi_gen,
    ),
    (
        "sql_s3_list_pagination_percent_encoding_and_sync_replicator",
        sql_s3_list_pagination_percent_encoding_and_sync_replicator,
    ),
    (
        "sql_query_fragment_under_handlers",
        sql_query_fragment_under_handlers,
    ),
    (
        "sql_where_top_level_constants_and_update_some_shorthand",
        sql_where_top_level_constants_and_update_some_shorthand,
    ),
    (
        "sql_update_error_reports_sane_position",
        sql_update_error_reports_sane_position,
    ),
    (
        "sql_first_returns_option_applies_limit_1_and_works_under_sql_ro",
        sql_first_returns_option_applies_limit_1_and_works_under_sql_ro,
    ),
    (
        "sql_update_case_when_coalesce_arith_and_col_refs",
        sql_update_case_when_coalesce_arith_and_col_refs,
    ),
    (
        "sql_real_f64_end_to_end_wal_rendering_and_option_columns",
        sql_real_f64_end_to_end_wal_rendering_and_option_columns,
    ),
    (
        "sql_query_fragment_ro_validation_and_handlers",
        sql_query_fragment_ro_validation_and_handlers,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "open_persists_across_sessions_on_real_disk",
        open_persists_across_sessions_on_real_disk,
    ),
    (
        "wal_append_crash_recovery_and_checkpoint_on_real_disk",
        wal_append_crash_recovery_and_checkpoint_on_real_disk,
    ),
    (
        "index_sublinear_scaling_multi_thousand_rows_native",
        index_sublinear_scaling_multi_thousand_rows_native,
    ),
    (
        "sql_memory_reentrant_region_call_native",
        sql_memory_reentrant_region_call_native,
    ),
    (
        "sql_where_top_level_constants_and_update_some_shorthand_native",
        sql_where_top_level_constants_and_update_some_shorthand_native,
    ),
    (
        "sql_first_and_update_exprs_native",
        sql_first_and_update_exprs_native,
    ),
    ("sql_real_f64_native", sql_real_f64_native),
    (
        "smith_test_runs_ten_plus_sql_memory_blocks",
        smith_test_runs_ten_plus_sql_memory_blocks,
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
  res = sql.SqlWrite(
    execute: fn(stmt) {
      r = sql.render_sqlite(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok(0)
    },
    query_write: fn(stmt) {
      r = sql.render_sqlite(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok([])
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
    body: {
      sql.SqlRo(
        query: fn(stmt) { sql.query_write(stmt) },
        body: body,
      )
    },
  )
  (res, last_sql, last_count)
}

fn render_with_postgres[T](body: fn() -> T <Sql>) -> (T, str, Nat) <Alloc> {
  mut last_sql = ""
  mut last_count: Nat = 0
  res = sql.SqlWrite(
    execute: fn(stmt) {
      r = sql.render_postgres(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok(0)
    },
    query_write: fn(stmt) {
      r = sql.render_postgres(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok([])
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
    body: {
      sql.SqlRo(
        query: fn(stmt) { sql.query_write(stmt) },
        body: body,
      )
    },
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
    |> sql.text(" AND name <> ")
    |> sql.param(evil)
    |> sql.text(") SELECT * FROM ranked WHERE rn <= ")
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

    // Interpolated string in text() is refused at compile time
    let interp_append = r#"
use std.sql

fn bad(name: str) -> sql.Fragment <Alloc> {
  sql.fragment("SELECT * FROM users")
    |> sql.text(" WHERE name = '{name}'")
}

fn main() <Alloc> {
  _ = bad("alice")
}
"#;
    check_refused(interp_append, &["text", "literal"]);

    // Internal fragment lowering helper is private and cannot be called from user code
    let private_helper = r#"
use std.sql

fn bad(raw: str) -> sql.Fragment <Alloc> {
  sql.make_fragment(raw)
}

fn main() <Alloc> {
  _ = bad("SELECT 1")
}
"#;
    check_refused(private_helper, &["make_fragment"]);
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
      try sql.insert(items, Item(id: 1, label: "kept"))
      .ok(())
    }
    _ = r1

    // Transaction that fails -> rolled back
    r2: Result[(), sql.Error] = sql.transaction {
      try sql.insert(items, Item(id: 2, label: "rolled_back"))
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
    // 1. Valid `sql.where`, `sql.order_by`, `sql.fragment`, and named-arg `sql.text` inside a trait `impl`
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
    sql.text(sql: " AND 1 = 1", f: base)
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

    // 3. Named-arg dynamic `sql.text(sql: ..., f: ...)` is refused at compile time
    let named_bad_text = r#"
use std.sql

fn bad(name: str) -> sql.Fragment <Alloc> {
  base = sql.fragment("SELECT * FROM users")
  sql.text(sql: " WHERE name = '{name}'", f: base)
}

fn main() <Alloc> {
  _ = bad("alice")
}
"#;
    check_refused(named_bad_text, &["text", "literal"]);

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
  _ = apply(sql.text, sql.fragment("SELECT 1"), " WHERE 1=1")
}
"#;
    check_refused(first_class_sql_text, &["text", "compile time"]);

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

fn open_persists_across_sessions_commits_rolls_back_and_deletes_under_fs_memory() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql

struct Item {
  id: Int
  score: Int
  label: str
  active: bool
  note: Option[str]
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  with fs_memory([])

  // Session 1: opening non-existent path initializes empty cleanly;
  // standalone inserts, committed transaction, and rolled-back transactions.
  s1 = sql.open("app.smdb") {
    match sql.from(items) |> sql.all() {
      .ok(rows) { print("s1_init:{rows.size}") }
      .err(e) { print("s1_init_err:{e}") }
    }

    _ = sql.insert(items, Item(id: 1, score: -42, label: "café", active: true, note: .some("ok")))
    _ = sql.insert(items, Item(id: 2, score: 0, label: "drop_me", active: false, note: .none))

    // Committed transaction persists
    tx_ok: Result[(), sql.Error] = sql.transaction {
      try sql.insert(items, Item(id: 3, score: 100, label: "tx_kept", active: true, note: .some("tx")))
      .ok(())
    }
    _ = tx_ok

    // Rolled-back transaction via .err(...) neither stays visible nor persists
    tx_err: Result[(), sql.Error] = sql.transaction {
      try sql.insert(items, Item(id: 4, score: 999, label: "tx_aborted", active: true, note: .none))
      .err(.query("abort"))
    }
    _ = tx_err

    // Explicit begin + rollback neither stays visible nor persists
    match sql.begin() {
      .ok(tx) {
        _ = sql.insert(items, Item(id: 5, score: 555, label: "explicit_rb", active: true, note: .none))
        _ = sql.rollback(take tx)
      }
      .err(e) { print("s1_begin_err:{e}") }
    }

    match sql.from(items) |> sql.all() {
      .ok(rows) { print("s1_end:{rows.size}") }
      .err(e) { print("s1_end_err:{e}") }
    }
  }
  match s1 {
    .ok(_) { print("s1:ok") }
    .err(e) { print("s1:err:{e}") }
  }

  // Session 2: reopen same path, verify persisted rows via where/order_by/limit/all/one,
  // then delete inactive rows.
  s2 = sql.open("app.smdb") {
    q = sql.from(items)
      |> sql.where { i -> i.active }
      |> sql.order_by(.desc) { i -> i.score }
      |> sql.limit(10)
    match sql.all(q) {
      .ok(rows) {
        print("s2_active:{rows.size}")
        loop idx in 0..rows.size {
          print("s2_row:{rows[idx].id}:{rows[idx].score}:{rows[idx].label}")
        }
      }
      .err(e) { print("s2_all_err:{e}") }
    }

    q_one = sql.from(items) |> sql.where { i -> i.note == .none }
    match sql.one(q_one) {
      .ok(row) { print("s2_one:{row.id}:{row.label}") }
      .err(e) { print("s2_one_err:{e}") }
    }

    q_del = sql.from(items) |> sql.where { i -> not i.active }
    match sql.delete(q_del) {
      .ok(n) { print("s2_del:{n}") }
      .err(e) { print("s2_del_err:{e}") }
    }
  }
  match s2 {
    .ok(_) { print("s2:ok") }
    .err(e) { print("s2:err:{e}") }
  }

  // Session 3: reopen and verify delete persisted across sessions.
  s3 = sql.open("app.smdb") {
    q_all = sql.from(items) |> sql.order_by(.asc) { i -> i.id }
    match sql.all(q_all) {
      .ok(rows) {
        print("s3_count:{rows.size}")
        loop idx in 0..rows.size {
          print("s3_row:{rows[idx].id}:{rows[idx].score}:{rows[idx].label}")
        }
      }
      .err(e) { print("s3_err:{e}") }
    }
  }
  match s3 {
    .ok(_) { print("s3:ok") }
    .err(e) { print("s3:err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "s1_init:0");
    assert_eq!(lines[1], "s1_end:3");
    assert_eq!(lines[2], "s1:ok");
    assert_eq!(lines[3], "s2_active:2");
    assert_eq!(lines[4], "s2_row:3:100:tx_kept");
    assert_eq!(lines[5], "s2_row:1:-42:café");
    assert_eq!(lines[6], "s2_one:2:drop_me");
    assert_eq!(lines[7], "s2_del:1");
    assert_eq!(lines[8], "s2:ok");
    assert_eq!(lines[9], "s3_count:2");
    assert_eq!(lines[10], "s3_row:1:-42:café");
    assert_eq!(lines[11], "s3_row:3:100:tx_kept");
    assert_eq!(lines[12], "s3:ok");
}

fn open_rejects_corrupted_and_truncated_database_files_cleanly() {
    let source = r#"
use std.bits (bit_xor)
use std.console (Console, print)
use std.fs (MemoryFile, memory as fs_memory, read_all, write_all)
use std.list (push)
use std.sql

struct Row {
  id: Int
  name: str
}

fn check_err(label: str, res: Result[Nat, sql.Error]) <Console, Alloc> {
  match res {
    .ok(_) { print("{label}:unexpected_ok") }
    .err(.storage(_)) { print("{label}:storage_err") }
    .err(_) { print("{label}:other_err") }
  }
}

fn main() <Console, Alloc> {
  rows: sql.Table[Row] = sql.table("rows")

  with fs_memory([
    MemoryFile(path: "empty.smdb", bytes: []),
    MemoryFile(path: "short.smdb", bytes: [83, 77]),
    MemoryFile(path: "bad_magic.smdb", bytes: [78, 79, 80, 69, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    MemoryFile(path: "bad_ver.smdb", bytes: [83, 77, 68, 66, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
  ])

  check_err("empty", sql.open("empty.smdb") { 0 })
  check_err("short", sql.open("short.smdb") { 0 })
  check_err("bad_magic", sql.open("bad_magic.smdb") { 0 })
  check_err("bad_ver", sql.open("bad_ver.smdb") { 0 })

  // Create a valid DB file, then derive truncated, bit-flipped, and trailing-byte variants
  _ = sql.open("good.smdb") {
    _ = sql.insert(rows, Row(id: 1, name: "hello"))
  }

  match read_all("good.smdb") {
    .ok(valid) {
      // Truncated mid-payload
      mut trunc: List[Byte] = []
      if valid.size > 5 {
        loop i in 0..(valid.size - 5) {
          push(mut trunc, valid[i])
        }
      }
      _ = write_all("trunc.smdb", trunc)

      // Single bit flipped in payload -> checksum mismatch
      mut flipped: List[Byte] = []
      loop i in 0..valid.size {
        if i == 12 {
          push(mut flipped, bit_xor(valid[i], 1))
        } else {
          push(mut flipped, valid[i])
        }
      }
      _ = write_all("flipped.smdb", flipped)

      // Trailing extra byte
      mut extra: List[Byte] = []
      loop i in 0..valid.size {
        push(mut extra, valid[i])
      }
      push(mut extra, 0)
      _ = write_all("extra.smdb", extra)
    }
    .err(_) { print("read_good:err") }
  }

  check_err("trunc", sql.open("trunc.smdb") { 0 })
  check_err("flipped", sql.open("flipped.smdb") { 0 })
  check_err("extra", sql.open("extra.smdb") { 0 })
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        "empty:storage_err\nshort:storage_err\nbad_magic:storage_err\nbad_ver:storage_err\ntrunc:storage_err\nflipped:storage_err\nextra:storage_err\n"
    );
}

fn memory_isolates_private_fs_from_callers_outer_fs() {
    let source = r#"
use std.console (Console, print)
use std.fs (MemoryFile, memory as fs_memory, read_all, write_all)
use std.sql

struct Note {
  id: Int
  text: str
}

fn main() <Console, Alloc> {
  notes: sql.Table[Note] = sql.table("notes")

  // Install an outer Fs with a known file
  with fs_memory([MemoryFile(path: "outer.txt", bytes: [79, 75])])

  sql.memory {
    _ = sql.insert(notes, Note(id: 1, text: "in_sql"))

    // Calling fs.read_all inside sql.memory MUST hit the outer Fs!
    match read_all("outer.txt") {
      .ok(bs) {
        if bs.size == 2 {
          print("outer_read:{bs.size}:{bs[0]}:{bs[1]}")
        } else {
          print("outer_read_bad_size:{bs.size}")
        }
      }
      .err(e) { print("outer_read_err:{e}") }
    }

    // Calling fs.write_all inside sql.memory MUST write to the outer Fs!
    match write_all("from_inside.txt", [65, 66, 67]) {
      .ok(_) { print("outer_write:ok") }
      .err(e) { print("outer_write_err:{e}") }
    }

    // sql.memory's private DB file must NOT leak into the outer Fs!
    match read_all("__sql_memory__") {
      .err(.missing(_)) { print("private_hidden:ok") }
      _ { print("private_hidden:leaked") }
    }

    // And SQL itself still works inside sql.memory
    match sql.from(notes) |> sql.one() {
      .ok(n) { print("sql_row:{n.id}:{n.text}") }
      .err(e) { print("sql_err:{e}") }
    }
  }

  // Verify the file written inside sql.memory persisted in the outer Fs
  match read_all("from_inside.txt") {
    .ok(bs) {
      if bs.size == 3 {
        print("after_read:{bs.size}:{bs[0]}:{bs[1]}:{bs[2]}")
      } else {
        print("after_read_bad_size:{bs.size}")
      }
    }
    .err(e) { print("after_read_err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        "outer_read:2:79:75\nouter_write:ok\nprivate_hidden:ok\nsql_row:1:in_sql\nafter_read:3:65:66:67\n"
    );
}

#[derive(Clone, Debug)]
struct PropRow {
    id: i64,
    score: i64,
    name: String,
    active: bool,
    tag: Option<String>,
}

#[derive(Clone, Debug)]
enum PropOp {
    Insert(PropRow),
    DeleteBelow(i64),
    CommitTxInsert(PropRow),
    RollbackTxErr(PropRow),
    RollbackTxExplicit(PropRow),
}

fn gen_prop_row(g: &mut Gen, id: i64) -> PropRow {
    let names = ["ada", "bob", "café", "dan", "eve"];
    let score = (g.below(41) as i64) - 20;
    let name = names[g.below(names.len())].to_string();
    let active = g.one_in(2);
    let tag = if g.one_in(2) {
        Some(g.pick(&["a", "b", "c"]).to_string())
    } else {
        None
    };
    PropRow {
        id,
        score,
        name,
        active,
        tag,
    }
}

fn format_smith_row(r: &PropRow) -> String {
    let tag = match &r.tag {
        Some(s) => format!(".some({s:?})"),
        None => ".none".to_string(),
    };
    format!(
        "Rec(id: {}, score: {}, name: {:?}, active: {}, tag: {})",
        r.id, r.score, r.name, r.active, tag
    )
}

fn property_open_and_memory_match_reference_model_across_sessions() {
    generate::check(
        1421,
        2,
        |g| {
            let mut next_id: i64 = 1;
            let mut sessions: Vec<Vec<PropOp>> = Vec::new();
            for _ in 0..3 {
                let n = 2 + g.below(2);
                let mut ops = Vec::with_capacity(n);
                for _ in 0..n {
                    let kind = g.below(5);
                    let op = match kind {
                        0 => {
                            let r = gen_prop_row(g, next_id);
                            next_id += 1;
                            PropOp::Insert(r)
                        }
                        1 => {
                            let thresh = (g.below(31) as i64) - 15;
                            PropOp::DeleteBelow(thresh)
                        }
                        2 => {
                            let r = gen_prop_row(g, next_id);
                            next_id += 1;
                            PropOp::CommitTxInsert(r)
                        }
                        3 => {
                            let r = gen_prop_row(g, next_id);
                            next_id += 1;
                            PropOp::RollbackTxErr(r)
                        }
                        _ => {
                            let r = gen_prop_row(g, next_id);
                            next_id += 1;
                            PropOp::RollbackTxExplicit(r)
                        }
                    };
                    ops.push(op);
                }
                sessions.push(ops);
            }
            sessions
        },
        |sessions| {
            let mut model: Vec<PropRow> = Vec::new();
            let mut expected_snapshots: Vec<Vec<PropRow>> = Vec::new();
            let mut open_sessions_code = String::new();
            let mut mem_body_code = String::new();

            for (s_idx, ops) in sessions.iter().enumerate() {
                let mut session_ops = String::new();
                for (o_idx, op) in ops.iter().enumerate() {
                    match op {
                        PropOp::Insert(r) => {
                            model.push(r.clone());
                            session_ops.push_str(&format!(
                                "      _ = sql.insert(recs, {})\n",
                                format_smith_row(r)
                            ));
                        }
                        PropOp::DeleteBelow(thresh) => {
                            model.retain(|r| !(r.score < *thresh));
                            session_ops.push_str(&format!(
                                "      th_{s_idx}_{o_idx}: Int = {thresh}\n      _ = sql.from(recs) |> sql.where {{ r -> r.score < th_{s_idx}_{o_idx} }} |> sql.delete()\n"
                            ));
                        }
                        PropOp::CommitTxInsert(r) => {
                            model.push(r.clone());
                            session_ops.push_str(&format!(
                                "      tx_c_{s_idx}_{o_idx}: Result[(), sql.Error] = sql.transaction {{\n        try sql.insert(recs, {})\n        .ok(())\n      }}\n      _ = tx_c_{s_idx}_{o_idx}\n",
                                format_smith_row(r)
                            ));
                        }
                        PropOp::RollbackTxErr(r) => {
                            session_ops.push_str(&format!(
                                "      tx_r_{s_idx}_{o_idx}: Result[(), sql.Error] = sql.transaction {{\n        try sql.insert(recs, {})\n        .err(.query(\"rb\"))\n      }}\n      _ = tx_r_{s_idx}_{o_idx}\n",
                                format_smith_row(r)
                            ));
                        }
                        PropOp::RollbackTxExplicit(r) => {
                            session_ops.push_str(&format!(
                                "      match sql.begin() {{\n        .ok(tx) {{\n          _ = sql.insert(recs, {})\n          _ = sql.rollback(take tx)\n        }}\n        .err(_) {{}}\n      }}\n",
                                format_smith_row(r)
                            ));
                        }
                    }
                }

                let mut snap = model.clone();
                snap.sort_by_key(|r| r.id);
                expected_snapshots.push(snap);

                open_sessions_code.push_str(&format!(
                    "  _ = sql.open(\"prop.smdb\") {{\n{session_ops}    dump(\"OPEN:{s_idx}\", recs)\n  }}\n"
                ));
                mem_body_code.push_str(&format!(
                    "{session_ops}    dump(\"MEM:{s_idx}\", recs)\n"
                ));
            }

            // Final reopen-only check for sql.open to prove close-and-reopen preserves final state
            open_sessions_code.push_str(
                "  _ = sql.open(\"prop.smdb\") {\n    dump(\"REOPEN\", recs)\n  }\n",
            );

            let source = format!(
                r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.sql (Sql)

struct Rec {{
  id: Int
  score: Int
  name: str
  active: bool
  tag: Option[str]
}}

fn dump(prefix: str, recs: sql.Table[Rec]) <Sql, Console, Alloc> {{
  q = sql.from(recs) |> sql.order_by(.asc) {{ r -> r.id }}
  match sql.all(q) {{
    .ok(rows) {{
      print("{{prefix}}:{{rows.size}}")
      loop i in 0..rows.size {{
        t = match rows[i].tag {{
          .some(s) {{ s }}
          .none {{ "-" }}
        }}
        print("{{prefix}}:{{rows[i].id}}:{{rows[i].score}}:{{rows[i].name}}:{{rows[i].active}}:{{t}}")
      }}
    }}
    .err(e) {{ print("{{prefix}}:ERR:{{e}}") }}
  }}
}}

fn main() <Console, Alloc> {{
  recs: sql.Table[Rec] = sql.table("recs")
  with fs_memory([])
{open_sessions_code}
  sql.memory {{
{mem_body_code}  }}
}}
"#
            );

            let out = run_eval(&source);
            let lines: Vec<&str> = out.lines().collect();
            let mut cursor = 0;

            let mut check_dump = |prefix: &str, expected: &[PropRow]| {
                assert_eq!(lines[cursor], format!("{prefix}:{}", expected.len()));
                cursor += 1;
                for r in expected {
                    let tag = r.tag.as_deref().unwrap_or("-");
                    assert_eq!(
                        lines[cursor],
                        format!("{prefix}:{}:{}:{}:{}:{}", r.id, r.score, r.name, r.active, tag)
                    );
                    cursor += 1;
                }
            };

            for (s_idx, snap) in expected_snapshots.iter().enumerate() {
                check_dump(&format!("OPEN:{s_idx}"), snap);
            }
            check_dump("REOPEN", expected_snapshots.last().unwrap());
            for (s_idx, snap) in expected_snapshots.iter().enumerate() {
                check_dump(&format!("MEM:{s_idx}"), snap);
            }
            assert_eq!(cursor, lines.len());
        },
    );
}

fn builds_files(target: Target) -> bool {
    let source = r#"
use std.fs (Fs, read_all)
fn main() <Alloc, Fs> {
  match read_all("a") {
    .ok(_) {}
    .err(_) {}
  }
}
"#;
    let lowered = lower(source.as_bytes()).unwrap();
    std::panic::catch_unwind(|| target.emit(&lowered)).is_ok()
}

fn open_persists_across_sessions_on_real_disk() {
    let dir = crate::scratch::path("sql");
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("persist.smdb");
    let _ = std::fs::remove_file(&db_path);
    let db_path_str = db_path.to_string_lossy().replace('\\', "/");

    let source = format!(
        r#"
use std.console (Console, print)
use std.fs (Fs)
use std.sql

struct User {{
  id: Int
  name: str
  age: Int
}}

fn main() <Console, Alloc, Fs> {{
  users: sql.Table[User] = sql.table("users")
  path = "{db_path_str}"

  // Session 1: write standalone row + committed tx + rolled-back tx
  _ = sql.open(path) {{
    _ = sql.insert(users, User(id: 1, name: "Ada", age: 30))
    tx1: Result[(), sql.Error] = sql.transaction {{
      try sql.insert(users, User(id: 2, name: "Bob", age: 25))
      .ok(())
    }}
    _ = tx1
    tx2: Result[(), sql.Error] = sql.transaction {{
      try sql.insert(users, User(id: 3, name: "Ghost", age: 99))
      .err(.query("rollback"))
    }}
    _ = tx2
  }}

  // Session 2: reopen from disk, query, and delete id == 2
  _ = sql.open(path) {{
    q = sql.from(users) |> sql.order_by(.asc) {{ u -> u.id }}
    match sql.all(q) {{
      .ok(rows) {{
        print("s2:{{rows.size}}")
        loop i in 0..rows.size {{
          print("s2_row:{{rows[i].id}}:{{rows[i].name}}:{{rows[i].age}}")
        }}
      }}
      .err(e) {{ print("s2_err:{{e}}") }}
    }}
    _ = sql.from(users) |> sql.where {{ u -> u.id == 2 }} |> sql.delete()
  }}

  // Session 3: reopen from disk and verify only Ada remains
  _ = sql.open(path) {{
    match sql.from(users) |> sql.one() {{
      .ok(u) {{ print("s3_one:{{u.id}}:{{u.name}}:{{u.age}}") }}
      .err(e) {{ print("s3_err:{{e}}") }}
    }}
  }}
}}
"#
    );

    let runnable: Vec<Target> = targets::runnable()
        .into_iter()
        .filter(|t| builds_files(*t))
        .collect();
    for target in runnable {
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{db_path_str}.wal"));
        let _ = std::fs::remove_file(format!("{db_path_str}.ckpt"));
        let bytes = targets::build(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("{e:?} for {source}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            stdout,
            "s2:2\ns2_row:1:Ada:30\ns2_row:2:Bob:25\ns3_one:1:Ada:30\n"
        );
        let disk_bytes = std::fs::read(&db_path).expect("database file should exist on disk");
        assert!(
            disk_bytes.starts_with(b"SMDB"),
            "database file on disk should have SMDB header"
        );
    }
}

/// `sql.from(t) |> ... |> sql.all() ?? []`, `sql.from(t) |> ... |> sql.one() ?? return ...`,
/// `try sql.insert(t, row)` without `_ =`, and `sql.insert(t, row) ?? return ...`
/// all compile and run cleanly.
fn pipeline_fallback_and_unit_insert() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct Note {
  id: Int
  title: str
}

fn list_notes(t: sql.Table[Note]) -> List[Note] <Sql, Alloc> {
  sql.from(t)
    |> sql.order_by(.asc) { n -> n.id }
    |> sql.all() ?? []
}

fn get_note(t: sql.Table[Note], id: Int) -> Result[Note, str] <Sql, Alloc> {
  note = sql.from(t)
    |> sql.where { n -> n.id == id }
    |> sql.one() ?? return .err("missing:{id}")
  .ok(note)
}

fn add_note_fallback(t: sql.Table[Note], note: Note) -> Result[Note, str] <Sql, Alloc> {
  sql.insert(t, note) ?? return .err("insert_failed")
  .ok(note)
}

fn add_two_tx(t: sql.Table[Note], a: Note, b: Note) -> Result[(), sql.Error] <Sql, Alloc> {
  sql.transaction {
    try sql.insert(t, a)
    try sql.insert(t, b)
    .ok(())
  }
}

fn main() <Console, Alloc> {
  notes: sql.Table[Note] = sql.table("notes")
  sql.memory {
    empty = list_notes(notes)
    print("empty:{empty.size}")

    res1 = add_two_tx(notes, Note(id: 2, title: "second"), Note(id: 1, title: "first"))
    match res1 {
      .ok(_) { print("tx:ok") }
      .err(_) { print("tx:err") }
    }

    res2 = add_note_fallback(notes, Note(id: 3, title: "third"))
    match res2 {
      .ok(n) { print("add:{n.id}:{n.title}") }
      .err(e) { print("add_err:{e}") }
    }

    all = list_notes(notes)
    print("count:{all.size}")
    loop n in all {
      print("row:{n.id}:{n.title}")
    }

    match get_note(notes, 2) {
      .ok(n) { print("found:{n.title}") }
      .err(e) { print("not_found:{e}") }
    }

    match get_note(notes, 99) {
      .ok(n) { print("found:{n.title}") }
      .err(e) { print("not_found:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        "empty:0\ntx:ok\nadd:3:third\ncount:3\nrow:1:first\nrow:2:second\nrow:3:third\nfound:second\nnot_found:missing:99\n"
    );
}

fn with_sql_open_propagates_result_and_surfaces_open_errors() {
    let source = r#"
use std.console (Console, print)
use std.fs (Fs, memory as fs_memory, write_all)
use std.sql

struct Note {
  id: Int
  title: str
}

fn seed(path: str) -> Result[(), sql.Error] <Fs, Alloc> {
  with sql.open(path)
  notes: sql.Table[Note] = sql.table("notes")
  _ = sql.insert(notes, Note(id: 1, title: "hello"))
}

fn count_notes(path: str) -> Result[Nat, sql.Error] <Fs, Alloc> {
  with sql.open(path)
  notes: sql.Table[Note] = sql.table("notes")
  match sql.from(notes) |> sql.all() {
    .ok(rows) { rows.size }
    .err(_) { 0 }
  }
}

fn main() <Console, Alloc> {
  with fs_memory([])
  match seed("ok.smdb") {
    .ok(_) { print("seed:ok") }
    .err(e) { print("seed:err:{e}") }
  }
  match count_notes("ok.smdb") {
    .ok(n) { print("count:{n}") }
    .err(e) { print("count:err:{e}") }
  }

  _ = write_all("bad.smdb", [1, 2, 3])
  match seed("bad.smdb") {
    .ok(_) { print("bad:ok") }
    .err(.storage(_)) { print("bad:storage_err") }
    .err(e) { print("bad:other_err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(out, "seed:ok\ncount:1\nbad:storage_err\n");
}

fn max_aggregate_runs_renders_and_refuses_invalid_projections() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.sql (Sql)

struct Entry {
  id: Int
  group: str
  label: str
}

fn max_id_in_group(entries: sql.Table[Entry], group: str) -> Result[Option[Int], sql.Error] <Sql, Alloc> {
  sql.from(entries)
    |> sql.where { e -> e.group == group }
    |> sql.max { e -> e.id }
}

fn render_with_sqlite[T](body: fn() -> T <Sql>) -> (T, str, Nat) <Alloc> {
  mut last_sql = ""
  mut last_count: Nat = 0
  res = sql.SqlWrite(
    execute: fn(stmt) {
      r = sql.render_sqlite(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok(0)
    },
    query_write: fn(stmt) {
      r = sql.render_sqlite(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok([])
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
    body: {
      sql.SqlRo(
        query: fn(stmt) { sql.query_write(stmt) },
        body: body,
      )
    },
  )
  (res, last_sql, last_count)
}

fn render_with_postgres[T](body: fn() -> T <Sql>) -> (T, str, Nat) <Alloc> {
  mut last_sql = ""
  mut last_count: Nat = 0
  res = sql.SqlWrite(
    execute: fn(stmt) {
      r = sql.render_postgres(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok(0)
    },
    query_write: fn(stmt) {
      r = sql.render_postgres(stmt)
      last_sql = r.sql
      last_count = r.params.size
      .ok([])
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
    body: {
      sql.SqlRo(
        query: fn(stmt) { sql.query_write(stmt) },
        body: body,
      )
    },
  )
  (res, last_sql, last_count)
}

fn show_opt_int(tag: str, res: Result[Option[Int], sql.Error]) <Console, Alloc> {
  match res {
    .ok(.none) { print("{tag}:none") }
    .ok(.some(v)) { print("{tag}:some:{v}") }
    .err(e) { print("{tag}:err:{e}") }
  }
}

fn show_opt_str(tag: str, res: Result[Option[str], sql.Error]) <Console, Alloc> {
  match res {
    .ok(.none) { print("{tag}:none") }
    .ok(.some(v)) { print("{tag}:some:{v}") }
    .err(e) { print("{tag}:err:{e}") }
  }
}

fn main() <Console, Alloc> {
  entries: sql.Table[Entry] = sql.table("entries")

  // 1. In-memory engine: empty, negative, positive, filtered, string
  sql.memory {
    show_opt_int("empty", sql.from(entries) |> sql.max { e -> e.id })

    _ = sql.insert(entries, Entry(id: -100, group: "neg", label: "beta"))
    _ = sql.insert(entries, Entry(id: -5, group: "neg", label: "alpha"))
    _ = sql.insert(entries, Entry(id: -50, group: "neg", label: "gamma"))
    show_opt_int("neg", sql.from(entries) |> sql.max { e -> e.id })

    _ = sql.insert(entries, Entry(id: 7, group: "pos", label: "delta"))
    _ = sql.insert(entries, Entry(id: 42, group: "pos", label: "zeta"))
    _ = sql.insert(entries, Entry(id: 19, group: "pos", label: "eta"))
    show_opt_int("all_pos", sql.from(entries) |> sql.max { e -> e.id })
    show_opt_int("only_neg", max_id_in_group(entries, "neg"))
    show_opt_int("only_pos", max_id_in_group(entries, "pos"))
    show_opt_int("no_match", max_id_in_group(entries, "missing"))
    show_opt_str("max_label", sql.from(entries) |> sql.max { e -> e.label })
  }

  // 2. Persistent sql.open engine across sessions
  with fs_memory([])
  _ = sql.open("max.smdb") {
    _ = sql.insert(entries, Entry(id: 3, group: "a", label: "x"))
    _ = sql.insert(entries, Entry(id: 11, group: "a", label: "y"))
  }
  _ = sql.open("max.smdb") {
    show_opt_int("persisted", sql.from(entries) |> sql.max { e -> e.id })
  }

  // 3. SQLite and PostgreSQL dialect rendering
  (_, s_all, sn_all) = render_with_sqlite { sql.from(entries) |> sql.max { e -> e.id } }
  (_, p_all, pn_all) = render_with_postgres { sql.from(entries) |> sql.max { e -> e.id } }
  print("sqlite_all:{sn_all}:{s_all}")
  print("pg_all:{pn_all}:{p_all}")

  (_, s_flt, sn_flt) = render_with_sqlite { max_id_in_group(entries, "pos") }
  (_, p_flt, pn_flt) = render_with_postgres { max_id_in_group(entries, "pos") }
  print("sqlite_flt:{sn_flt}:{s_flt}")
  print("pg_flt:{pn_flt}:{p_flt}")
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "empty:none");
    assert_eq!(lines[1], "neg:some:-5");
    assert_eq!(lines[2], "all_pos:some:42");
    assert_eq!(lines[3], "only_neg:some:-5");
    assert_eq!(lines[4], "only_pos:some:42");
    assert_eq!(lines[5], "no_match:none");
    assert_eq!(lines[6], "max_label:some:zeta");
    assert_eq!(lines[7], "persisted:some:11");
    assert_eq!(lines[8], "sqlite_all:0:SELECT MAX(\"id\") FROM \"entries\"");
    assert_eq!(lines[9], "pg_all:0:SELECT MAX(\"id\") FROM \"entries\"");
    assert_eq!(
        lines[10],
        "sqlite_flt:1:SELECT MAX(\"id\") FROM \"entries\" WHERE \"group\" = ?"
    );
    assert_eq!(
        lines[11],
        "pg_flt:1:SELECT MAX(\"id\") FROM \"entries\" WHERE \"group\" = $1"
    );

    // Compile-time refusal of unsupported expression in sql.max
    let bad_call = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
}

fn helper(x: Int) -> Int { x }

fn bad(users: sql.Table[User]) -> Result[Option[Int], sql.Error] <Sql, Alloc> {
  sql.from(users)
    |> sql.max { u -> helper(u.id) }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = bad(t) }
}
"#;
    check_refused(bad_call, &["sql.max"]);

    // Compile-time refusal of unknown column in sql.max
    let bad_field = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
}

fn bad(users: sql.Table[User]) -> Result[Option[Int], sql.Error] <Sql, Alloc> {
  sql.from(users)
    |> sql.max { u -> u.missing }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = bad(t) }
}
"#;
    check_refused(bad_field, &["missing"]);
}

fn property_max_next_id_is_strictly_increasing_and_unique() {
    generate::check(
        1690,
        1,
        |g| (0..3).map(|_| 1 + g.below(4)).collect::<Vec<usize>>(),
        |counts| {
            let mut body = String::new();
            for (idx, &k) in counts.iter().enumerate() {
                body.push_str(&format!(
                    r#"
  t_{idx}: sql.Table[Item] = sql.table("items_{idx}")
  loop step in 0..{k} {{
    highest = sql.from(t_{idx}) |> sql.max {{ x -> x.id }} ?? .none
    next_id: Int = match highest {{
      .some(id) {{ if id < max_value() {{ id + 1 }} else {{ id }} }}
      .none {{ 1 }}
    }}
    _ = sql.insert(t_{idx}, Item(id: next_id, seq: step))
    print("ID:{idx}:{{next_id}}")
  }}
"#
                ));
            }

            let source = format!(
                r#"
use std.console (Console, print)
use std.int (max_value)
use std.sql

struct Item {{
  id: Int
  seq: Nat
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
            for (idx, &k) in counts.iter().enumerate() {
                let mut prev: i64 = 0;
                for step in 0..k {
                    let line = lines[cursor];
                    cursor += 1;
                    let prefix = format!("ID:{idx}:");
                    let id: i64 = line
                        .strip_prefix(&prefix)
                        .unwrap_or_else(|| panic!("expected prefix {prefix}, got {line}"))
                        .parse()
                        .unwrap();
                    assert!(
                        id > prev,
                        "case {idx} step {step}: expected strictly increasing id > {prev}, got {id}"
                    );
                    prev = id;
                }
            }
            assert_eq!(cursor, lines.len());
        },
    );
}

fn wal_appends_incrementally_without_rewriting_base_and_skips_rollbacks() {
    let source = r#"
use std.console (Console, print)
use std.fs (Fs, memory as fs_memory, read_all)
use std.sql

struct Entry {
  id: Int
  label: str
}

fn file_size(path: str) -> Nat <Fs, Alloc> {
  match read_all(path) {
    .ok(bs) { bs.size }
    .err(_) { 0 }
  }
}

fn main() <Console, Alloc> {
  entries: sql.Table[Entry] = sql.table("entries")
  with fs_memory([])

  _ = sql.open("wal.smdb") {
    // Commit 1 initializes 16-byte empty base and writes WAL header + frame 1
    _ = sql.insert(entries, Entry(id: 1, label: "item_1"))
    b1 = file_size("wal.smdb")
    w1 = file_size("wal.smdb.wal")

    // Commits 2..5 append O(1) WAL frames without rewriting base
    _ = sql.insert(entries, Entry(id: 2, label: "item_2"))
    b2 = file_size("wal.smdb")
    w2 = file_size("wal.smdb.wal")

    _ = sql.insert(entries, Entry(id: 3, label: "item_3"))
    b3 = file_size("wal.smdb")
    w3 = file_size("wal.smdb.wal")

    _ = sql.insert(entries, Entry(id: 4, label: "item_4"))
    b4 = file_size("wal.smdb")
    w4 = file_size("wal.smdb.wal")

    // Rolled-back transactions must NOT append any bytes to WAL
    tx_rb1: Result[(), sql.Error] = sql.transaction {
      try sql.insert(entries, Entry(id: 99, label: "ghost1"))
      .err(.query("abort"))
    }
    _ = tx_rb1
    w_after_rb1 = file_size("wal.smdb.wal")

    match sql.begin() {
      .ok(tx) {
        _ = sql.insert(entries, Entry(id: 98, label: "ghost2"))
        _ = sql.rollback(take tx)
      }
      .err(_) {}
    }
    w_after_rb2 = file_size("wal.smdb.wal")

    // Multi-op committed transaction appends atomically and still leaves base untouched
    tx_ok: Result[(), sql.Error] = sql.transaction {
      try sql.insert(entries, Entry(id: 5, label: "item_5"))
      del_res = sql.from(entries) |> sql.where { e -> e.id == 2 } |> sql.delete()
      _ = try del_res
      .ok(())
    }
    _ = tx_ok
    b_end = file_size("wal.smdb")
    w_end = file_size("wal.smdb.wal")

    d2 = if w2 >= w1 { w2 - w1 } else { 0 }
    d3 = if w3 >= w2 { w3 - w2 } else { 0 }
    d4 = if w4 >= w3 { w4 - w3 } else { 0 }

    print("base:{b1}:{b2}:{b3}:{b4}:{b_end}")
    print("deltas:{d2 == d3}:{d3 == d4}:{d2 > 0}")
    print("rb_clean:{w_after_rb1 == w4}:{w_after_rb2 == w4}")
    print("tx_grew:{w_end > w4}")
  }

  // Verify WAL header magic "SMWL" before reopen
  match read_all("wal.smdb.wal") {
    .ok(bs) {
      ok_magic = bs.size >= 4 and bs[0] == 83 and bs[1] == 77 and bs[2] == 87 and bs[3] == 76
      print("wal_magic:{ok_magic}")
    }
    .err(_) { print("wal_magic:false") }
  }

  // Reopen and verify all committed inserts + delete recovered and rollbacks absent
  _ = sql.open("wal.smdb") {
    q = sql.from(entries) |> sql.order_by(.asc) { e -> e.id }
    match sql.all(q) {
      .ok(rows) {
        print("recovered:{rows.size}")
        loop i in 0..rows.size {
          print("row:{rows[i].id}:{rows[i].label}")
        }
      }
      .err(e) { print("err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "base:16:16:16:16:16");
    assert_eq!(lines[1], "deltas:true:true:true");
    assert_eq!(lines[2], "rb_clean:true:true");
    assert_eq!(lines[3], "tx_grew:true");
    assert_eq!(lines[4], "wal_magic:true");
    assert_eq!(lines[5], "recovered:4");
    assert_eq!(lines[6], "row:1:item_1");
    assert_eq!(lines[7], "row:3:item_3");
    assert_eq!(lines[8], "row:4:item_4");
    assert_eq!(lines[9], "row:5:item_5");
}

fn wal_crash_recovery_ignores_truncated_and_corrupted_tail_frames() {
    let source = r#"
use std.bits (bit_xor)
use std.console (Console, print)
use std.fs (Fs, memory as fs_memory, read_all, write_all)
use std.list (push)
use std.sql

struct Item {
  id: Int
  name: str
}

fn dump_ids(tag: str, path: str, items: sql.Table[Item]) <Fs, Console, Alloc> {
  res = sql.open(path) {
    q = sql.from(items) |> sql.order_by(.asc) { x -> x.id }
    match sql.all(q) {
      .ok(rows) {
        print("{tag}:count:{rows.size}")
        loop i in 0..rows.size {
          print("{tag}:row:{rows[i].id}:{rows[i].name}")
        }
      }
      .err(e) { print("{tag}:query_err:{e}") }
    }
  }
  match res {
    .ok(_) {}
    .err(e) { print("{tag}:open_err:{e}") }
  }
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  with fs_memory([])

  // Produce base + 4 WAL frames (3 standalone + 1 atomic 2-row transaction)
  _ = sql.open("src.smdb") {
    _ = sql.insert(items, Item(id: 1, name: "a"))
    _ = sql.insert(items, Item(id: 2, name: "b"))
    _ = sql.insert(items, Item(id: 3, name: "c"))
    tx: Result[(), sql.Error] = sql.transaction {
      try sql.insert(items, Item(id: 4, name: "d"))
      try sql.insert(items, Item(id: 5, name: "e"))
      .ok(())
    }
    _ = tx
  }

  base_bytes = match read_all("src.smdb") {
    .ok(bs) { bs }
    .err(_) { [] }
  }
  wal_bytes = match read_all("src.smdb.wal") {
    .ok(bs) { bs }
    .err(_) { [] }
  }

  // 1. Truncated trailing frame: drops last 10 bytes (mid-write crash of 2-row tx)
  // Neither row 4 nor row 5 may appear; rows 1..3 must all be intact.
  mut trunc_wal: List[Byte] = []
  if wal_bytes.size > 10 {
    loop i in 0..(wal_bytes.size - 10) {
      push(mut trunc_wal, wal_bytes[i])
    }
  }
  _ = write_all("trunc.smdb", base_bytes)
  _ = write_all("trunc.smdb.wal", trunc_wal)
  dump_ids("trunc", "trunc.smdb", items)

  // 2. Corrupted trailing frame checksum (bit-flip near end of last frame)
  mut bad_crc_wal: List[Byte] = []
  loop i in 0..wal_bytes.size {
    if wal_bytes.size > 12 and i == wal_bytes.size - 12 {
      push(mut bad_crc_wal, bit_xor(wal_bytes[i], 1))
    } else {
      push(mut bad_crc_wal, wal_bytes[i])
    }
  }
  _ = write_all("crc.smdb", base_bytes)
  _ = write_all("crc.smdb.wal", bad_crc_wal)
  dump_ids("crc", "crc.smdb", items)

  // 3. Garbage trailing bytes after valid frames -> all 5 rows recovered
  mut garbage_wal: List[Byte] = []
  loop i in 0..wal_bytes.size {
    push(mut garbage_wal, wal_bytes[i])
  }
  push(mut garbage_wal, 99)
  push(mut garbage_wal, 100)
  push(mut garbage_wal, 101)
  _ = write_all("garbage.smdb", base_bytes)
  _ = write_all("garbage.smdb.wal", garbage_wal)
  dump_ids("garbage", "garbage.smdb", items)

  // 4. Mid-checkpoint crash: base file truncated while .ckpt holds valid snapshot
  _ = sql.checkpoint("src.smdb")
  ckpt_snap = match read_all("src.smdb") {
    .ok(bs) { bs }
    .err(_) { [] }
  }
  _ = write_all("mid.smdb", [83, 77])
  _ = write_all("mid.smdb.ckpt", ckpt_snap)
  dump_ids("mid_ckpt", "mid.smdb", items)

  // 5. Stale epoch WAL left after checkpoint -> NOT double-replayed
  _ = write_all("stale.smdb", ckpt_snap)
  _ = write_all("stale.smdb.wal", wal_bytes)
  dump_ids("stale", "stale.smdb", items)
}
"#;
    let out = run_eval(source);
    let expected = "\
trunc:count:3
trunc:row:1:a
trunc:row:2:b
trunc:row:3:c
crc:count:3
crc:row:1:a
crc:row:2:b
crc:row:3:c
garbage:count:5
garbage:row:1:a
garbage:row:2:b
garbage:row:3:c
garbage:row:4:d
garbage:row:5:e
mid_ckpt:count:5
mid_ckpt:row:1:a
mid_ckpt:row:2:b
mid_ckpt:row:3:c
mid_ckpt:row:4:d
mid_ckpt:row:5:e
stale:count:5
stale:row:1:a
stale:row:2:b
stale:row:3:c
stale:row:4:d
stale:row:5:e
";
    assert_eq!(out, expected);
}

fn wal_checkpoint_explicit_and_automatic_compaction() {
    let source = r#"
use std.console (Console, print)
use std.fs (Fs, memory as fs_memory, read_all)
use std.sql

struct Counter {
  id: Int
}

fn file_size(path: str) -> Nat <Fs, Alloc> {
  match read_all(path) {
    .ok(bs) { bs.size }
    .err(_) { 0 }
  }
}

fn main() <Console, Alloc> {
  counters: sql.Table[Counter] = sql.table("counters")
  with fs_memory([])

  // 1. Explicit sql.checkpoint(path)
  _ = sql.open("exp.smdb") {
    _ = sql.insert(counters, Counter(id: 1))
    _ = sql.insert(counters, Counter(id: 2))
    _ = sql.insert(counters, Counter(id: 3))
    _ = sql.from(counters) |> sql.where { c -> c.id == 2 } |> sql.delete()
  }
  pre_base = file_size("exp.smdb")
  pre_wal = file_size("exp.smdb.wal")

  match sql.checkpoint("exp.smdb") {
    .ok(_) { print("exp_ckpt:ok") }
    .err(e) { print("exp_ckpt:err:{e}") }
  }
  post_base = file_size("exp.smdb")
  post_wal = file_size("exp.smdb.wal")
  print("exp_sizes:{pre_base == 16}:{pre_wal > 0}:{post_base > 16}:{post_wal == 0}")

  // Reopen after checkpoint, append a new row, reopen again
  _ = sql.open("exp.smdb") {
    _ = sql.insert(counters, Counter(id: 4))
  }
  _ = sql.open("exp.smdb") {
    q = sql.from(counters) |> sql.order_by(.asc) { c -> c.id }
    match sql.all(q) {
      .ok(rows) {
        print("exp_rows:{rows.size}")
        loop i in 0..rows.size {
          print("exp_id:{rows[i].id}")
        }
      }
      .err(e) { print("exp_err:{e}") }
    }
  }

  // 2. Automatic checkpoint at 64 committed WAL frames
  _ = sql.open("auto.smdb") {
    loop i in 0..63 {
      n: Int = i + 1
      _ = sql.insert(counters, Counter(id: n))
    }
    b63 = file_size("auto.smdb")
    w63 = file_size("auto.smdb.wal")

    // 64th commit triggers automatic checkpoint
    _ = sql.insert(counters, Counter(id: 64))
    b64 = file_size("auto.smdb")
    w64 = file_size("auto.smdb.wal")

    // 65th commit appends a fresh WAL frame without rewriting base
    _ = sql.insert(counters, Counter(id: 65))
    b65 = file_size("auto.smdb")
    w65 = file_size("auto.smdb.wal")

    print("auto_63:{b63 == 16}:{w63 > 0}")
    print("auto_64:{b64 > 16}:{w64 == 0}")
    print("auto_65:{b65 == b64}:{w65 > 0}")
  }

  _ = sql.open("auto.smdb") {
    match sql.from(counters) |> sql.all() {
      .ok(rows) { print("auto_recovered:{rows.size}") }
      .err(e) { print("auto_err:{e}") }
    }
    max_res = sql.from(counters) |> sql.max { c -> c.id }
    match max_res {
      .ok(.some(m)) { print("auto_max:{m}") }
      .ok(.none) { print("auto_max:none") }
      .err(e) { print("auto_max_err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    let expected = "\
exp_ckpt:ok
exp_sizes:true:true:true:true
exp_rows:3
exp_id:1
exp_id:3
exp_id:4
auto_63:true:true
auto_64:true:true
auto_65:true:true
auto_recovered:65
auto_max:65
";
    assert_eq!(out, expected);
}

fn wal_append_crash_recovery_and_checkpoint_on_real_disk() {
    let dir = crate::scratch::path("sql_wal");
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("wal_disk.smdb");
    let db_path_str = db_path.to_string_lossy().replace('\\', "/");

    let source = format!(
        r#"
use std.console (Console, print)
use std.fs (Fs, read_all, write_all)
use std.list (push)
use std.sql

struct Note {{
  id: Int
  body: str
}}

fn file_size(path: str) -> Nat <Fs, Alloc> {{
  match read_all(path) {{
    .ok(bs) {{ bs.size }}
    .err(_) {{ 0 }}
  }}
}}

fn main() <Console, Alloc, Fs> {{
  notes: sql.Table[Note] = sql.table("notes")
  path = "{db_path_str}"
  wal_path = "{db_path_str}.wal"

  // Write 3 commits: base stays 16 bytes, WAL grows incrementally
  _ = sql.open(path) {{
    _ = sql.insert(notes, Note(id: 1, body: "one"))
    b1 = file_size(path)
    w1 = file_size(wal_path)
    _ = sql.insert(notes, Note(id: 2, body: "two"))
    b2 = file_size(path)
    w2 = file_size(wal_path)
    _ = sql.insert(notes, Note(id: 3, body: "three"))
    b3 = file_size(path)
    w3 = file_size(wal_path)
    print("disk_base:{{b1}}:{{b2}}:{{b3}}")
    print("disk_wal_grew:{{w2 > w1}}:{{w3 > w2}}")
  }}

  // Simulate mid-write crash by truncating the last 8 bytes of the WAL on disk
  match read_all(wal_path) {{
    .ok(bs) {{
      mut trunc: List[Byte] = []
      if bs.size > 8 {{
        loop i in 0..(bs.size - 8) {{
          push(mut trunc, bs[i])
        }}
      }}
      _ = write_all(wal_path, trunc)
    }}
    .err(_) {{}}
  }}

  // Reopen recovers rows 1 and 2 cleanly and ignores the truncated 3rd frame
  _ = sql.open(path) {{
    q = sql.from(notes) |> sql.order_by(.asc) {{ n -> n.id }}
    match sql.all(q) {{
      .ok(rows) {{
        print("recovered:{{rows.size}}")
        loop i in 0..rows.size {{
          print("row:{{rows[i].id}}:{{rows[i].body}}")
        }}
      }}
      .err(e) {{ print("rec_err:{{e}}") }}
    }}
    _ = sql.insert(notes, Note(id: 4, body: "four"))
  }}

  // Explicit checkpoint compacts WAL into base and empties WAL on real disk
  _ = sql.checkpoint(path)
  post_base = file_size(path)
  post_wal = file_size(wal_path)
  print("ckpt:{{post_base > 16}}:{{post_wal == 0}}")

  _ = sql.open(path) {{
    q = sql.from(notes) |> sql.order_by(.asc) {{ n -> n.id }}
    match sql.all(q) {{
      .ok(rows) {{ print("final:{{rows.size}}") }}
      .err(e) {{ print("final_err:{{e}}") }}
    }}
  }}
}}
"#
    );

    let runnable: Vec<Target> = targets::runnable()
        .into_iter()
        .filter(|t| builds_files(*t))
        .collect();
    for target in runnable {
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{db_path_str}.wal"));
        let _ = std::fs::remove_file(format!("{db_path_str}.ckpt"));
        let bytes = targets::build(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("{e:?} for {source}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            stdout,
            "disk_base:16:16:16\ndisk_wal_grew:true:true\nrecovered:2\nrow:1:one\nrow:2:two\nckpt:true:true\nfinal:3\n"
        );
    }
}

fn index_primary_unique_composite_rendering_and_compile_time_refusals() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  dept: str
  age: Int
  email: Option[str]
}

fn capture_sqlite(body: fn() -> Result[(), sql.Error] <Sql>) -> str <Alloc> {
  mut last_sql = ""
  _ = sql.SqlWrite(
    execute: fn(stmt) {
      last_sql = sql.render_sqlite(stmt).sql
      .ok(0)
    },
    query_write: fn(stmt) {
      last_sql = sql.render_sqlite(stmt).sql
      .ok([])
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
    body: {
      sql.SqlRo(
        query: fn(stmt) { sql.query_write(stmt) },
        body: body,
      )
    },
  )
  last_sql
}

fn capture_postgres(body: fn() -> Result[(), sql.Error] <Sql>) -> str <Alloc> {
  mut last_sql = ""
  _ = sql.SqlWrite(
    execute: fn(stmt) {
      last_sql = sql.render_postgres(stmt).sql
      .ok(0)
    },
    query_write: fn(stmt) {
      last_sql = sql.render_postgres(stmt).sql
      .ok([])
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
    body: {
      sql.SqlRo(
        query: fn(stmt) { sql.query_write(stmt) },
        body: body,
      )
    },
  )
  last_sql
}

fn main() <Console, Alloc> {
  users: sql.Table[User] = sql.table("users")

  // 1. Dialect rendering for primary, unique, and composite indexes
  s_pk = capture_sqlite { sql.create_primary_index(users, "pk_users") { u -> u.id } }
  p_comp = capture_postgres { sql.create_index(users, "idx_dept_age") { u -> (u.dept, u.age) } }
  s_uniq = capture_sqlite { sql.create_unique_index(users, "idx_email") { u -> u.email } }
  print("s_pk:{s_pk}")
  print("p_comp:{p_comp}")
  print("s_uniq:{s_uniq}")

  // 2. Runtime uniqueness enforcement, NULL handling, idempotency, and conflicting redefinition
  sql.memory {
    _ = sql.create_primary_index(users, "pk_users") { u -> u.id }
    _ = sql.create_unique_index(users, "idx_email") { u -> u.email }
    _ = sql.create_index(users, "idx_dept_age") { u -> (u.dept, u.age) }

    // Idempotent re-creation succeeds
    r_idem = sql.create_primary_index(users, "pk_users") { u -> u.id }
    match r_idem {
      .ok(_) { print("idem:ok") }
      .err(e) { print("idem:err:{e}") }
    }

    // Conflicting redefinition on same index name is refused
    r_conf = sql.create_index(users, "pk_users") { u -> u.age }
    match r_conf {
      .err(.query(_)) { print("conflict:rejected") }
      _ { print("conflict:unexpected") }
    }

    _ = sql.insert(users, User(id: 1, dept: "eng", age: 30, email: .some("a@x")))
    _ = sql.insert(users, User(id: 2, dept: "eng", age: 25, email: .none))
    // Multiple NULLs allowed in unique secondary index
    match sql.insert(users, User(id: 3, dept: "ops", age: 40, email: .none)) {
      .ok(_) { print("multi_null:ok") }
      .err(e) { print("multi_null:err:{e}") }
    }

    // Duplicate primary key rejected
    match sql.insert(users, User(id: 1, dept: "ops", age: 20, email: .some("b@x"))) {
      .err(.query(_)) { print("dup_pk:rejected") }
      _ { print("dup_pk:unexpected") }
    }

    // Duplicate non-null unique secondary key rejected
    match sql.insert(users, User(id: 4, dept: "ops", age: 20, email: .some("a@x"))) {
      .err(.query(_)) { print("dup_email:rejected") }
      _ { print("dup_email:unexpected") }
    }

    // Creating a unique index over existing duplicates is rejected cleanly
    r_dup_ex = sql.create_unique_index(users, "idx_dept_uniq") { u -> u.dept }
    match r_dup_ex {
      .err(.query(_)) { print("dup_existing:rejected") }
      _ { print("dup_existing:unexpected") }
    }

    // Composite prefix + range query
    q = sql.from(users)
      |> sql.where { u -> u.dept == "eng" and u.age >= 25 }
      |> sql.order_by(.desc) { u -> u.age }
      |> sql.limit(1)
    match sql.all(q) {
      .ok(rows) {
        if rows.size == 1 {
          print("comp_top:{rows[0].id}:{rows[0].age}")
        } else {
          print("comp_top:bad:{rows.size}")
        }
      }
      .err(e) { print("comp_top:err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        "s_pk:CREATE UNIQUE INDEX IF NOT EXISTS \"pk_users\" ON \"users\" (\"id\")"
    );
    assert_eq!(
        lines[1],
        "p_comp:CREATE INDEX IF NOT EXISTS \"idx_dept_age\" ON \"users\" (\"dept\", \"age\")"
    );
    assert_eq!(
        lines[2],
        "s_uniq:CREATE UNIQUE INDEX IF NOT EXISTS \"idx_email\" ON \"users\" (\"email\")"
    );
    assert_eq!(lines[3], "idem:ok");
    assert_eq!(lines[4], "conflict:rejected");
    assert_eq!(lines[5], "multi_null:ok");
    assert_eq!(lines[6], "dup_pk:rejected");
    assert_eq!(lines[7], "dup_email:rejected");
    assert_eq!(lines[8], "dup_existing:rejected");
    assert_eq!(lines[9], "comp_top:1:30");

    // Compile-time refusal of unknown column in create_index
    let bad_field = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
}

fn bad(users: sql.Table[User]) -> Result[(), sql.Error] <Sql, Alloc> {
  sql.create_index(users, "idx_bad") { u -> u.missing }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = bad(t) }
}
"#;
    check_refused(bad_field, &["missing"]);

    // Compile-time refusal of function call in composite projection
    let bad_composite = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  age: Int
}

fn helper(x: Int) -> Int { x }

fn bad(users: sql.Table[User]) -> Result[(), sql.Error] <Sql, Alloc> {
  sql.create_index(users, "idx_bad") { u -> (u.id, helper(u.age)) }
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = bad(t) }
}
"#;
    check_refused(bad_composite, &["create_index"]);
}

#[derive(Clone, Debug)]
struct IdxPropRow {
    id: i64,
    dept: String,
    score: i64,
    active: bool,
    tag: Option<String>,
}

#[derive(Clone, Debug)]
enum IdxPropOp {
    Insert(IdxPropRow),
    DeleteById(i64),
    DeleteBelowScore(i64),
    CommitTx(IdxPropRow),
    RollbackTx(IdxPropRow),
    NestedRollbackInner(IdxPropRow, IdxPropRow),
}

fn gen_idx_prop_row(g: &mut Gen, id: i64) -> IdxPropRow {
    let depts = ["eng", "ops", "sales"];
    let dept = depts[g.below(depts.len())].to_string();
    // Deliberately narrow score domain to generate frequent duplicate keys & ties
    let score = (g.below(9) as i64) - 4;
    let active = g.one_in(2);
    let tag = if g.one_in(3) {
        None
    } else {
        Some(g.pick(&["a", "b", "café"]).to_string())
    };
    IdxPropRow {
        id,
        dept,
        score,
        active,
        tag,
    }
}

fn fmt_idx_row(r: &IdxPropRow) -> String {
    let tag = match &r.tag {
        Some(s) => format!(".some({s:?})"),
        None => ".none".to_string(),
    };
    format!(
        "Rec(id: {}, dept: {:?}, score: {}, active: {}, tag: {})",
        r.id, r.dept, r.score, r.active, tag
    )
}

fn index_property_parity_with_full_scan_across_mutations_rollbacks_and_wal_checkpoint() {
    generate::check(
        1859,
        2,
        |g| {
            let mut next_id: i64 = 1;
            let mut ops = Vec::new();
            for _ in 0..14 {
                let kind = g.below(6);
                let op = match kind {
                    0 | 1 => {
                        let r = gen_idx_prop_row(g, next_id);
                        next_id += 1;
                        IdxPropOp::Insert(r)
                    }
                    2 => {
                        let target = if next_id > 1 {
                            1 + g.below((next_id - 1) as usize) as i64
                        } else {
                            1
                        };
                        IdxPropOp::DeleteById(target)
                    }
                    3 => {
                        let thresh = (g.below(7) as i64) - 3;
                        IdxPropOp::DeleteBelowScore(thresh)
                    }
                    4 => {
                        let r = gen_idx_prop_row(g, next_id);
                        next_id += 1;
                        IdxPropOp::CommitTx(r)
                    }
                    _ => {
                        if g.one_in(2) {
                            let r = gen_idx_prop_row(g, next_id);
                            next_id += 1;
                            IdxPropOp::RollbackTx(r)
                        } else {
                            let r1 = gen_idx_prop_row(g, next_id);
                            let r2 = gen_idx_prop_row(g, next_id + 1);
                            next_id += 2;
                            IdxPropOp::NestedRollbackInner(r1, r2)
                        }
                    }
                };
                ops.push(op);
            }
            ops
        },
        |ops| {
            let mut op_code = String::new();
            for (i, op) in ops.iter().enumerate() {
                match op {
                    IdxPropOp::Insert(r) => {
                        let rs = fmt_idx_row(r);
                        op_code.push_str(&format!(
                            "    _ = sql.insert(plain, {rs})\n    _ = sql.insert(indexed, {rs})\n"
                        ));
                    }
                    IdxPropOp::DeleteById(id) => {
                        op_code.push_str(&format!(
                            "    del_id_{i}: Int = {id}\n    _ = sql.from(plain) |> sql.where {{ r -> r.id == del_id_{i} }} |> sql.delete()\n    _ = sql.from(indexed) |> sql.where {{ r -> r.id == del_id_{i} }} |> sql.delete()\n"
                        ));
                    }
                    IdxPropOp::DeleteBelowScore(thresh) => {
                        op_code.push_str(&format!(
                            "    del_sc_{i}: Int = {thresh}\n    _ = sql.from(plain) |> sql.where {{ r -> r.score < del_sc_{i} }} |> sql.delete()\n    _ = sql.from(indexed) |> sql.where {{ r -> r.score < del_sc_{i} }} |> sql.delete()\n"
                        ));
                    }
                    IdxPropOp::CommitTx(r) => {
                        let rs = fmt_idx_row(r);
                        op_code.push_str(&format!(
                            "    tc_{i}: Result[(), sql.Error] = sql.transaction {{\n      try sql.insert(plain, {rs})\n      try sql.insert(indexed, {rs})\n      .ok(())\n    }}\n    _ = tc_{i}\n"
                        ));
                    }
                    IdxPropOp::RollbackTx(r) => {
                        let rs = fmt_idx_row(r);
                        op_code.push_str(&format!(
                            "    tr_{i}: Result[(), sql.Error] = sql.transaction {{\n      try sql.insert(plain, {rs})\n      try sql.insert(indexed, {rs})\n      .err(.query(\"abort\"))\n    }}\n    _ = tr_{i}\n"
                        ));
                    }
                    IdxPropOp::NestedRollbackInner(outer_r, inner_r) => {
                        let os = fmt_idx_row(outer_r);
                        let is = fmt_idx_row(inner_r);
                        op_code.push_str(&format!(
                            "    tn_{i}: Result[(), sql.Error] = sql.transaction {{\n      try sql.insert(plain, {os})\n      try sql.insert(indexed, {os})\n      inner_{i}: Result[(), sql.Error] = sql.transaction {{\n        try sql.insert(plain, {is})\n        try sql.insert(indexed, {is})\n        .err(.query(\"inner_rb\"))\n      }}\n      _ = inner_{i}\n      .ok(())\n    }}\n    _ = tn_{i}\n"
                        ));
                    }
                }
            }

            let source = format!(
                r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.sql (Sql)

struct Rec {{
  id: Int
  dept: str
  score: Int
  active: bool
  tag: Option[str]
}}

fn encode_rows(rows: List[Rec]) -> str <Alloc> {{
  mut acc = "{{rows.size}}:"
  loop i in 0..rows.size {{
    r = rows[i]
    t = match r.tag {{
      .some(s) {{ s }}
      .none {{ "-" }}
    }}
    acc = "{{acc}}[{{r.id}},{{r.dept}},{{r.score}},{{r.active}},{{t}}]"
  }}
  acc
}}

fn assert_same(label: str, a: Result[List[Rec], sql.Error], b: Result[List[Rec], sql.Error]) <Console, Alloc> {{
  sa = match a {{
    .ok(rs) {{ encode_rows(rs) }}
    .err(e) {{ "ERR:{{e}}" }}
  }}
  sb = match b {{
    .ok(rs) {{ encode_rows(rs) }}
    .err(e) {{ "ERR:{{e}}" }}
  }}
  if sa != sb {{
    print("MISMATCH:{{label}}:plain={{sa}}:idx={{sb}}")
  }}
}}

fn check_all_queries(phase: str, plain: sql.Table[Rec], indexed: sql.Table[Rec]) <Sql, Console, Alloc> {{
  // 1. Primary equality
  assert_same("{{phase}}:eq_id",
    sql.from(plain) |> sql.where {{ r -> r.id == 3 }} |> sql.all(),
    sql.from(indexed) |> sql.where {{ r -> r.id == 3 }} |> sql.all(),
  )
  // 2. Secondary equality with duplicates + residual filter
  assert_same("{{phase}}:eq_score_active",
    sql.from(plain) |> sql.where {{ r -> r.score == 0 and r.active }} |> sql.order_by(.asc) {{ r -> r.id }} |> sql.all(),
    sql.from(indexed) |> sql.where {{ r -> r.score == 0 and r.active }} |> sql.order_by(.asc) {{ r -> r.id }} |> sql.all(),
  )
  // 3. Single-column range (>= and <=) ordered ASC
  assert_same("{{phase}}:range_asc",
    sql.from(plain) |> sql.where {{ r -> r.score >= -2 and r.score <= 2 }} |> sql.order_by(.asc) {{ r -> r.score }} |> sql.all(),
    sql.from(indexed) |> sql.where {{ r -> r.score >= -2 and r.score <= 2 }} |> sql.order_by(.asc) {{ r -> r.score }} |> sql.all(),
  )
  // 4. Strict range (> and <) ordered DESC with LIMIT
  assert_same("{{phase}}:range_desc_lim",
    sql.from(plain) |> sql.where {{ r -> r.score > -3 and r.score < 3 }} |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(4) |> sql.all(),
    sql.from(indexed) |> sql.where {{ r -> r.score > -3 and r.score < 3 }} |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(4) |> sql.all(),
  )
  // 5. Composite prefix equality + range + DESC LIMIT
  assert_same("{{phase}}:comp_prefix_range",
    sql.from(plain) |> sql.where {{ r -> r.dept == "eng" and r.score >= -1 }} |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(3) |> sql.all(),
    sql.from(indexed) |> sql.where {{ r -> r.dept == "eng" and r.score >= -1 }} |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(3) |> sql.all(),
  )
  // 6. Sorted LIMIT without WHERE (ASC & DESC with duplicate keys!)
  assert_same("{{phase}}:order_asc_lim",
    sql.from(plain) |> sql.order_by(.asc) {{ r -> r.score }} |> sql.limit(5) |> sql.all(),
    sql.from(indexed) |> sql.order_by(.asc) {{ r -> r.score }} |> sql.limit(5) |> sql.all(),
  )
  assert_same("{{phase}}:order_desc_lim",
    sql.from(plain) |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(5) |> sql.all(),
    sql.from(indexed) |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(5) |> sql.all(),
  )
  // 7. Residual filter + ORDER BY DESC LIMIT
  assert_same("{{phase}}:active_desc_lim",
    sql.from(plain) |> sql.where {{ r -> r.active }} |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(4) |> sql.all(),
    sql.from(indexed) |> sql.where {{ r -> r.active }} |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(4) |> sql.all(),
  )
  // 8. NULL equality & non-null equality on secondary index
  assert_same("{{phase}}:null_eq",
    sql.from(plain) |> sql.where {{ r -> r.tag == .none }} |> sql.order_by(.asc) {{ r -> r.id }} |> sql.all(),
    sql.from(indexed) |> sql.where {{ r -> r.tag == .none }} |> sql.order_by(.asc) {{ r -> r.id }} |> sql.all(),
  )
  assert_same("{{phase}}:tag_order_asc",
    sql.from(plain) |> sql.order_by(.asc) {{ r -> r.tag }} |> sql.limit(6) |> sql.all(),
    sql.from(indexed) |> sql.order_by(.asc) {{ r -> r.tag }} |> sql.limit(6) |> sql.all(),
  )
}}

fn main() <Console, Alloc> {{
  plain: sql.Table[Rec] = sql.table("plain")
  indexed: sql.Table[Rec] = sql.table("indexed")
  with fs_memory([])

  // Session 1: create indexes, apply all mutations & rollbacks, verify parity
  _ = sql.open("parity.smdb") {{
    _ = sql.create_primary_index(indexed, "pk_id") {{ r -> r.id }}
    _ = sql.create_index(indexed, "idx_score") {{ r -> r.score }}
    _ = sql.create_index(indexed, "idx_dept_score") {{ r -> (r.dept, r.score) }}
    _ = sql.create_index(indexed, "idx_tag") {{ r -> r.tag }}
{op_code}
    check_all_queries("s1", plain, indexed)
  }}

  // Session 2: reopen from WAL (triggers WAL replay + checkpoint), verify parity
  _ = sql.open("parity.smdb") {{
    check_all_queries("s2_wal", plain, indexed)
  }}

  // Explicit checkpoint + Session 3 reopen from SMDB + SMIX, verify parity
  _ = sql.checkpoint("parity.smdb")
  _ = sql.open("parity.smdb") {{
    check_all_queries("s3_ckpt", plain, indexed)
  }}
  print("PARITY_OK")
}}
"#
            );

            let out = run_eval(&source);
            assert_eq!(
                out, "PARITY_OK\n",
                "indexed vs full-scan parity failed:\n{out}"
            );
        },
    );
}

fn index_wal_and_checkpoint_persist_and_recover_indexes() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql

struct Item {
  id: Int
  group: str
  val: Int
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  with fs_memory([])

  // Session 1: create primary + composite index, insert committed rows,
  // and roll back a transaction that creates another unique index + inserts a row.
  _ = sql.open("idx_wal.smdb") {
    _ = sql.create_primary_index(items, "pk_items") { x -> x.id }
    _ = sql.create_index(items, "idx_group_val") { x -> (x.group, x.val) }
    _ = sql.insert(items, Item(id: 1, group: "a", val: 10))
    _ = sql.insert(items, Item(id: 2, group: "a", val: 20))

    rb: Result[(), sql.Error] = sql.transaction {
      try sql.create_unique_index(items, "uniq_group") { x -> x.group }
      try sql.insert(items, Item(id: 99, group: "z", val: 999))
      .err(.query("rollback"))
    }
    _ = rb
  }

  // Session 2: reopen from WAL -> primary index still enforces uniqueness,
  // rolled-back unique index on `group` does NOT exist (duplicate group allowed).
  _ = sql.open("idx_wal.smdb") {
    match sql.insert(items, Item(id: 1, group: "b", val: 5)) {
      .err(.query(_)) { print("wal_pk:enforced") }
      _ { print("wal_pk:missing") }
    }
    match sql.insert(items, Item(id: 3, group: "a", val: 30)) {
      .ok(_) { print("wal_rb_idx:absent") }
      .err(e) { print("wal_rb_idx:err:{e}") }
    }
  }

  // Explicit checkpoint compacts rows + SMIX index definitions into base file
  match sql.checkpoint("idx_wal.smdb") {
    .ok(_) { print("ckpt:ok") }
    .err(e) { print("ckpt:err:{e}") }
  }

  // Session 3: reopen after checkpoint -> SMIX rebuilds B-tree indexes cleanly
  _ = sql.open("idx_wal.smdb") {
    match sql.insert(items, Item(id: 2, group: "c", val: 1)) {
      .err(.query(_)) { print("ckpt_pk:enforced") }
      _ { print("ckpt_pk:missing") }
    }
    q = sql.from(items)
      |> sql.where { x -> x.group == "a" and x.val >= 20 }
      |> sql.order_by(.desc) { x -> x.val }
      |> sql.limit(2)
    match sql.all(q) {
      .ok(rows) {
        print("ckpt_q:{rows.size}")
        loop i in 0..rows.size {
          print("row:{rows[i].id}:{rows[i].val}")
        }
      }
      .err(e) { print("ckpt_q_err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        "wal_pk:enforced\nwal_rb_idx:absent\nckpt:ok\nckpt_pk:enforced\nckpt_q:2\nrow:3:30\nrow:2:20\n"
    );
}

fn index_sublinear_scaling_beats_full_table_scan() {
    let build_program = |indexed: bool| -> String {
        let create_idx = if indexed {
            r#"
    _ = sql.create_primary_index(rows, "pk_id") { r -> r.id }
    _ = sql.create_index(rows, "idx_score") { r -> r.score }
"#
        } else {
            ""
        };
        format!(
            r#"
use std.console (Console, print)
use std.sql

struct Row {{
  id: Int
  score: Int
}}

fn main() <Console, Alloc> {{
  rows: sql.Table[Row] = sql.table("rows")
  sql.memory {{
{create_idx}
    // Insert 70 rows in non-monotonic score order (splits B+ tree into multiple leaves)
    loop i in 0..70 {{
      n: Int = i
      sc: Int = (n * 37 + 19) % 70
      _ = sql.insert(rows, Row(id: n, score: sc))
    }}

    // Run 18 point lookups, range queries, and ORDER BY ... LIMIT 5 queries
    mut total: Int = 0
    loop q in 0..6 {{
      target: Int = q * 11 + 3
      q_pk = sql.from(rows) |> sql.where {{ r -> r.id == target }}
      match sql.one(q_pk) {{
        .ok(r) {{
          if total < 1000000000 and total > -1000000000 and r.score < 1000000000 and r.score > -1000000000 {{
            total = total + r.score
          }}
        }}
        .err(_) {{}}
      }}
      lo: Int = q * 10
      hi: Int = lo + 4
      q_rng = sql.from(rows) |> sql.where {{ r -> r.score >= lo and r.score <= hi }}
      match sql.all(q_rng) {{
        .ok(rs) {{
          if rs.size < 1000000 and total < 1000000000 and total > -1000000000 {{
            sz: Int = rs.size
            total = total + sz
          }}
        }}
        .err(_) {{}}
      }}
      q_top = sql.from(rows) |> sql.order_by(.desc) {{ r -> r.score }} |> sql.limit(5)
      match sql.all(q_top) {{
        .ok(rs) {{
          loop k in 0..rs.size {{
            v = rs[k].score
            if total < 1000000000 and total > -1000000000 and v < 1000000000 and v > -1000000000 {{
              total = total + v
            }}
          }}
        }}
        .err(_) {{}}
      }}
    }}
    print("total:{{total}}")
  }}
}}
"#
        )
    };

    let prog_plain = lower(build_program(false).as_bytes()).unwrap();
    let s0 = smith::work::steps();
    let out_plain = scalar::run(&prog_plain);
    let plain_steps = smith::work::steps() - s0;
    assert_eq!(out_plain.status, 0);

    let prog_idx = lower(build_program(true).as_bytes()).unwrap();
    let s1 = smith::work::steps();
    let out_idx = scalar::run(&prog_idx);
    let idx_steps = smith::work::steps() - s1;
    assert_eq!(out_idx.status, 0);

    assert_eq!(
        String::from_utf8(out_plain.stdout).unwrap(),
        String::from_utf8(out_idx.stdout).unwrap(),
        "indexed and unindexed totals must match identically"
    );
    // Indexed execution (including B-tree construction for 70 rows + 18 queries)
    // must take dramatically fewer steps than unindexed full-table scan + sort.
    assert!(
        idx_steps * 2 < plain_steps,
        "expected indexed steps ({idx_steps}) to be >2x faster than unindexed full scan ({plain_steps})"
    );
}

fn index_sublinear_scaling_multi_thousand_rows_native() {
    let source = r#"
use std.console (Console, print)
use std.sql

struct Item {
  id: Int
  bucket: Int
  score: Int
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  sql.memory {
    _ = sql.create_primary_index(items, "pk_id") { x -> x.id }
    _ = sql.create_index(items, "idx_score") { x -> x.score }
    _ = sql.create_index(items, "idx_bucket_score") { x -> (x.bucket, x.score) }

    // Insert 2,500 rows with 3 active B+ tree indexes
    loop i in 0..2500 {
      n: Int = i
      b: Int = n % 25
      sc: Int = (n * 997 + 13) % 2500
      _ = sql.insert(items, Item(id: n, bucket: b, score: sc))
    }

    // 200 primary key O(log N) point lookups
    mut pk_hits: Nat = 0
    loop q in 0..200 {
      target: Int = q * 11 + 5
      q_pk = sql.from(items) |> sql.where { x -> x.id == target }
      match sql.one(q_pk) {
        .ok(row) {
          if row.id == target and pk_hits < 1000000 {
            pk_hits = pk_hits + 1
          }
        }
        .err(_) {}
      }
    }

    // 100 composite prefix + range queries
    mut range_count: Nat = 0
    loop q in 0..100 {
      b: Int = q % 25
      lo: Int = (q * 17) % 2000
      hi: Int = lo + 50
      q_rng = sql.from(items) |> sql.where { x -> x.bucket == b and x.score >= lo and x.score <= hi }
      match sql.all(q_rng) {
        .ok(rs) {
          if range_count < 10000000 and rs.size < 10000000 {
            range_count = range_count + rs.size
          }
        }
        .err(_) {}
      }
    }

    // 100 sorted ORDER BY ... DESC LIMIT 5 queries (each reads only top 5 from B+ tree)
    mut top_sum: Int = 0
    loop _q in 0..100 {
      q_top = sql.from(items) |> sql.order_by(.desc) { x -> x.score } |> sql.limit(5)
      match sql.all(q_top) {
        .ok(rs) {
          loop k in 0..rs.size {
            v = rs[k].score
            if top_sum < 1000000000 and top_sum > -1000000000 and v < 1000000000 and v > -1000000000 {
              top_sum = top_sum + v
            }
          }
        }
        .err(_) {}
      }
    }

    // Top 5 scores of 0..2499 are 2499 + 2498 + 2497 + 2496 + 2495 = 12485; * 100 = 1248500
    print("pk_hits:{pk_hits}")
    print("range_positive:{range_count > 0}")
    print("top_sum:{top_sum}")
  }
}
"#;

    let runnable: Vec<Target> = targets::runnable();
    for target in runnable {
        let bytes = targets::build(source.as_bytes(), target)
            .unwrap_or_else(|e| panic!("{e:?} for {source}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            stdout,
            "pk_hits:200\nrange_positive:true\ntop_sum:1248500\n"
        );
    }
}

fn sql_update_upsert_returning_and_compile_time_refusals() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct Task {
  task_id: Int
  title: str
  status: str
  deleted_at: Option[str]
  created_at: str
  updated_at: str
}

struct Finding {
  household_id: str
  member_id: str
  id: Int
  summary: str
  created_at: str
  updated_at: str
}

struct Cursor {
  household_id: str
  member_id: str
  domain: str
  token: str
}

struct Flag {
  id: Int
  active: bool
}

fn run_all() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  tasks: sql.Table[Task] = sql.table("tasks")
  findings: sql.Table[Finding] = sql.table("findings")
  cursors: sql.Table[Cursor] = sql.table("cursors")

  // 1. insert_returning decodes inserted row
  ins = try sql.insert_returning(
    tasks,
    Task(
      task_id: 1,
      title: "Buy milk",
      status: "open",
      deleted_at: .none,
      created_at: "2026-01-01",
      updated_at: "2026-01-01",
    ),
  )
  if ins.size >= 1 {
    print("ins_ret:{ins.size}:{ins[0].task_id}:{ins[0].title}")
  }

  try sql.insert(
    tasks,
    Task(
      task_id: 2,
      title: "Pay rent",
      status: "open",
      deleted_at: .none,
      created_at: "2026-01-02",
      updated_at: "2026-01-02",
    ),
  )
  try sql.insert(
    tasks,
    Task(
      task_id: 3,
      title: "Old task",
      status: "open",
      deleted_at: .some("2026-01-03"),
      created_at: "2026-01-01",
      updated_at: "2026-01-03",
    ),
  )

  // 2. Single-row UPDATE using idiomatic S(..t, ...) syntax
  target_id = 1
  new_title = "Buy oat milk"
  now_iso = "2026-02-01"
  n1 = try (sql.from(tasks)
    |> sql.where { t -> t.task_id == target_id and t.deleted_at == .none }
    |> sql.update { t -> Task(..t, title: new_title, updated_at: now_iso) })
  print("upd1:{n1}")

  t1 = try (sql.from(tasks) |> sql.where { t -> t.task_id == 1 } |> sql.one())
  print("t1:{t1.title}:{t1.created_at}:{t1.updated_at}")

  // 3. Multi-row UPDATE with RETURNING * (skips soft-deleted row)
  done_iso = "2026-02-02"
  updated_rows = try (sql.from(tasks)
    |> sql.where { t -> t.status == "open" and t.deleted_at == .none }
    |> sql.update_returning { t -> Task(..t, status: "done", updated_at: done_iso) })
  if updated_rows.size >= 2 {
    print("upd_ret:{updated_rows.size}:{updated_rows[0].status}:{updated_rows[1].status}")
  }

  t3 = try (sql.from(tasks) |> sql.where { t -> t.task_id == 3 } |> sql.one())
  print("t3_untouched:{t3.status}")

  // 4. Single-column UPSERT (DO NOTHING + DO UPDATE)
  u_ins = try (sql.upsert(
    tasks,
    Task(
      task_id: 1,
      title: "Should not overwrite",
      status: "open",
      deleted_at: .none,
      created_at: "2099-01-01",
      updated_at: "2099-01-01",
    ),
    on_conflict: { t -> t.task_id },
  ) |> sql.do_nothing())
  print("single_dn:{u_ins}")

  // 5. Composite-key UPSERT + partial DO UPDATE + RETURNING (preserves created_at)
  f_initial = Finding(
    household_id: "h1",
    member_id: "m1",
    id: 10,
    summary: "Initial",
    created_at: "2026-01-10",
    updated_at: "2026-01-10",
  )
  saved1 = try (sql.upsert(
    findings,
    f_initial,
    on_conflict: { f -> (f.household_id, f.member_id, f.id) },
  )
    |> sql.do_update { existing, incoming ->
      Finding(..existing, summary: incoming.summary, updated_at: incoming.updated_at)
    }
    |> sql.returning())
  if saved1.size >= 1 {
    print("f1:{saved1.size}:{saved1[0].summary}:{saved1[0].created_at}:{saved1[0].updated_at}")
  }

  f_update = Finding(
    household_id: "h1",
    member_id: "m1",
    id: 10,
    summary: "Revised",
    created_at: "2099-12-31",
    updated_at: "2026-03-01",
  )
  saved2 = try (sql.upsert(
    findings,
    f_update,
    on_conflict: { f -> (f.household_id, f.member_id, f.id) },
  )
    |> sql.do_update { existing, incoming ->
      Finding(..existing, summary: incoming.summary, updated_at: incoming.updated_at)
    }
    |> sql.returning())
  if saved2.size >= 1 {
    print("f2:{saved2.size}:{saved2[0].summary}:{saved2[0].created_at}:{saved2[0].updated_at}")
  }

  // Different composite key inserts a second row
  f_other = Finding(
    household_id: "h1",
    member_id: "m2",
    id: 10,
    summary: "Other member",
    created_at: "2026-03-02",
    updated_at: "2026-03-02",
  )
  exec_n = try (sql.upsert(
    findings,
    f_other,
    on_conflict: { f -> (f.household_id, f.member_id, f.id) },
  )
    |> sql.do_update { existing, incoming ->
      Finding(..existing, summary: incoming.summary, updated_at: incoming.updated_at)
    }
    |> sql.apply())
  all_f = try (sql.from(findings) |> sql.all())
  print("f_count:{exec_n}:{all_f.size}")

  // 6. Composite-key UPSERT + DO NOTHING
  c1 = Cursor(household_id: "h1", member_id: "m1", domain: "mail", token: "tok1")
  c1_dup = Cursor(household_id: "h1", member_id: "m1", domain: "mail", token: "tok2")
  dn1 = try (sql.upsert(cursors, c1, on_conflict: { c -> (c.household_id, c.member_id, c.domain) })
    |> sql.do_nothing())
  dn2 = try (sql.upsert(cursors, c1_dup, on_conflict: { c -> (c.household_id, c.member_id, c.domain) })
    |> sql.do_nothing())
  dn_ret = try (sql.upsert(cursors, c1_dup, on_conflict: { c -> (c.household_id, c.member_id, c.domain) })
    |> sql.returning())
  cur = try (sql.from(cursors) |> sql.one())
  print("cursor:{dn1}:{dn2}:{dn_ret.size}:{cur.token}")

  // 7. `not incoming.<bool_col>` in `do_update` evaluates `incoming` (not `.none` / `false`)
  flags: sql.Table[Flag] = sql.table("flags")
  _ = try sql.insert(flags, Flag(id: 1, active: true))
  flipped = try (sql.upsert(flags, Flag(id: 1, active: true), on_conflict: { fl -> fl.id })
    |> sql.do_update { e, i -> Flag(..e, active: not i.active) }
    |> sql.returning())
  if flipped.size >= 1 {
    print("flipped:{flipped[0].active}")
  }

  .ok(())
}

fn main() <Console, Alloc> {
  sql.memory {
    match run_all() {
      .ok(_) {}
      .err(e) { print("err:{e}") }
    }
  }
}
"#;

    let out = run_eval(source);
    assert_eq!(
        out,
        concat!(
            "ins_ret:1:1:Buy milk\n",
            "upd1:1\n",
            "t1:Buy oat milk:2026-01-01:2026-02-01\n",
            "upd_ret:2:done:done\n",
            "t3_untouched:open\n",
            "single_dn:0\n",
            "f1:1:Initial:2026-01-10:2026-01-10\n",
            "f2:1:Revised:2026-01-10:2026-03-01\n",
            "f_count:1:2\n",
            "cursor:1:0:0:tok1\n",
            "flipped:false\n",
        )
    );

    // Compile-time refusal: zero columns updated
    check_refused(
        r#"
use std.sql
use std.sql (Sql)

struct Item {
  id: Int
  name: str
}

fn bad(items: sql.Table[Item]) -> Result[Nat, sql.Error] <Sql, Alloc> {
  sql.from(items) |> sql.update { x -> Item(..x) }
}

fn main() <Alloc> {
  items: sql.Table[Item] = sql.table("items")
  sql.memory { _ = bad(items) }
}
"#,
        &["at least one column"],
    );

    // Compile-time refusal: non-struct-update body
    check_refused(
        r#"
use std.sql
use std.sql (Sql)

struct Item {
  id: Int
  name: str
}

fn bad(items: sql.Table[Item]) -> Result[Nat, sql.Error] <Sql, Alloc> {
  sql.from(items) |> sql.update { x -> x }
}

fn main() <Alloc> {
  items: sql.Table[Item] = sql.table("items")
  sql.memory { _ = bad(items) }
}
"#,
        &["struct update"],
    );

    // Compile-time refusal: arbitrary function call in do_update
    check_refused(
        r#"
use std.sql
use std.sql (Sql)

struct Item {
  id: Int
  name: str
}

fn tweak(s: str) -> str { s }

fn bad(items: sql.Table[Item], row: Item) -> Result[Nat, sql.Error] <Sql, Alloc> {
  sql.upsert(items, row, on_conflict: { x -> x.id })
    |> sql.do_update { e, i -> Item(..e, name: tweak(i.name)) }
    |> sql.apply()
}

fn main() <Alloc> {
  items: sql.Table[Item] = sql.table("items")
  sql.memory { _ = bad(items, Item(id: 1, name: "a")) }
}
"#,
        &["cannot be lowered"],
    );
}

fn sql_update_upsert_dialect_rendering_sqlite_and_postgres() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct Finding {
  household_id: str
  member_id: str
  id: Int
  summary: str
  created_at: str
  updated_at: str
}

fn capture(dialect: sql.Dialect, body: fn() -> () <Sql>) <Console, Alloc> {
  sql.SqlWrite(
    execute: fn(stmt) {
      r = sql.render_statement(dialect, stmt)
      print("E:{r.sql}|{r.params.size}")
      .ok(0)
    },
    query_write: fn(stmt) {
      r = sql.render_statement(dialect, stmt)
      print("Q:{r.sql}|{r.params.size}")
      .ok([])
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
    body: {
      sql.SqlRo(
        query: fn(stmt) {
          r = sql.render_statement(dialect, stmt)
          print("Q:{r.sql}|{r.params.size}")
          .ok([])
        },
        body: body,
      )
    },
  )
}

fn run_stmts(findings: sql.Table[Finding]) <Sql, Alloc> {
  row = Finding(
    household_id: "h1",
    member_id: "m1",
    id: 7,
    summary: "hello",
    created_at: "2026-01-01",
    updated_at: "2026-01-02",
  )
  new_sum = "updated"
  target_id = 7

  _ = sql.insert_returning(findings, row)
  _ = sql.from(findings)
    |> sql.where { f -> f.id == target_id }
    |> sql.update { f -> Finding(..f, summary: new_sum) }
  _ = sql.from(findings)
    |> sql.where { f -> f.id == target_id }
    |> sql.update_returning { f -> Finding(..f, summary: new_sum) }
  _ = sql.upsert(findings, row, on_conflict: { f -> (f.household_id, f.member_id, f.id) })
    |> sql.do_nothing()
  _ = sql.upsert(findings, row, on_conflict: { f -> (f.household_id, f.member_id, f.id) })
    |> sql.do_update { existing, incoming ->
      Finding(..existing, summary: incoming.summary, updated_at: incoming.updated_at)
    }
    |> sql.returning()
}

fn main() <Console, Alloc> {
  findings: sql.Table[Finding] = sql.table("findings")
  capture(.sqlite) { run_stmts(findings) }
  capture(.postgres) { run_stmts(findings) }
}
"#;

    let out = run_eval(source);
    let expected = concat!(
        "Q:INSERT INTO \"findings\" (\"household_id\", \"member_id\", \"id\", \"summary\", \"created_at\", \"updated_at\") VALUES (?, ?, ?, ?, ?, ?) RETURNING *|6\n",
        "E:UPDATE \"findings\" SET \"summary\" = ? WHERE \"id\" = ?|2\n",
        "Q:UPDATE \"findings\" SET \"summary\" = ? WHERE \"id\" = ? RETURNING *|2\n",
        "E:INSERT INTO \"findings\" (\"household_id\", \"member_id\", \"id\", \"summary\", \"created_at\", \"updated_at\") VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (\"household_id\", \"member_id\", \"id\") DO NOTHING|6\n",
        "Q:INSERT INTO \"findings\" (\"household_id\", \"member_id\", \"id\", \"summary\", \"created_at\", \"updated_at\") VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (\"household_id\", \"member_id\", \"id\") DO UPDATE SET \"summary\" = EXCLUDED.\"summary\", \"updated_at\" = EXCLUDED.\"updated_at\" RETURNING *|6\n",
        "Q:INSERT INTO \"findings\" (\"household_id\", \"member_id\", \"id\", \"summary\", \"created_at\", \"updated_at\") VALUES ($1, $2, $3, $4, $5, $6) RETURNING *|6\n",
        "E:UPDATE \"findings\" SET \"summary\" = $1 WHERE \"id\" = $2|2\n",
        "Q:UPDATE \"findings\" SET \"summary\" = $1 WHERE \"id\" = $2 RETURNING *|2\n",
        "E:INSERT INTO \"findings\" (\"household_id\", \"member_id\", \"id\", \"summary\", \"created_at\", \"updated_at\") VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (\"household_id\", \"member_id\", \"id\") DO NOTHING|6\n",
        "Q:INSERT INTO \"findings\" (\"household_id\", \"member_id\", \"id\", \"summary\", \"created_at\", \"updated_at\") VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (\"household_id\", \"member_id\", \"id\") DO UPDATE SET \"summary\" = EXCLUDED.\"summary\", \"updated_at\" = EXCLUDED.\"updated_at\" RETURNING *|6\n",
    );
    assert_eq!(out, expected);
}

fn sql_update_upsert_btree_index_consistency_and_tx_rollback() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct Task {
  id: Int
  slug: str
  status: str
  priority: Int
}

fn run_all() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  tasks: sql.Table[Task] = sql.table("tasks")
  try sql.create_primary_index(tasks, "pk_tasks") { t -> t.id }
  try sql.create_unique_index(tasks, "idx_slug") { t -> t.slug }
  try sql.create_index(tasks, "idx_status_prio") { t -> (t.status, t.priority) }

  try sql.insert(tasks, Task(id: 1, slug: "alpha", status: "open", priority: 1))
  try sql.insert(tasks, Task(id: 2, slug: "beta", status: "open", priority: 2))

  // Update secondary-indexed columns (`status` and `priority`)
  _ = try (sql.from(tasks)
    |> sql.where { t -> t.id == 1 }
    |> sql.update { t -> Task(..t, status: "done", priority: 9) })

  open_rows = try (sql.from(tasks) |> sql.where { t -> t.status == "open" } |> sql.all())
  done_rows = try (sql.from(tasks) |> sql.where { t -> t.status == "done" and t.priority == 9 } |> sql.all())
  stale_rows = try (sql.from(tasks) |> sql.where { t -> t.status == "open" and t.priority == 1 } |> sql.all())
  if open_rows.size >= 1 and done_rows.size >= 1 {
    print("after_upd:{open_rows.size}:{open_rows[0].id}:{done_rows.size}:{done_rows[0].id}:{stale_rows.size}")
  }

  // Upsert DO UPDATE changing secondary-indexed column
  _ = try (sql.upsert(
    tasks,
    Task(id: 2, slug: "beta", status: "archived", priority: 5),
    on_conflict: { t -> t.id },
  )
    |> sql.do_update { e, i -> Task(..e, status: i.status, priority: i.priority) }
    |> sql.apply())

  open_after = try (sql.from(tasks) |> sql.where { t -> t.status == "open" } |> sql.all())
  arch_after = try (sql.from(tasks) |> sql.where { t -> t.status == "archived" } |> sql.all())
  if arch_after.size >= 1 {
    print("after_ups:{open_after.size}:{arch_after.size}:{arch_after[0].id}")
  }

  // Unique index violation on UPDATE must fail atomically
  dup_res = sql.from(tasks)
    |> sql.where { t -> t.id == 1 }
    |> sql.update { t -> Task(..t, slug: "beta") }
  dup_failed = match dup_res {
    .err(_) { true }
    .ok(_) { false }
  }
  t1_still = try (sql.from(tasks) |> sql.where { t -> t.slug == "alpha" } |> sql.all())
  print("dup_upd:{dup_failed}:{t1_still.size}")

  // Transaction rollback restores rows AND secondary B-tree indexes
  rb: Result[(), sql.Error] = sql.transaction {
    _ = try (sql.from(tasks)
      |> sql.where { t -> t.id == 1 }
      |> sql.update { t -> Task(..t, status: "cancelled", priority: 0) })
    _ = try (sql.upsert(
      tasks,
      Task(id: 2, slug: "beta", status: "cancelled", priority: 0),
      on_conflict: { t -> t.id },
    )
      |> sql.do_update { e, i -> Task(..e, status: i.status, priority: i.priority) }
      |> sql.apply())
    .err(.query("abort"))
  }
  _ = rb

  canc_after = try (sql.from(tasks) |> sql.where { t -> t.status == "cancelled" } |> sql.all())
  done_restored = try (sql.from(tasks) |> sql.where { t -> t.status == "done" and t.priority == 9 } |> sql.all())
  arch_restored = try (sql.from(tasks) |> sql.where { t -> t.status == "archived" and t.priority == 5 } |> sql.all())
  print("after_rb:{canc_after.size}:{done_restored.size}:{arch_restored.size}")
  .ok(())
}

fn main() <Console, Alloc> {
  sql.memory {
    match run_all() {
      .ok(_) {}
      .err(e) { print("err:{e}") }
    }
  }
}
"#;

    let out = run_eval(source);
    assert_eq!(
        out,
        concat!(
            "after_upd:1:2:1:1:0\n",
            "after_ups:0:1:2\n",
            "dup_upd:true:1\n",
            "after_rb:0:1:1\n",
        )
    );
}

fn sql_update_upsert_wal_persistence_crash_recovery_and_checkpoint() {
    let source = r#"
use std.console (Console, print)
use std.fs
use std.list (push)
use std.sql
use std.sql (Sql)

struct Note {
  tenant: str
  id: Int
  tag: str
  body: str
  created_at: str
}

fn session1(notes: sql.Table[Note]) -> Result[(), sql.Error] <Sql, Alloc> {
  try sql.create_primary_index(notes, "pk_notes") { n -> (n.tenant, n.id) }
  try sql.create_index(notes, "idx_tag") { n -> n.tag }

  _ = try sql.insert_returning(
    notes,
    Note(tenant: "t1", id: 1, tag: "draft", body: "v1", created_at: "2026-01-01"),
  )
  _ = try (sql.from(notes)
    |> sql.where { n -> n.tenant == "t1" and n.id == 1 }
    |> sql.update { n -> Note(..n, tag: "live", body: "v2") })

  _ = try (sql.upsert(
    notes,
    Note(tenant: "t1", id: 1, tag: "pinned", body: "v3", created_at: "2099-01-01"),
    on_conflict: { n -> (n.tenant, n.id) },
  )
    |> sql.do_update { e, i -> Note(..e, tag: i.tag, body: i.body) }
    |> sql.returning())

  _ = try (sql.upsert(
    notes,
    Note(tenant: "t1", id: 2, tag: "draft", body: "second", created_at: "2026-01-02"),
    on_conflict: { n -> (n.tenant, n.id) },
  )
    |> sql.do_nothing())
  .ok(())
}

fn inspect(label: str, notes: sql.Table[Note]) -> Result[(), sql.Error] <Sql, Console, Alloc> {
  pinned = try (sql.from(notes) |> sql.where { n -> n.tag == "pinned" } |> sql.all())
  stale = try (sql.from(notes) |> sql.where { n -> n.tag == "draft" } |> sql.all())
  live = try (sql.from(notes) |> sql.where { n -> n.tag == "live" } |> sql.all())
  if pinned.size >= 1 and stale.size >= 1 {
    print("{label}:{pinned.size}:{pinned[0].body}:{pinned[0].created_at}:{stale.size}:{stale[0].id}:{live.size}")
  }
  .ok(())
}

fn main() <Console, Alloc> {
  notes: sql.Table[Note] = sql.table("notes")
  fs.memory([]) {
    // 1. Write updates + upserts to WAL
    _ = sql.open("/app.smdb") { session1(notes) }

    // 2. Append a corrupted/truncated trailing WAL frame to simulate mid-write crash
    match fs.read_all("/app.smdb.wal") {
      .ok(wal) {
        mut corrupted: List[Byte] = []
        loop i in 0..wal.size {
          push(mut corrupted, wal[i])
        }
        // Partial "SMWF" frame header with garbage
        push(mut corrupted, 83)
        push(mut corrupted, 77)
        push(mut corrupted, 87)
        push(mut corrupted, 70)
        push(mut corrupted, 99)
        _ = fs.write_all("/app.smdb.wal", corrupted)
      }
      .err(_) {}
    }

    // 3. Reopen after crash: WAL replay recovers updates/upserts & indexes, ignores corrupt tail
    _ = sql.open("/app.smdb") { inspect("recovered", notes) }

    // 4. Explicit checkpoint + reopen
    _ = sql.checkpoint("/app.smdb")
    _ = sql.open("/app.smdb") { inspect("checkpointed", notes) }
  }
}
"#;

    let out = run_eval(source);
    assert_eq!(
        out,
        concat!(
            "recovered:1:v3:2026-01-01:1:2:0\n",
            "checkpointed:1:v3:2026-01-01:1:2:0\n",
        )
    );
}

fn sql_untouched_table_delete_update_and_select_match_sqlite() {
    let source = r#"
use std.console (Console, print)
use std.fs
use std.sql
use std.sql (Sql)

struct Goal {
  id: Int
  title: str
}

fn check_untouched(tag: str, goals: sql.Table[Goal]) -> Result[(), sql.Error] <Sql, Console, Alloc> {
  d_all = try (sql.from(goals) |> sql.delete())
  d_flt = try (sql.from(goals) |> sql.where { g -> g.id == 42 } |> sql.delete())
  u_cnt = try (sql.from(goals)
    |> sql.where { g -> g.id == 42 }
    |> sql.update { g -> Goal(..g, title: "updated") })
  u_ret = try (sql.from(goals)
    |> sql.where { g -> g.id == 42 }
    |> sql.update_returning { g -> Goal(..g, title: "updated") })
  rows = try (sql.from(goals) |> sql.all())
  one_tag = match sql.from(goals) |> sql.one() {
    .err(.not_found(_)) { "not_found" }
    .err(e) { "other:{e}" }
    .ok(_) { "unexpected_ok" }
  }
  tx_del: Result[Nat, sql.Error] = sql.transaction {
    sql.from(goals) |> sql.where { g -> g.id == 1 } |> sql.delete()
  }
  tx_cnt = try tx_del
  print("{tag}:{d_all}:{d_flt}:{u_cnt}:{u_ret.size}:{rows.size}:{one_tag}:{tx_cnt}")
  .ok(())
}

fn main() <Console, Alloc> {
  goals: sql.Table[Goal] = sql.table("goals")
  sql.memory {
    match check_untouched("mem", goals) {
      .ok(_) {}
      .err(e) { print("mem_err:{e}") }
    }
  }
  fs.memory([]) {
    _ = sql.open("/untouched.smdb") {
      match check_untouched("open", goals) {
        .ok(_) {}
        .err(e) { print("open_err:{e}") }
      }
    }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        concat!(
            "mem:0:0:0:0:0:not_found:0\n",
            "open:0:0:0:0:0:not_found:0\n",
        )
    );
}

fn sql_offset_distinct_and_chained_multi_column_order_by() {
    let source = r#"
use std.console (Console, print)
use std.fs
use std.sql
use std.sql (Sql)

struct Event {
  id: Int
  occurred_at: Int
  group: str
  note: Option[str]
}

struct GroupOnly {
  group: str
}

struct NoteOnly {
  note: Option[str]
}

fn seed(events: sql.Table[Event]) -> Result[(), sql.Error] <Sql, Alloc> {
  try sql.insert(events, Event(id: 3, occurred_at: 100, group: "b", note: .some("x")))
  try sql.insert(events, Event(id: 1, occurred_at: 200, group: "a", note: .none))
  try sql.insert(events, Event(id: 4, occurred_at: 200, group: "a", note: .some("y")))
  try sql.insert(events, Event(id: 2, occurred_at: 100, group: "b", note: .none))
  try sql.insert(events, Event(id: 5, occurred_at: 300, group: "c", note: .some("x")))
  .ok(())
}

fn run_checks(tag: str, events: sql.Table[Event]) -> Result[(), sql.Error] <Sql, Console, Alloc> {
  // Chained multi-column order_by with mixed directions: occurred_at DESC, id ASC
  mixed = try (sql.from(events)
    |> sql.order_by(.desc) { e -> e.occurred_at }
    |> sql.order_by(.asc) { e -> e.id }
    |> sql.all())
  if mixed.size >= 5 {
    print("{tag}_mixed:{mixed[0].id},{mixed[1].id},{mixed[2].id},{mixed[3].id},{mixed[4].id}")
  }

  // Offset + Limit pagination over chained order_by
  page = try (sql.from(events)
    |> sql.order_by(.desc) { e -> e.occurred_at }
    |> sql.order_by(.asc) { e -> e.id }
    |> sql.offset(1)
    |> sql.limit(2)
    |> sql.all())
  if page.size >= 2 {
    print("{tag}_page:{page.size}:{page[0].id},{page[1].id}")
  }

  // Offset without limit
  tail = try (sql.from(events)
    |> sql.order_by(.asc) { e -> e.id }
    |> sql.offset(3)
    |> sql.all())
  if tail.size >= 2 {
    print("{tag}_tail:{tail.size}:{tail[0].id},{tail[1].id}")
  }

  // Offset past end
  past = try (sql.from(events)
    |> sql.order_by(.asc) { e -> e.id }
    |> sql.offset(99)
    |> sql.all())
  print("{tag}_past:{past.size}")

  // Distinct over projected column + order_by + offset + limit
  groups = try (sql.from(events)
    |> sql.order_by(.asc) { e -> e.group }
    |> sql.select { e -> GroupOnly(group: e.group) }
    |> sql.distinct()
    |> sql.offset(1)
    |> sql.limit(2)
    |> sql.all())
  if groups.size >= 2 {
    print("{tag}_groups:{groups.size}:{groups[0].group},{groups[1].group}")
  }

  // Distinct treats multiple NULL (.none) values as equal
  notes = try (sql.from(events)
    |> sql.order_by(.asc) { e -> e.id }
    |> sql.select { e -> NoteOnly(note: e.note) }
    |> sql.distinct()
    |> sql.all())
  print("{tag}_notes:{notes.size}")

  // Same-direction composite order_by + offset + limit
  same_dir = try (sql.from(events)
    |> sql.order_by(.asc) { e -> e.group }
    |> sql.order_by(.asc) { e -> e.id }
    |> sql.offset(1)
    |> sql.limit(2)
    |> sql.all())
  if same_dir.size >= 2 {
    print("{tag}_same:{same_dir[0].id},{same_dir[1].id}")
  }
  .ok(())
}

fn main() <Console, Alloc> {
  events: sql.Table[Event] = sql.table("events")

  // 1. Full scan in memory
  sql.memory {
    _ = seed(events)
    _ = run_checks("mem_scan", events)
  }

  // 2. Indexed scan in memory (composite index on (group, id) + index on id)
  sql.memory {
    _ = sql.create_primary_index(events, "pk_events") { e -> e.id }
    _ = sql.create_index(events, "idx_group_id") { e -> (e.group, e.id) }
    _ = seed(events)
    _ = run_checks("mem_idx", events)
  }

  // 3. Persistent sql.open across reopen
  fs.memory([]) {
    _ = sql.open("/events.smdb") {
      _ = sql.create_index(events, "idx_group_id") { e -> (e.group, e.id) }
      _ = seed(events)
    }
    _ = sql.open("/events.smdb") {
      _ = run_checks("open_idx", events)
    }
  }
}
"#;
    let out = run_eval(source);
    let expected_block = |tag: &str| {
        format!(
            "{tag}_mixed:5,1,4,2,3\n\
             {tag}_page:2:1,4\n\
             {tag}_tail:2:4,5\n\
             {tag}_past:0\n\
             {tag}_groups:2:b,c\n\
             {tag}_notes:3\n\
             {tag}_same:4,2\n"
        )
    };
    let expected = format!(
        "{}{}{}",
        expected_block("mem_scan"),
        expected_block("mem_idx"),
        expected_block("open_idx"),
    );
    assert_eq!(out, expected);
}

fn sql_where_in_list_like_coalesce_and_compile_time_refusals() {
    let source = r#"
use std.console (Console, print)
use std.fs
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
  status: str
  nickname: Option[str]
}

fn seed(users: sql.Table[User]) -> Result[(), sql.Error] <Sql, Alloc> {
  try sql.insert(users, User(id: 1, name: "Alice", status: "active", nickname: .some("ally")))
  try sql.insert(users, User(id: 2, name: "ALBERTO", status: "pending", nickname: .none))
  try sql.insert(users, User(id: 3, name: "Bob", status: "archived", nickname: .some("bobby")))
  try sql.insert(users, User(id: 4, name: "café", status: "active", nickname: .none))
  .ok(())
}

fn main() <Console, Alloc> {
  users: sql.Table[User] = sql.table("users")
  wanted: List[str] = ["active", "pending"]
  empty_statuses: List[str] = []
  pat = "al%"
  fallback = "anon"

  sql.memory {
    _ = seed(users)

    // in_list non-empty variable
    in_nonempty = sql.from(users)
      |> sql.where { u -> sql.in_list(u.status, wanted) }
      |> sql.order_by(.asc) { u -> u.id }
      |> sql.all() ?? []
    if in_nonempty.size >= 3 {
      print("in_nonempty:{in_nonempty.size}:{in_nonempty[0].id},{in_nonempty[1].id},{in_nonempty[2].id}")
    }

    // in_list empty variable -> false (0 rows)
    in_empty_var = sql.from(users)
      |> sql.where { u -> sql.in_list(u.status, empty_statuses) }
      |> sql.all() ?? []
    print("in_empty_var:{in_empty_var.size}")

    // in_list empty literal -> false (0 rows)
    in_empty_lit = sql.from(users)
      |> sql.where { u -> sql.in_list(u.id, []) }
      |> sql.all() ?? []
    print("in_empty_lit:{in_empty_lit.size}")

    // like with % and ASCII case-insensitivity
    like_pct = sql.from(users)
      |> sql.where { u -> sql.like(u.name, pat) }
      |> sql.order_by(.asc) { u -> u.id }
      |> sql.all() ?? []
    if like_pct.size >= 2 {
      print("like_pct:{like_pct.size}:{like_pct[0].id},{like_pct[1].id}")
    }

    // like with _ single Unicode char wildcard (matches "café" with 4 chars)
    like_under = sql.from(users)
      |> sql.where { u -> sql.like(u.name, "caf_") }
      |> sql.all() ?? []
    if like_under.size >= 1 {
      print("like_under:{like_under.size}:{like_under[0].id}")
    }

    // like with exact length mismatch
    like_miss = sql.from(users)
      |> sql.where { u -> sql.like(u.name, "caf__") }
      |> sql.all() ?? []
    print("like_miss:{like_miss.size}")

    // coalesce: .none -> fallback, .some(v) -> v
    coal_none = sql.from(users)
      |> sql.where { u -> sql.coalesce(u.nickname, fallback) == "anon" }
      |> sql.order_by(.asc) { u -> u.id }
      |> sql.all() ?? []
    if coal_none.size >= 2 {
      print("coal_none:{coal_none.size}:{coal_none[0].id},{coal_none[1].id}")
    }

    coal_some = sql.from(users)
      |> sql.where { u -> sql.like(sql.coalesce(u.nickname, "anon"), "al%") }
      |> sql.all() ?? []
    if coal_some.size >= 1 {
      print("coal_some:{coal_some.size}:{coal_some[0].id}")
    }
  }

  // WAL persistence of DELETE/UPDATE using in_list, like, and coalesce
  fs.memory([]) {
    _ = sql.open("/where_ops.smdb") {
      _ = seed(users)
      _ = sql.from(users)
        |> sql.where { u -> sql.in_list(u.status, ["archived"]) }
        |> sql.delete()
      _ = sql.from(users)
        |> sql.where { u -> sql.like(u.name, "al%") and sql.coalesce(u.nickname, "anon") == "anon" }
        |> sql.update { u -> User(..u, status: "verified") }
    }
    _ = sql.open("/where_ops.smdb") {
      rem = sql.from(users) |> sql.order_by(.asc) { u -> u.id } |> sql.all() ?? []
      if rem.size >= 3 {
        print("wal:{rem.size}:{rem[0].id}:{rem[1].id}:{rem[1].status}:{rem[2].id}")
      }
    }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        concat!(
            "in_nonempty:3:1,2,4\n",
            "in_empty_var:0\n",
            "in_empty_lit:0\n",
            "like_pct:2:1,2\n",
            "like_under:1:4\n",
            "like_miss:0\n",
            "coal_none:2:2,4\n",
            "coal_some:1:1\n",
            "wal:3:1:2:verified:4\n",
        )
    );

    // Compile-time refusals
    let bad_in_type = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
}

fn f(users: sql.Table[User]) -> Result[List[User], sql.Error] <Sql, Alloc> {
  sql.from(users) |> sql.where { u -> sql.in_list(u.id, ["a", "b"]) } |> sql.all()
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = f(t) }
}
"#;
    check_refused(bad_in_type, &[]);

    let bad_like_type = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
}

fn f(users: sql.Table[User]) -> Result[List[User], sql.Error] <Sql, Alloc> {
  sql.from(users) |> sql.where { u -> sql.like(u.id, "1%") } |> sql.all()
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = f(t) }
}
"#;
    check_refused(bad_like_type, &[]);

    let bad_coalesce_type = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
}

fn f(users: sql.Table[User]) -> Result[List[User], sql.Error] <Sql, Alloc> {
  sql.from(users) |> sql.where { u -> sql.coalesce(u.id, 0) == 0 } |> sql.all()
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = f(t) }
}
"#;
    check_refused(bad_coalesce_type, &[]);

    let bad_in_param_ref = r#"
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
}

fn f(users: sql.Table[User]) -> Result[List[User], sql.Error] <Sql, Alloc> {
  sql.from(users) |> sql.where { u -> sql.in_list(u.id, [u.id]) } |> sql.all()
}

fn main() <Alloc> {
  t: sql.Table[User] = sql.table("users")
  sql.memory { _ = f(t) }
}
"#;
    check_refused(bad_in_param_ref, &["in_list"]);
}

fn sql_typed_select_projection_and_dialect_rendering() {
    let source = r#"
use std.console (Console, print)
use std.sql

struct Article {
  id: Int
  name: str
  dept: str
  created_at: Int
  body: str
  nickname: Option[str]
}

struct Summary {
  id: Int
  title: str
}

struct DeptOnly {
  dept: str
}

fn main() <Console, Alloc> {
  articles: sql.Table[Article] = sql.table("articles")

  // 1. Typed projection in sql.memory: order_by before and after select + one()
  sql.memory {
    _ = sql.insert(articles, Article(id: 1, name: "Beta", dept: "eng", created_at: 20, body: "huge1", nickname: .none))
    _ = sql.insert(articles, Article(id: 2, name: "Alpha", dept: "eng", created_at: 30, body: "huge2", nickname: .some("a")))
    _ = sql.insert(articles, Article(id: 3, name: "Gamma", dept: "ops", created_at: 10, body: "huge3", nickname: .none))

    // Order by non-projected column `created_at` before select
    by_created = sql.from(articles)
      |> sql.order_by(.desc) { a -> a.created_at }
      |> sql.select { a -> Summary(id: a.id, title: a.name) }
      |> sql.all() ?? []
    if by_created.size >= 2 {
      print("by_created:{by_created.size}:{by_created[0].id}:{by_created[0].title}:{by_created[1].id}:{by_created[1].title}")
    }

    // Order by aliased projected field `title` after select
    by_title = sql.from(articles)
      |> sql.select { a -> Summary(id: a.id, title: a.name) }
      |> sql.order_by(.asc) { s -> s.title }
      |> sql.all() ?? []
    if by_title.size >= 3 {
      print("by_title:{by_title[0].title},{by_title[1].title},{by_title[2].title}")
    }

    // sql.one() decoding directly into Summary
    one_res = sql.from(articles)
      |> sql.where { a -> a.id == 3 }
      |> sql.select { a -> Summary(id: a.id, title: a.name) }
      |> sql.one()
    match one_res {
      .ok(s) { print("one:{s.id}:{s.title}") }
      .err(e) { print("one_err:{e}") }
    }

    // select + distinct collapses rows that share projected columns
    depts = sql.from(articles)
      |> sql.select { a -> DeptOnly(dept: a.dept) }
      |> sql.distinct()
      |> sql.all() ?? []
    if depts.size >= 2 {
      print("depts:{depts.size}:{depts[0].dept},{depts[1].dept}")
    }
  }

  // 2. Dialect rendering parity: SQLite (?) vs PostgreSQL ($1, $2, ...)
  depts_filter: List[str] = ["eng", "ops"]
  target_nick = "anon"
  q_full = sql.from(articles)
    |> sql.where { a -> sql.in_list(a.dept, depts_filter) and sql.like(a.name, "a%") and sql.coalesce(a.nickname, "anon") == target_nick }
    |> sql.select { a -> Summary(id: a.id, title: a.name) }
    |> sql.distinct()
    |> sql.order_by(.desc) { a -> a.id }
    |> sql.order_by(.asc) { a -> a.title }
    |> sql.limit(10)
    |> sql.offset(5)

  sq_full = sql.render_query_sqlite(q_full)
  pg_full = sql.render_query_postgres(q_full)
  print("sq_full:{sq_full.params.size}:{sq_full.sql}")
  print("pg_full:{pg_full.params.size}:{pg_full.sql}")

  // OFFSET without LIMIT: SQLite emits LIMIT -1 OFFSET n, Postgres emits OFFSET n
  q_off = sql.from(articles) |> sql.offset(3)
  sq_off = sql.render_query_sqlite(q_off)
  pg_off = sql.render_query_postgres(q_off)
  print("sq_off:{sq_off.sql}")
  print("pg_off:{pg_off.sql}")

  // Empty IN list renders as 1 = 0 with 0 params
  q_empty_in = sql.from(articles) |> sql.where { a -> sql.in_list(a.id, []) }
  sq_empty = sql.render_query_sqlite(q_empty_in)
  pg_empty = sql.render_query_postgres(q_empty_in)
  print("sq_empty:{sq_empty.params.size}:{sq_empty.sql}")
  print("pg_empty:{pg_empty.params.size}:{pg_empty.sql}")
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        concat!(
            "by_created:3:2:Alpha:1:Beta\n",
            "by_title:Alpha,Beta,Gamma\n",
            "one:3:Gamma\n",
            "depts:2:eng,ops\n",
            "sq_full:5:SELECT DISTINCT \"id\", \"name\" AS \"title\" FROM \"articles\" WHERE ((\"dept\" IN (?, ?) AND \"name\" LIKE ?) AND COALESCE(\"nickname\", ?) = ?) ORDER BY \"id\" DESC, \"title\" ASC LIMIT 10 OFFSET 5\n",
            "pg_full:5:SELECT DISTINCT \"id\", \"name\" AS \"title\" FROM \"articles\" WHERE ((\"dept\" IN ($1, $2) AND \"name\" LIKE $3) AND COALESCE(\"nickname\", $4) = $5) ORDER BY \"id\" DESC, \"title\" ASC LIMIT 10 OFFSET 5\n",
            "sq_off:SELECT * FROM \"articles\" LIMIT -1 OFFSET 3\n",
            "pg_off:SELECT * FROM \"articles\" OFFSET 3\n",
            "sq_empty:0:SELECT * FROM \"articles\" WHERE 1 = 0\n",
            "pg_empty:0:SELECT * FROM \"articles\" WHERE 1 = 0\n",
        )
    );

    // Compile-time refusals for sql.select
    let bad_select_not_struct = r#"
use std.sql
use std.sql (Sql)

struct Article {
  id: Int
  name: str
}

fn f(articles: sql.Table[Article]) -> sql.Query[Int] <Alloc> {
  sql.from(articles) |> sql.select { a -> a.id }
}

fn main() <Alloc> {
  t: sql.Table[Article] = sql.table("articles")
  _ = f(t)
}
"#;
    check_refused(bad_select_not_struct, &["sql.select"]);

    let bad_select_const_field = r#"
use std.sql

struct Article {
  id: Int
  name: str
}

struct Summary {
  id: Int
  title: str
}

fn f(articles: sql.Table[Article]) -> sql.Query[Summary] <Alloc> {
  sql.from(articles) |> sql.select { a -> Summary(id: a.id, title: "const") }
}

fn main() <Alloc> {
  t: sql.Table[Article] = sql.table("articles")
  _ = f(t)
}
"#;
    check_refused(bad_select_const_field, &["sql.select"]);

    let bad_select_unknown_col = r#"
use std.sql

struct Article {
  id: Int
  name: str
}

struct Summary {
  id: Int
  title: str
}

fn f(articles: sql.Table[Article]) -> sql.Query[Summary] <Alloc> {
  sql.from(articles) |> sql.select { a -> Summary(id: a.id, title: a.missing) }
}

fn main() <Alloc> {
  t: sql.Table[Article] = sql.table("articles")
  _ = f(t)
}
"#;
    check_refused(bad_select_unknown_col, &["missing"]);
}

fn sql_scalar_aggregates_count_sum_min_and_null_empty_semantics() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.sql (Sql)

struct Ledger {
  id: Int
  category: str
  amount: Int
  bonus: Option[Int]
}

struct CatOnly {
  category: str
}

fn show_nat(tag: str, res: Result[Nat, sql.Error]) <Console, Alloc> {
  match res {
    .ok(n) { print("{tag}:ok:{n}") }
    .err(e) { print("{tag}:err:{e}") }
  }
}

fn show_opt_int(tag: str, res: Result[Option[Int], sql.Error]) <Console, Alloc> {
  match res {
    .ok(.none) { print("{tag}:none") }
    .ok(.some(v)) { print("{tag}:some:{v}") }
    .err(e) { print("{tag}:err:{e}") }
  }
}

fn show_opt_opt_int(tag: str, res: Result[Option[Option[Int]], sql.Error]) <Console, Alloc> {
  match res {
    .ok(.none) { print("{tag}:none") }
    .ok(.some(.none)) { print("{tag}:some_none") }
    .ok(.some(.some(v))) { print("{tag}:some:{v}") }
    .err(e) { print("{tag}:err:{e}") }
  }
}

fn run_agg_suite(prefix: str) <Sql, Console, Alloc> {
  ledger: sql.Table[Ledger] = sql.table("ledger")

  // Untouched table semantics
  show_nat("{prefix}_untouched_count", sql.from(ledger) |> sql.count())
  show_opt_int("{prefix}_untouched_sum", sql.from(ledger) |> sql.sum { r -> r.amount })
  show_opt_int("{prefix}_untouched_min", sql.from(ledger) |> sql.min { r -> r.amount })

  _ = sql.insert(ledger, Ledger(id: 1, category: "food", amount: 50, bonus: .some(10)))
  _ = sql.insert(ledger, Ledger(id: 2, category: "food", amount: -15, bonus: .none))
  _ = sql.insert(ledger, Ledger(id: 3, category: "rent", amount: 1200, bonus: .some(25)))
  _ = sql.insert(ledger, Ledger(id: 4, category: "misc", amount: 0, bonus: .none))
  _ = sql.insert(ledger, Ledger(id: 5, category: "misc", amount: 5, bonus: .none))

  show_nat("{prefix}_all_count", sql.from(ledger) |> sql.count())
  show_nat("{prefix}_food_count", sql.from(ledger) |> sql.where { r -> r.category == "food" } |> sql.count())
  show_nat(
    "{prefix}_distinct_cats",
    sql.from(ledger) |> sql.select { r -> CatOnly(category: r.category) } |> sql.distinct() |> sql.count(),
  )
  show_opt_int("{prefix}_all_sum", sql.from(ledger) |> sql.sum { r -> r.amount })
  show_opt_int("{prefix}_food_sum", sql.from(ledger) |> sql.where { r -> r.category == "food" } |> sql.sum { r -> r.amount })
  show_opt_int("{prefix}_all_min", sql.from(ledger) |> sql.min { r -> r.amount })
  show_opt_int("{prefix}_rent_min", sql.from(ledger) |> sql.where { r -> r.category == "rent" } |> sql.min { r -> r.amount })

  // Nullable column with mixed NULL / non-NULL vs all-NULL subset
  show_opt_opt_int("{prefix}_bonus_sum", sql.from(ledger) |> sql.sum { r -> r.bonus })
  show_opt_opt_int("{prefix}_bonus_min", sql.from(ledger) |> sql.min { r -> r.bonus })
  show_opt_opt_int(
    "{prefix}_misc_bonus_sum",
    sql.from(ledger) |> sql.where { r -> r.category == "misc" } |> sql.sum { r -> r.bonus },
  )
  show_opt_opt_int(
    "{prefix}_misc_bonus_min",
    sql.from(ledger) |> sql.where { r -> r.category == "misc" } |> sql.min { r -> r.bonus },
  )

  // Empty after delete
  _ = sql.from(ledger) |> sql.delete()
  show_nat("{prefix}_empty_count", sql.from(ledger) |> sql.count())
  show_opt_int("{prefix}_empty_sum", sql.from(ledger) |> sql.sum { r -> r.amount })
  show_opt_int("{prefix}_empty_min", sql.from(ledger) |> sql.min { r -> r.amount })
}

fn capture_render(dialect: sql.Dialect, body: fn() -> () <Sql>) -> (str, Nat) <Alloc> {
  mut last_sql = ""
  mut last_params: Nat = 0
  sql.SqlWrite(
    execute: fn(_) { .ok(0) },
    query_write: fn(_) { .ok([]) },
    begin: { .ok(sql.make_tx(1)) },
    commit: fn(tx) {
      _ = sql.release_tx(take tx)
      .ok(())
    },
    rollback: fn(tx) {
      _ = sql.release_tx(take tx)
      .ok(())
    },
    body: {
      sql.SqlRo(
        query: fn(stmt) {
          r = match dialect {
            .sqlite { sql.render_sqlite(stmt) }
            .postgres { sql.render_postgres(stmt) }
          }
          last_sql = r.sql
          last_params = r.params.size
          .ok([])
        },
        body: body,
      )
    },
  )
  (last_sql, last_params)
}

fn main() <Console, Alloc> {
  sql.memory {
    run_agg_suite("mem")
  }
  fs_memory([]) {
    _ = sql.open("/agg.db") {
      run_agg_suite("open")
    }
  }

  ledger: sql.Table[Ledger] = sql.table("ledger")
  cat = "food"
  (sq_cnt, sq_cnt_p) = capture_render(.sqlite) {
    _ = sql.from(ledger) |> sql.where { r -> r.category == cat } |> sql.count()
  }
  (pg_cnt, pg_cnt_p) = capture_render(.postgres) {
    _ = sql.from(ledger) |> sql.where { r -> r.category == cat } |> sql.count()
  }
  (sq_dcnt, _) = capture_render(.sqlite) {
    _ = sql.from(ledger) |> sql.select { r -> CatOnly(category: r.category) } |> sql.distinct() |> sql.count()
  }
  (pg_dcnt, _) = capture_render(.postgres) {
    _ = sql.from(ledger) |> sql.select { r -> CatOnly(category: r.category) } |> sql.distinct() |> sql.count()
  }
  (sq_sum, sq_sum_p) = capture_render(.sqlite) {
    _ = sql.from(ledger) |> sql.where { r -> r.category == cat } |> sql.sum { r -> r.amount }
  }
  (pg_sum, pg_sum_p) = capture_render(.postgres) {
    _ = sql.from(ledger) |> sql.where { r -> r.category == cat } |> sql.sum { r -> r.amount }
  }
  (sq_min, sq_min_p) = capture_render(.sqlite) {
    _ = sql.from(ledger) |> sql.where { r -> r.category == cat } |> sql.min { r -> r.amount }
  }
  (pg_min, pg_min_p) = capture_render(.postgres) {
    _ = sql.from(ledger) |> sql.where { r -> r.category == cat } |> sql.min { r -> r.amount }
  }
  print("sq_cnt:{sq_cnt_p}:{sq_cnt}")
  print("pg_cnt:{pg_cnt_p}:{pg_cnt}")
  print("sq_dcnt:{sq_dcnt}")
  print("pg_dcnt:{pg_dcnt}")
  print("sq_sum:{sq_sum_p}:{sq_sum}")
  print("pg_sum:{pg_sum_p}:{pg_sum}")
  print("sq_min:{sq_min_p}:{sq_min}")
  print("pg_min:{pg_min_p}:{pg_min}")
}
"#;
    let out = run_eval(source);
    let expected_suite = |p: &str| {
        format!(
            concat!(
                "{p}_untouched_count:ok:0\n",
                "{p}_untouched_sum:none\n",
                "{p}_untouched_min:none\n",
                "{p}_all_count:ok:5\n",
                "{p}_food_count:ok:2\n",
                "{p}_distinct_cats:ok:3\n",
                "{p}_all_sum:some:1240\n",
                "{p}_food_sum:some:35\n",
                "{p}_all_min:some:-15\n",
                "{p}_rent_min:some:1200\n",
                "{p}_bonus_sum:some:35\n",
                "{p}_bonus_min:some:10\n",
                "{p}_misc_bonus_sum:none\n",
                "{p}_misc_bonus_min:none\n",
                "{p}_empty_count:ok:0\n",
                "{p}_empty_sum:none\n",
                "{p}_empty_min:none\n",
            ),
            p = p
        )
    };
    let expected = format!(
        "{}{}{}",
        expected_suite("mem"),
        expected_suite("open"),
        concat!(
            "sq_cnt:1:SELECT COUNT(*) FROM \"ledger\" WHERE \"category\" = ?\n",
            "pg_cnt:1:SELECT COUNT(*) FROM \"ledger\" WHERE \"category\" = $1\n",
            "sq_dcnt:SELECT COUNT(*) FROM (SELECT DISTINCT \"category\" FROM \"ledger\") AS \"_distinct\"\n",
            "pg_dcnt:SELECT COUNT(*) FROM (SELECT DISTINCT \"category\" FROM \"ledger\") AS \"_distinct\"\n",
            "sq_sum:1:SELECT SUM(\"amount\") FROM \"ledger\" WHERE \"category\" = ?\n",
            "pg_sum:1:SELECT SUM(\"amount\") FROM \"ledger\" WHERE \"category\" = $1\n",
            "sq_min:1:SELECT MIN(\"amount\") FROM \"ledger\" WHERE \"category\" = ?\n",
            "pg_min:1:SELECT MIN(\"amount\") FROM \"ledger\" WHERE \"category\" = $1\n",
        )
    );
    assert_eq!(out, expected);
}

fn sql_group_by_having_select_group_and_dialect_rendering() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.sql (Sql)

struct Expense {
  id: Int
  household_id: str
  category: str
  year: Int
  amount: Int
  tip: Option[Int]
}

struct CategoryTotal {
  category: str
  n: Nat
  total: Int
  lo: Int
  hi: Int
}

struct HouseholdCatTotal {
  household_id: str
  category: str
  n: Nat
  total: Int
  tip_sum: Option[Int]
}

struct NullableBucket {
  tip: Option[Int]
  n: Nat
  total: Int
}

fn run_group_suite(prefix: str) <Sql, Console, Alloc> {
  expenses: sql.Table[Expense] = sql.table("expenses")

  // Empty / untouched table returns empty list
  match (sql.from(expenses)
    |> sql.group_by { e -> e.category }
    |> sql.select_group { e -> CategoryTotal(category: e.category, n: sql.agg_count(), total: sql.agg_sum(e.amount), lo: sql.agg_min(e.amount), hi: sql.agg_max(e.amount)) }
    |> sql.all()) {
    .ok(xs) { print("{prefix}_empty:{xs.size}") }
    .err(e) { print("{prefix}_empty:err:{e}") }
  }

  _ = sql.insert(expenses, Expense(id: 1, household_id: "h1", category: "food", year: 2026, amount: 40, tip: .some(5)))
  _ = sql.insert(expenses, Expense(id: 2, household_id: "h1", category: "food", year: 2026, amount: 60, tip: .none))
  _ = sql.insert(expenses, Expense(id: 3, household_id: "h1", category: "rent", year: 2026, amount: 1000, tip: .none))
  _ = sql.insert(expenses, Expense(id: 4, household_id: "h2", category: "food", year: 2026, amount: 25, tip: .some(3)))
  _ = sql.insert(expenses, Expense(id: 5, household_id: "h2", category: "food", year: 2026, amount: 75, tip: .some(7)))
  _ = sql.insert(expenses, Expense(id: 6, household_id: "h1", category: "food", year: 2025, amount: 999, tip: .some(99)))

  // Single-key GROUP BY + WHERE + HAVING + ORDER BY
  min_total = 150
  match (sql.from(expenses)
    |> sql.where { e -> e.year == 2026 }
    |> sql.group_by { e -> e.category }
    |> sql.having { g -> sql.agg_count() > 1 and sql.agg_sum(g.amount) >= min_total }
    |> sql.select_group { e -> CategoryTotal(category: e.category, n: sql.agg_count(), total: sql.agg_sum(e.amount), lo: sql.agg_min(e.amount), hi: sql.agg_max(e.amount)) }
    |> sql.order_by(.desc) { g -> g.total }
    |> sql.all()) {
    .ok(xs) {
      print("{prefix}_single:{xs.size}")
      loop i in 0..xs.size {
        print("{prefix}_s:{xs[i].category}:{xs[i].n}:{xs[i].total}:{xs[i].lo}:{xs[i].hi}")
      }
    }
    .err(e) { print("{prefix}_single:err:{e}") }
  }

  // Composite multi-key GROUP BY + ORDER BY + LIMIT + OFFSET + nullable aggregate
  match (sql.from(expenses)
    |> sql.where { e -> e.year == 2026 }
    |> sql.group_by { e -> (e.household_id, e.category) }
    |> sql.select_group { e -> HouseholdCatTotal(household_id: e.household_id, category: e.category, n: sql.agg_count(), total: sql.agg_sum(e.amount), tip_sum: sql.agg_sum(e.tip)) }
    |> sql.order_by(.asc) { g -> g.household_id }
    |> sql.order_by(.asc) { g -> g.category }
    |> sql.all()) {
    .ok(xs) {
      print("{prefix}_multi:{xs.size}")
      loop i in 0..xs.size {
        ts = match xs[i].tip_sum {
          .some(v) { "{v}" }
          .none { "none" }
        }
        print("{prefix}_m:{xs[i].household_id}:{xs[i].category}:{xs[i].n}:{xs[i].total}:{ts}")
      }
    }
    .err(e) { print("{prefix}_multi:err:{e}") }
  }

  // Chained LIMIT + OFFSET on grouped query + count() over grouped query
  grouped_q = sql.from(expenses)
    |> sql.where { e -> e.year == 2026 }
    |> sql.group_by { e -> (e.household_id, e.category) }
    |> sql.select_group { e -> HouseholdCatTotal(household_id: e.household_id, category: e.category, n: sql.agg_count(), total: sql.agg_sum(e.amount), tip_sum: sql.agg_sum(e.tip)) }
    |> sql.order_by(.asc) { g -> g.household_id }
    |> sql.order_by(.asc) { g -> g.category }
  match (grouped_q |> sql.limit(1) |> sql.offset(1) |> sql.all()) {
    .ok(xs) {
      if xs.size == 1 {
        print("{prefix}_page:{xs[0].household_id}:{xs[0].category}:{xs[0].total}")
      } else {
        print("{prefix}_page:bad:{xs.size}")
      }
    }
    .err(e) { print("{prefix}_page:err:{e}") }
  }
  match (grouped_q |> sql.count()) {
    .ok(n) { print("{prefix}_gcount:{n}") }
    .err(e) { print("{prefix}_gcount:err:{e}") }
  }

  // NULL grouping keys group together
  match (sql.from(expenses)
    |> sql.where { e -> e.year == 2026 }
    |> sql.group_by { e -> e.tip }
    |> sql.having { g -> g.tip == .none }
    |> sql.select_group { e -> NullableBucket(tip: e.tip, n: sql.agg_count(), total: sql.agg_sum(e.amount)) }
    |> sql.all()) {
    .ok(xs) {
      if xs.size == 1 {
        print("{prefix}_nullgrp:{xs[0].n}:{xs[0].total}")
      } else {
        print("{prefix}_nullgrp:bad:{xs.size}")
      }
    }
    .err(e) { print("{prefix}_nullgrp:err:{e}") }
  }
}

fn main() <Console, Alloc> {
  sql.memory {
    run_group_suite("mem")
  }
  fs_memory([]) {
    _ = sql.open("/grp.db") {
      run_group_suite("open")
    }
  }

  // Dialect rendering parity: SQLite `?` vs PostgreSQL `$1, $2, ...`
  expenses: sql.Table[Expense] = sql.table("expenses")
  target_year = 2026
  min_total = 150
  q = sql.from(expenses)
    |> sql.where { e -> e.year == target_year }
    |> sql.group_by { e -> (e.household_id, e.category) }
    |> sql.having { g -> sql.agg_count() > 1 and sql.agg_sum(g.amount) >= min_total }
    |> sql.select_group { e -> CategoryTotal(category: e.category, n: sql.agg_count(), total: sql.agg_sum(e.amount), lo: sql.agg_min(e.amount), hi: sql.agg_max(e.amount)) }
    |> sql.order_by(.desc) { g -> g.total }
    |> sql.limit(5)
    |> sql.offset(1)

  sq = sql.render_query_sqlite(q)
  pg = sql.render_query_postgres(q)
  print("sq:{sq.params.size}:{sq.sql}")
  print("pg:{pg.params.size}:{pg.sql}")
}
"#;
    let out = run_eval(source);
    let expected_suite = |p: &str| {
        format!(
            concat!(
                "{p}_empty:0\n",
                "{p}_single:1\n",
                "{p}_s:food:4:200:25:75\n",
                "{p}_multi:3\n",
                "{p}_m:h1:food:2:100:5\n",
                "{p}_m:h1:rent:1:1000:none\n",
                "{p}_m:h2:food:2:100:10\n",
                "{p}_page:h1:rent:1000\n",
                "{p}_gcount:3\n",
                "{p}_nullgrp:2:1060\n",
            ),
            p = p
        )
    };
    let expected = format!(
        "{}{}{}",
        expected_suite("mem"),
        expected_suite("open"),
        concat!(
            "sq:2:SELECT \"category\", COUNT(*) AS \"n\", SUM(\"amount\") AS \"total\", MIN(\"amount\") AS \"lo\", MAX(\"amount\") AS \"hi\" FROM \"expenses\" WHERE \"year\" = ? GROUP BY \"household_id\", \"category\" HAVING (COUNT(*) > 1 AND SUM(\"amount\") >= ?) ORDER BY \"total\" DESC LIMIT 5 OFFSET 1\n",
            "pg:2:SELECT \"category\", COUNT(*) AS \"n\", SUM(\"amount\") AS \"total\", MIN(\"amount\") AS \"lo\", MAX(\"amount\") AS \"hi\" FROM \"expenses\" WHERE \"year\" = $1 GROUP BY \"household_id\", \"category\" HAVING (COUNT(*) > 1 AND SUM(\"amount\") >= $2) ORDER BY \"total\" DESC LIMIT 5 OFFSET 1\n",
        )
    );
    assert_eq!(out, expected);
}

fn sql_aggregates_and_group_by_compile_time_refusals() {
    let bad_sum_missing_col = r#"
use std.sql
use std.sql (Sql)

struct Expense {
  id: Int
  amount: Int
}

fn f(expenses: sql.Table[Expense]) -> Result[Option[Int], sql.Error] <Sql, Alloc> {
  sql.from(expenses) |> sql.sum { e -> e.missing }
}

fn main() <Alloc> {
  sql.memory {
    t: sql.Table[Expense] = sql.table("expenses")
    _ = f(t)
  }
}
"#;
    check_refused(bad_sum_missing_col, &["missing"]);

    let bad_min_non_col = r#"
use std.sql
use std.sql (Sql)

struct Expense {
  id: Int
  amount: Int
}

fn f(expenses: sql.Table[Expense]) -> Result[Option[Int], sql.Error] <Sql, Alloc> {
  sql.from(expenses) |> sql.min { _ -> 42 }
}

fn main() <Alloc> {
  sql.memory {
    t: sql.Table[Expense] = sql.table("expenses")
    _ = f(t)
  }
}
"#;
    check_refused(bad_min_non_col, &["sql.min"]);

    let bad_group_by_missing_col = r#"
use std.sql

struct Expense {
  id: Int
  category: str
}

fn f(expenses: sql.Table[Expense]) -> sql.GroupedQuery[Expense] <Alloc> {
  sql.from(expenses) |> sql.group_by { e -> e.nope }
}

fn main() <Alloc> {
  t: sql.Table[Expense] = sql.table("expenses")
  _ = f(t)
}
"#;
    check_refused(bad_group_by_missing_col, &["nope"]);

    let bad_agg_in_where = r#"
use std.sql

struct Expense {
  id: Int
  amount: Int
}

fn f(expenses: sql.Table[Expense]) -> sql.Query[Expense] <Alloc> {
  sql.from(expenses) |> sql.where { _ -> sql.agg_count() > 1 }
}

fn main() <Alloc> {
  t: sql.Table[Expense] = sql.table("expenses")
  _ = f(t)
}
"#;
    check_refused(bad_agg_in_where, &["sql.where"]);

    let bad_agg_sum_const_in_having = r#"
use std.sql

struct Expense {
  id: Int
  category: str
  amount: Int
}

fn f(expenses: sql.Table[Expense]) -> sql.GroupedQuery[Expense] <Alloc> {
  sql.from(expenses)
    |> sql.group_by { e -> e.category }
    |> sql.having { _ -> sql.agg_sum(42) > 10 }
}

fn main() <Alloc> {
  t: sql.Table[Expense] = sql.table("expenses")
  _ = f(t)
}
"#;
    check_refused(bad_agg_sum_const_in_having, &["sql.agg_sum"]);

    let bad_select_group_helper_call = r#"
use std.sql

struct Expense {
  id: Int
  category: str
  amount: Int
}

struct Out {
  category: str
  x: Int
}

fn helper(n: Int) -> Int {
  n
}

fn f(expenses: sql.Table[Expense]) -> sql.Query[Out] <Alloc> {
  sql.from(expenses)
    |> sql.group_by { e -> e.category }
    |> sql.select_group { e -> Out(category: e.category, x: helper(e.amount)) }
}

fn main() <Alloc> {
  t: sql.Table[Expense] = sql.table("expenses")
  _ = f(t)
}
"#;
    check_refused(bad_select_group_helper_call, &["sql.select_group"]);
}

fn sql_join_inner_left_chained_and_query_clauses() {
    let source = r#"
use std.console (Console, print)
use std.fs
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
  active: bool
  created_at: Int
}

struct Purchase {
  id: Int
  user_id: Int
  amount: Int
  created_at: Int
}

struct Review {
  id: Int
  order_id: Int
  stars: Int
}

struct UserPurchaseSummary {
  user_id: Int
  order_id: Int
  user_name: str
  amount: Int
}

struct OptOwner {
  id: Int
  tag: Option[Int]
}

struct OptItem {
  id: Int
  owner_tag: Option[Int]
}

fn run_join_suite() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  users: sql.Table[User] = sql.table("users")
  orders: sql.Table[Purchase] = sql.table("orders")
  reviews: sql.Table[Review] = sql.table("reviews")
  empty_orders: sql.Table[Purchase] = sql.table("empty_orders")

  try sql.insert(users, User(id: 1, name: "Ada", active: true, created_at: 100))
  try sql.insert(users, User(id: 2, name: "Bob", active: true, created_at: 200))
  try sql.insert(users, User(id: 3, name: "Cal", active: false, created_at: 300))

  try sql.insert(orders, Purchase(id: 10, user_id: 1, amount: 50, created_at: 101))
  try sql.insert(orders, Purchase(id: 11, user_id: 1, amount: 150, created_at: 102))
  try sql.insert(orders, Purchase(id: 12, user_id: 3, amount: 200, created_at: 301))

  try sql.insert(reviews, Review(id: 100, order_id: 11, stars: 5))

  // 1. INNER JOIN with identical column names (id, created_at), WHERE, ORDER BY, LIMIT, OFFSET
  min_amt: Int = 50
  inner_rows = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.where { (u, o) -> u.active and o.amount >= min_amt }
    |> sql.order_by(.desc) { (_, o) -> o.amount }
    |> sql.all())
  print("inner_n:{inner_rows.size}")
  loop i in 0..inner_rows.size {
    (u, o) = inner_rows[i]
    print("inner:{u.id}:{u.name}:{u.created_at}:{o.id}:{o.amount}:{o.created_at}")
  }

  // 2. LIMIT + OFFSET + one() over joined query
  paged = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.order_by(.asc) { (_, o) -> o.id }
    |> sql.offset(1)
    |> sql.limit(1)
    |> sql.one())
  (pu, po) = paged
  print("paged:{pu.name}:{po.id}:{po.amount}")

  // 3. LEFT JOIN with unmatched rows (Bob has no orders -> .none)
  left_rows = try (sql.from(users)
    |> sql.left_join(orders) { u, o -> u.id == o.user_id }
    |> sql.order_by(.asc) { (u, _) -> u.id }
    |> sql.all())
  print("left_n:{left_rows.size}")
  loop i in 0..left_rows.size {
    (u, o_opt) = left_rows[i]
    match o_opt {
      .some(o) { print("left:{u.name}:some:{o.id}:{o.amount}") }
      .none { print("left:{u.name}:none") }
    }
  }

  // 4. Anti-join (`o == .none`) and matched filter (`o != .none`)
  unmatched = try (sql.from(users)
    |> sql.left_join(orders) { u, o -> u.id == o.user_id }
    |> sql.where { (_, o) -> o == .none }
    |> sql.all())
  print("unmatched_n:{unmatched.size}")
  loop i in 0..unmatched.size {
    (uu, _) = unmatched[i]
    print("unmatched:{uu.name}")
  }

  matched_cnt = try (sql.from(users)
    |> sql.left_join(orders) { u, o -> u.id == o.user_id }
    |> sql.where { (_, o) -> o != .none }
    |> sql.count())
  print("matched_cnt:{matched_cnt}")

  // 5. LEFT JOIN against untouched empty table preserves left rows with .none
  empty_left = try (sql.from(users)
    |> sql.where { u -> u.id == 2 }
    |> sql.left_join(empty_orders) { u, o -> u.id == o.user_id }
    |> sql.all())
  print("empty_left_n:{empty_left.size}")
  loop i in 0..empty_left.size {
    (eu, eo) = empty_left[i]
    match eo {
      .none { print("empty_left:{eu.name}:none") }
      .some(_) { print("empty_left:unexpected") }
    }
  }

  // 6. Chained 3-table join: users INNER JOIN orders LEFT JOIN reviews
  chained = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.left_join(reviews) { (_, o), r -> o.id == r.order_id }
    |> sql.where { ((u, _), _) -> u.active }
    |> sql.order_by(.asc) { ((_, o), _) -> o.id }
    |> sql.all())
  print("chained_n:{chained.size}")
  loop i in 0..chained.size {
    ((u, o), r_opt) = chained[i]
    match r_opt {
      .some(r) { print("chain:{u.name}:{o.id}:stars={r.stars}") }
      .none { print("chain:{u.name}:{o.id}:no_review") }
    }
  }

  // 7. select projection + distinct + count + sum/min/max over joined query
  projected = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.select { (u, o) -> UserPurchaseSummary(user_id: u.id, order_id: o.id, user_name: u.name, amount: o.amount) }
    |> sql.order_by(.asc) { s -> s.order_id }
    |> sql.all())
  print("proj_n:{projected.size}")
  loop i in 0..projected.size {
    print("proj:{projected[i].user_id}:{projected[i].order_id}:{projected[i].user_name}:{projected[i].amount}")
  }

  total_amt = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.where { (u, _) -> u.active }
    |> sql.sum { (_, o) -> o.amount })
  match total_amt {
    .some(s) { print("sum:{s}") }
    .none { print("sum:none") }
  }

  // 8. NULL join keys never match NULL == NULL
  owners: sql.Table[OptOwner] = sql.table("opt_owners")
  items: sql.Table[OptItem] = sql.table("opt_items")
  try sql.insert(owners, OptOwner(id: 1, tag: .none))
  try sql.insert(owners, OptOwner(id: 2, tag: .some(7)))
  try sql.insert(items, OptItem(id: 10, owner_tag: .none))
  try sql.insert(items, OptItem(id: 11, owner_tag: .some(7)))
  null_join_cnt = try (sql.from(owners)
    |> sql.inner_join(items) { a, b -> a.tag == b.owner_tag }
    |> sql.count())
  print("null_join_cnt:{null_join_cnt}")

  .ok(())
}

fn run_open_body() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  users: sql.Table[User] = sql.table("users")
  orders: sql.Table[Purchase] = sql.table("orders")
  try sql.insert(users, User(id: 1, name: "Ada", active: true, created_at: 10))
  try sql.insert(orders, Purchase(id: 99, user_id: 1, amount: 77, created_at: 20))
  rows = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.all())
  loop i in 0..rows.size {
    (u, o) = rows[i]
    print("open:{u.name}:{o.id}:{o.amount}")
  }
  .ok(())
}

fn run_open_check() -> Result[(), sql.Error] <fs.Fs, Console, Alloc> {
  inner = try sql.open("/db/joins.db") { run_open_body() }
  inner
}

fn main() <Console, Alloc> {
  sql.memory {
    match run_join_suite() {
      .ok(_) {}
      .err(e) { print("mem_err:{e}") }
    }
  }
  fs.memory([]) {
    match run_open_check() {
      .ok(_) {}
      .err(e) { print("open_err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        "\
inner_n:2
inner:1:Ada:100:11:150:102
inner:1:Ada:100:10:50:101
paged:Ada:11:150
left_n:4
left:Ada:some:10:50
left:Ada:some:11:150
left:Bob:none
left:Cal:some:12:200
unmatched_n:1
unmatched:Bob
matched_cnt:3
empty_left_n:1
empty_left:Bob:none
chained_n:2
chain:Ada:10:no_review
chain:Ada:11:stars=5
proj_n:3
proj:1:10:Ada:50
proj:1:11:Ada:150
proj:3:12:Cal:200
sum:200
null_join_cnt:1
open:Ada:99:77
"
    );
}

fn sql_join_dialect_rendering_sqlite_and_postgres() {
    let source = r#"
use std.console (Console, print)
use std.sql

struct User {
  id: Int
  name: str
  manager_id: Int
  active: bool
}

struct Purchase {
  id: Int
  user_id: Int
  amount: Int
}

struct Review {
  id: Int
  order_id: Int
  stars: Int
}

struct Summary {
  user_id: Int
  order_id: Int
  amount: Int
}

fn main() <Console, Alloc> {
  users: sql.Table[User] = sql.table("users")
  orders: sql.Table[Purchase] = sql.table("orders")
  reviews: sql.Table[Review] = sql.table("reviews")

  min_amt: Int = 100
  q1 = sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.where { (u, o) -> u.active and o.amount >= min_amt }
    |> sql.order_by(.desc) { (_, o) -> o.amount }
    |> sql.limit(10)
    |> sql.offset(5)

  s1 = sql.render_query_sqlite(q1)
  p1 = sql.render_query_postgres(q1)
  print("s1:{s1.params.size}:{s1.sql}")
  print("p1:{p1.params.size}:{p1.sql}")

  q2 = sql.from(users)
    |> sql.left_join(orders) { u, o -> u.id == o.user_id }
    |> sql.where { (_, o) -> o == .none }
  s2 = sql.render_query_sqlite(q2)
  p2 = sql.render_query_postgres(q2)
  print("s2:{s2.sql}")
  print("p2:{p2.sql}")

  q3 = sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.left_join(reviews) { (_, o), r -> o.id == r.order_id }
    |> sql.select { ((u, o), _) -> Summary(user_id: u.id, order_id: o.id, amount: o.amount) }
    |> sql.distinct()
  s3 = sql.render_query_sqlite(q3)
  print("s3:{s3.sql}")

  // Self-join uses distinct table aliases t0 and t1
  q4 = sql.from(users)
    |> sql.inner_join(users) { emp, mgr -> emp.manager_id == mgr.id }
  s4 = sql.render_query_sqlite(q4)
  print("s4:{s4.sql}")
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        "s1:1:SELECT \"t0\".*, \"t1\".* FROM \"users\" AS \"t0\" INNER JOIN \"orders\" AS \"t1\" ON \"t0\".\"id\" = \"t1\".\"user_id\" WHERE (\"t0\".\"active\" AND \"t1\".\"amount\" >= ?) ORDER BY \"t1\".\"amount\" DESC LIMIT 10 OFFSET 5"
    );
    assert_eq!(
        lines[1],
        "p1:1:SELECT \"t0\".*, \"t1\".* FROM \"users\" AS \"t0\" INNER JOIN \"orders\" AS \"t1\" ON \"t0\".\"id\" = \"t1\".\"user_id\" WHERE (\"t0\".\"active\" AND \"t1\".\"amount\" >= $1) ORDER BY \"t1\".\"amount\" DESC LIMIT 10 OFFSET 5"
    );
    assert_eq!(
        lines[2],
        "s2:SELECT \"t0\".*, \"t1\".* FROM \"users\" AS \"t0\" LEFT JOIN \"orders\" AS \"t1\" ON \"t0\".\"id\" = \"t1\".\"user_id\" WHERE \"t1\".\"user_id\" IS NULL"
    );
    assert_eq!(
        lines[3],
        "p2:SELECT \"t0\".*, \"t1\".* FROM \"users\" AS \"t0\" LEFT JOIN \"orders\" AS \"t1\" ON \"t0\".\"id\" = \"t1\".\"user_id\" WHERE \"t1\".\"user_id\" IS NULL"
    );
    assert_eq!(
        lines[4],
        "s3:SELECT DISTINCT \"t0\".\"id\" AS \"user_id\", \"t1\".\"id\" AS \"order_id\", \"t1\".\"amount\" FROM \"users\" AS \"t0\" INNER JOIN \"orders\" AS \"t1\" ON \"t0\".\"id\" = \"t1\".\"user_id\" LEFT JOIN \"reviews\" AS \"t2\" ON \"t1\".\"id\" = \"t2\".\"order_id\""
    );
    assert_eq!(
        lines[5],
        "s4:SELECT \"t0\".*, \"t1\".* FROM \"users\" AS \"t0\" INNER JOIN \"users\" AS \"t1\" ON \"t0\".\"manager_id\" = \"t1\".\"id\""
    );
}

fn sql_join_btree_index_parity() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

struct User {
  id: Int
  name: str
  tag: Option[str]
}

struct Purchase {
  id: Int
  user_id: Int
  amount: Int
  owner_tag: Option[str]
  note: Option[str]
}

struct Note {
  id: Int
  order_id: Int
  body: str
}

fn run_scenario(with_indexes: bool) -> Result[str, sql.Error] <Sql, Alloc> {
  users: sql.Table[User] = sql.table("users")
  orders: sql.Table[Purchase] = sql.table("orders")
  notes: sql.Table[Note] = sql.table("notes")

  if with_indexes {
    try sql.create_primary_index(users, "pk_users") { u -> u.id }
    try sql.create_index(orders, "idx_orders_user_id") { o -> o.user_id }
    try sql.create_index(orders, "idx_orders_owner_tag") { o -> o.owner_tag }
    try sql.create_index(orders, "idx_orders_note") { o -> o.note }
    try sql.create_index(notes, "idx_notes_order_id") { n -> n.order_id }
  }

  try sql.insert(users, User(id: 1, name: "Ada", tag: .some("vip")))
  try sql.insert(users, User(id: 2, name: "Bob", tag: .none))
  try sql.insert(users, User(id: 3, name: "Cal", tag: .none))
  try sql.insert(users, User(id: 4, name: "Dan", tag: .some("std")))

  try sql.insert(orders, Purchase(id: 10, user_id: 1, amount: 40, owner_tag: .some("vip"), note: .none))
  try sql.insert(orders, Purchase(id: 11, user_id: 1, amount: 90, owner_tag: .none, note: .some("rush")))
  try sql.insert(orders, Purchase(id: 12, user_id: 3, amount: 60, owner_tag: .none, note: .none))
  try sql.insert(orders, Purchase(id: 13, user_id: 99, amount: 500, owner_tag: .some("vip"), note: .none))

  try sql.insert(notes, Note(id: 100, order_id: 11, body: "vip"))
  try sql.insert(notes, Note(id: 101, order_id: 12, body: "ok"))

  inner_rows = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id and o.amount >= 50 }
    |> sql.order_by(.asc) { (_, o) -> o.id }
    |> sql.all())

  left_rows = try (sql.from(users)
    |> sql.left_join(orders) { u, o -> u.id == o.user_id }
    |> sql.left_join(notes) { (_, _), _ -> false }
    |> sql.order_by(.asc) { ((u, _), _) -> u.id }
    |> sql.all())

  chained = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.left_join(notes) { (_, o), n -> o.id == n.order_id }
    |> sql.order_by(.asc) { ((_, o), _) -> o.id }
    |> sql.all())

  // NULL column-to-column join key: NULL == NULL must not match under either scan
  null_key_rows = try (sql.from(users)
    |> sql.inner_join(orders) { a, b -> a.tag == b.owner_tag }
    |> sql.order_by(.asc) { (_, b) -> b.id }
    |> sql.all())

  // Right-side IS NULL predicate in ON must stay residual and match NULL notes
  null_note_rows = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id and o.note == .none }
    |> sql.order_by(.asc) { (_, o) -> o.id }
    |> sql.all())

  mut summary = "I:{inner_rows.size}:"
  loop i in 0..inner_rows.size {
    (u, o) = inner_rows[i]
    summary = "{summary}{u.name}={o.id}/{o.amount},"
  }
  summary = "{summary}|L:{left_rows.size}|C:{chained.size}:"
  loop i in 0..chained.size {
    ((u, o), n_opt) = chained[i]
    tag = match n_opt {
      .some(n) { n.body }
      .none { "-" }
    }
    summary = "{summary}{u.name}:{o.id}:{tag},"
  }
  summary = "{summary}|NK:{null_key_rows.size}:"
  loop i in 0..null_key_rows.size {
    (a, b) = null_key_rows[i]
    summary = "{summary}{a.name}={b.id},"
  }
  summary = "{summary}|NN:{null_note_rows.size}:"
  loop i in 0..null_note_rows.size {
    (u, o) = null_note_rows[i]
    summary = "{summary}{u.name}={o.id},"
  }
  .ok(summary)
}

fn main() <Console, Alloc> {
  no_idx = sql.memory { run_scenario(false) }
  with_idx = sql.memory { run_scenario(true) }
  match (no_idx, with_idx) {
    (.ok(a), .ok(b)) {
      print("eq:{a == b}")
      print("res:{a}")
    }
    _ { print("err") }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "eq:true");
    assert_eq!(
        lines[1],
        "res:I:2:Ada=11/90,Cal=12/60,|L:5|C:3:Ada:10:-,Ada:11:vip,Cal:12:ok,|NK:2:Ada=10,Ada=13,|NN:2:Ada=10,Cal=12,"
    );
}

fn sql_join_compile_time_refusals() {
    // 1. Mismatched join key types (str == Int)
    let type_mismatch = r#"
use std.sql

struct User {
  id: Int
  name: str
}

struct Purchase {
  id: Int
  user_id: Int
}

fn f(users: sql.Table[User], orders: sql.Table[Purchase]) -> sql.Query[(User, Purchase)] <Alloc> {
  sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.name == o.user_id }
}

fn main() <Alloc> {
  u: sql.Table[User] = sql.table("users")
  o: sql.Table[Purchase] = sql.table("orders")
  _ = f(u, o)
}
"#;
    check_refused(type_mismatch, &["text"]);

    // 2. Unknown column in left_join ON predicate
    let unknown_col = r#"
use std.sql

struct User {
  id: Int
}

struct Purchase {
  user_id: Int
}

fn f(users: sql.Table[User], orders: sql.Table[Purchase]) -> sql.Query[(User, Option[Purchase])] <Alloc> {
  sql.from(users)
    |> sql.left_join(orders) { u, o -> u.missing == o.user_id }
}

fn main() <Alloc> {
  u: sql.Table[User] = sql.table("users")
  o: sql.Table[Purchase] = sql.table("orders")
  _ = f(u, o)
}
"#;
    check_refused(unknown_col, &["missing"]);

    // 3. Unsupported helper function call inside ON predicate
    let helper_in_on = r#"
use std.sql

struct User {
  id: Int
}

struct Purchase {
  user_id: Int
}

fn helper(x: Int) -> Int { x }

fn f(users: sql.Table[User], orders: sql.Table[Purchase]) -> sql.Query[(User, Purchase)] <Alloc> {
  sql.from(users)
    |> sql.inner_join(orders) { u, o -> helper(u.id) == o.user_id }
}

fn main() <Alloc> {
  u: sql.Table[User] = sql.table("users")
  o: sql.Table[Purchase] = sql.table("orders")
  _ = f(u, o)
}
"#;
    check_refused(helper_in_on, &["helper", "sql.inner_join"]);

    // 4. Local binding inside ON predicate
    let local_bind_in_on = r#"
use std.sql

struct User {
  id: Int
}

struct Purchase {
  user_id: Int
}

fn f(users: sql.Table[User], orders: sql.Table[Purchase]) -> sql.Query[(User, Purchase)] <Alloc> {
  sql.from(users)
    |> sql.inner_join(orders) { u, o ->
      x = u.id
      x == o.user_id
    }
}

fn main() <Alloc> {
  u: sql.Table[User] = sql.table("users")
  o: sql.Table[Purchase] = sql.table("orders")
  _ = f(u, o)
}
"#;
    check_refused(local_bind_in_on, &["sql.inner_join"]);
}

fn sql_ro_open_ro_memory_ro_and_read_only_queries_and_indexes() {
    let source = r#"
use std.console (Console, print)
use std.fs (Fs, memory as fs_memory, read_all)
use std.sql
use std.sql (Sql, SqlRo)

struct User {
  id: Int
  name: str
  dept: str
  age: Int
}

struct Purchase {
  id: Int
  user_id: Int
  amount: Int
}

struct NameOnly {
  name: str
}

struct DeptStat {
  dept: str
  n: Nat
  total: Int
}

fn run_ro_suite(
  label: str,
  users: sql.Table[User],
  orders: sql.Table[Purchase],
) -> Result[(), sql.Error] <SqlRo, Console, Alloc> {
  // where + order_by + limit + offset + all (using B+ tree index when present)
  paged = try (sql.from(users)
    |> sql.where { u -> u.age >= 20 }
    |> sql.order_by(.asc) { u -> u.age }
    |> sql.offset(1)
    |> sql.limit(2)
    |> sql.all())
  if paged.size == 2 {
    print("{label}:paged={paged.size}:{paged[0].name},{paged[1].name}")
  }

  // one (hit and not_found)
  bob = try (sql.from(users) |> sql.where { u -> u.id == 2 } |> sql.one())
  print("{label}:one={bob.name}")
  miss = match (sql.from(users) |> sql.where { u -> u.id == 99 } |> sql.one()) {
    .err(.not_found(_)) { "not_found" }
    _ { "unexpected" }
  }
  print("{label}:miss={miss}")

  // count, sum, min, max
  cnt = try (sql.from(users) |> sql.where { u -> u.dept == "eng" } |> sql.count())
  s = try (sql.from(users) |> sql.where { u -> u.dept == "eng" } |> sql.sum { u -> u.age })
  lo = try (sql.from(users) |> sql.min { u -> u.age })
  hi = try (sql.from(users) |> sql.max { u -> u.age })
  sv = match s {
    .some(v) { "{v}" }
    .none { "none" }
  }
  lv = match lo {
    .some(v) { "{v}" }
    .none { "none" }
  }
  hv = match hi {
    .some(v) { "{v}" }
    .none { "none" }
  }
  print("{label}:agg={cnt},{sv},{lv},{hv}")

  // select + distinct
  depts = try (sql.from(users)
    |> sql.select { u -> NameOnly(name: u.dept) }
    |> sql.distinct()
    |> sql.order_by(.asc) { r -> r.name }
    |> sql.all())
  if depts.size == 2 {
    print("{label}:distinct={depts.size}:{depts[0].name},{depts[1].name}")
  }

  // group_by + having + select_group
  stats = try (sql.from(users)
    |> sql.group_by { u -> u.dept }
    |> sql.having { g -> sql.agg_count() >= 1 }
    |> sql.select_group { u -> DeptStat(dept: u.dept, n: sql.agg_count(), total: sql.agg_sum(u.age)) }
    |> sql.order_by(.asc) { r -> r.dept }
    |> sql.all())
  if stats.size == 2 {
    print("{label}:grp={stats[0].dept}:{stats[0].n}:{stats[0].total},{stats[1].dept}:{stats[1].n}:{stats[1].total}")
  }

  // inner_join + left_join
  inner = try (sql.from(users)
    |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
    |> sql.order_by(.asc) { (_, o) -> o.id }
    |> sql.all())
  left_unmatched = try (sql.from(users)
    |> sql.left_join(orders) { u, o -> u.id == o.user_id }
    |> sql.where { (_, o) -> o == .none }
    |> sql.order_by(.asc) { (u, _) -> u.id }
    |> sql.all())
  if left_unmatched.size == 1 {
    (unmatched_user, _) = left_unmatched[0]
    print("{label}:joins={inner.size},{left_unmatched.size}:{unmatched_user.name}")
  }

  // Defensive runtime refusal when a write Statement is sent directly to SqlRo.query
  w_ins = match sql.query(.insert(sql.InsertPlan(table: "users", row: sql.RowData(columns: []), returning: false))) {
    .err(.query(_)) { "ok" }
    _ { "bad" }
  }
  w_upd = match sql.query(.update(sql.UpdatePlan(table: "users", assignments: [], filters: [], returning: false))) {
    .err(.query(_)) { "ok" }
    _ { "bad" }
  }
  w_ups = match sql.query(.upsert(sql.UpsertPlan(
    table: "users",
    row: sql.RowData(columns: []),
    conflict_columns: ["id"],
    action: .do_nothing,
    returning: false,
  ))) {
    .err(.query(_)) { "ok" }
    _ { "bad" }
  }
  w_del = match sql.query(.delete(sql.DeletePlan(table: "users", filters: []))) {
    .err(.query(_)) { "ok" }
    _ { "bad" }
  }
  w_idx = match sql.query(.create_index(sql.IndexPlan(table: "users", name: "i", columns: ["id"], unique: false))) {
    .err(.query(_)) { "ok" }
    _ { "bad" }
  }
  print("{label}:refuse={w_ins},{w_upd},{w_ups},{w_del},{w_idx}")
  .ok(())
}

fn seed(users: sql.Table[User], orders: sql.Table[Purchase]) -> Result[(), sql.Error] <Sql, Alloc> {
  try sql.create_primary_index(users, "pk_users") { u -> u.id }
  try sql.create_index(orders, "idx_orders_uid") { o -> o.user_id }
  try sql.insert(users, User(id: 1, name: "Ada", dept: "eng", age: 30))
  try sql.insert(users, User(id: 2, name: "Bob", dept: "eng", age: 25))
  try sql.insert(users, User(id: 3, name: "Cy", dept: "ops", age: 40))
  try sql.insert(orders, Purchase(id: 10, user_id: 1, amount: 100))
  try sql.insert(orders, Purchase(id: 11, user_id: 2, amount: 250))
  .ok(())
}

fn bytes_equal(a: List[Byte], b: List[Byte]) -> bool {
  if a.size != b.size {
    return false
  }
  loop i in 0..a.size {
    if a[i] != b[i] {
      return false
    }
  }
  true
}

fn run_disk_test(users: sql.Table[User], orders: sql.Table[Purchase]) <Fs, Console, Alloc> {
  _ = sql.open("/ro.db") {
    _ = seed(users, orders)
  }
  base_before = match read_all("/ro.db") {
    .ok(b) { b }
    .err(_) { [] }
  }
  wal_before = match read_all("/ro.db.wal") {
    .ok(b) { b }
    .err(_) { [] }
  }

  // Open read-only without checkpointing: replays WAL in memory, leaves disk untouched
  _ = sql.open_ro("/ro.db") {
    _ = run_ro_suite("open_ro", users, orders)
  }

  base_after = match read_all("/ro.db") {
    .ok(b) { b }
    .err(_) { [] }
  }
  wal_after = match read_all("/ro.db.wal") {
    .ok(b) { b }
    .err(_) { [] }
  }
  print("unchanged={bytes_equal(base_before, base_after)},{bytes_equal(wal_before, wal_after)}")
}

fn main() <Console, Alloc> {
  users: sql.Table[User] = sql.table("users")
  orders: sql.Table[Purchase] = sql.table("orders")

  // 1. open_ro over fs.memory (with uncheckpointed WAL + indexes)
  fs_memory([]) {
    run_disk_test(users, orders)
  }

  // 2. read_only bridging an active sql.memory (<Sql>) handler to <SqlRo>
  sql.memory {
    _ = seed(users, orders)
    _ = sql.read_only {
      _ = run_ro_suite("read_only", users, orders)
    }
  }

  // 3. memory_ro against an empty immutable in-memory database
  sql.memory_ro {
    empty_rows = match (sql.from(users) |> sql.where { u -> u.age >= 0 } |> sql.all()) {
      .ok(rs) { rs.size }
      .err(_) { 999 }
    }
    empty_cnt = match (sql.from(users) |> sql.count()) {
      .ok(n) { n }
      .err(_) { 999 }
    }
    empty_max = match (sql.from(users) |> sql.max { u -> u.age }) {
      .ok(.none) { "none" }
      _ { "bad" }
    }
    mem_refuse = match sql.query(.delete(sql.DeletePlan(table: "users", filters: []))) {
      .err(.query(_)) { "ok" }
      _ { "bad" }
    }
    print("memory_ro={empty_rows},{empty_cnt},{empty_max},{mem_refuse}")
  }
}
"#;
    let out = run_eval(source);
    let expected = "\
open_ro:paged=2:Ada,Cy
open_ro:one=Bob
open_ro:miss=not_found
open_ro:agg=2,55,25,40
open_ro:distinct=2:eng,ops
open_ro:grp=eng:2:55,ops:1:40
open_ro:joins=2,1:Cy
open_ro:refuse=ok,ok,ok,ok,ok
unchanged=true,true
read_only:paged=2:Ada,Cy
read_only:one=Bob
read_only:miss=not_found
read_only:agg=2,55,25,40
read_only:distinct=2:eng,ops
read_only:grp=eng:2:55,ops:1:40
read_only:joins=2,1:Cy
read_only:refuse=ok,ok,ok,ok,ok
memory_ro=0,0,none,ok
";
    assert_eq!(out, expected);
}

fn sql_ro_open_ro_refuses_missing_and_corrupted_files_cleanly() {
    let source = r#"
use std.console (Console, print)
use std.fs (Fs, memory as fs_memory, read_all, write_all)
use std.sql

struct Item {
  id: Int
}

fn check_missing_and_corrupt() <Fs, Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")

  missing_open = sql.open_ro("/nope.db") {
    sql.from(items) |> sql.all()
  }
  missing_res = match missing_open {
    .err(.storage(_)) { "storage_err" }
    _ { "unexpected" }
  }
  no_base = match read_all("/nope.db") {
    .err(.missing(_)) { "missing" }
    _ { "exists" }
  }
  no_wal = match read_all("/nope.db.wal") {
    .err(.missing(_)) { "missing" }
    _ { "exists" }
  }
  print("missing={missing_res},{no_base},{no_wal}")

  _ = write_all("/bad.db", [1, 2, 3, 4, 5])
  corrupt_open = sql.open_ro("/bad.db") {
    sql.from(items) |> sql.all()
  }
  corrupt_res = match corrupt_open {
    .err(.storage(_)) { "storage_err" }
    _ { "unexpected" }
  }
  still_bad = match read_all("/bad.db") {
    .ok(b) { b.size }
    _ { 0 }
  }
  no_bad_wal = match read_all("/bad.db.wal") {
    .err(.missing(_)) { "missing" }
    _ { "exists" }
  }
  print("corrupt={corrupt_res},{still_bad},{no_bad_wal}")
}

fn main() <Console, Alloc> {
  fs_memory([]) {
    check_missing_and_corrupt()
  }
}
"#;
    let out = run_eval(source);
    let expected = "\
missing=storage_err,missing,missing
corrupt=storage_err,5,missing
";
    assert_eq!(out, expected);
}

fn sql_ro_compile_time_refusal_of_writes_and_transactions() {
    let cases: &[(&str, &str)] = &[
        (
            "insert",
            "try sql.insert(users, User(id: 1, name: \"Ada\"))",
        ),
        (
            "insert_returning",
            "_ = try sql.insert_returning(users, User(id: 1, name: \"Ada\"))",
        ),
        (
            "update",
            "_ = try (sql.from(users) |> sql.where { u -> u.id == 1 } |> sql.update { u -> User(..u, name: \"B\") })",
        ),
        (
            "update_returning",
            "_ = try (sql.from(users) |> sql.where { u -> u.id == 1 } |> sql.update_returning { u -> User(..u, name: \"B\") })",
        ),
        (
            "upsert_do_nothing",
            "_ = try (sql.upsert(users, User(id: 1, name: \"Ada\"), on_conflict: { u -> u.id }) |> sql.do_nothing())",
        ),
        (
            "upsert_apply",
            "_ = try (sql.upsert(users, User(id: 1, name: \"Ada\"), on_conflict: { u -> u.id }) |> sql.do_update { e, i -> User(..e, name: i.name) } |> sql.apply())",
        ),
        (
            "upsert_returning",
            "_ = try (sql.upsert(users, User(id: 1, name: \"Ada\"), on_conflict: { u -> u.id }) |> sql.do_update { e, i -> User(..e, name: i.name) } |> sql.returning())",
        ),
        (
            "delete",
            "_ = try (sql.from(users) |> sql.where { u -> u.id == 1 } |> sql.delete())",
        ),
        (
            "create_index",
            "try sql.create_index(users, \"idx_name\") { u -> u.name }",
        ),
        (
            "transaction",
            "_ = try sql.transaction { .ok(()) }",
        ),
        (
            "exec_fragment",
            "_ = try sql.exec_fragment(sql.fragment(\"DELETE FROM users\"))",
        ),
    ];

    for (label, stmt) in cases {
        let source = format!(
            r#"
use std.sql
use std.sql (SqlRo)

struct User {{
  id: Int
  name: str
}}

fn bad_ro(users: sql.Table[User]) -> Result[(), sql.Error] <SqlRo, Alloc> {{
  {stmt}
  .ok(())
}}

fn main() <Alloc> {{
  users: sql.Table[User] = sql.table("users")
  _ = sql.memory_ro {{ bad_ro(users) }}
}}
"#
        );
        let err = check(source.as_bytes()).expect_err(&format!(
            "expected compile-time refusal for `{label}` inside `<SqlRo>`"
        ));
        assert!(
            err.iter().all(|e| !e.unbuilt),
            "expected real refusal (not unbuilt) for `{label}`, got {err:?}"
        );
        let combined = err
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            combined.contains("SqlWrite"),
            "expected diagnostic mentioning `SqlWrite` for `{label}`, got:\n{combined}"
        );
    }
}

const REENTRANT_REGION_SQL_SOURCE: &str = r#"
use std.console (Console, print)
use std.list (push)
use std.sql
use std.sql (Sql)
use std.task (join, spawn, tasks)

effect Store {
  fn put(s: str) -> () <Alloc>
  fn get_all() -> List[str] <Alloc>
}

fn with_store[T](body: fn() -> T <Store, Alloc>) -> T <Alloc> {
  mut items: List[str] = []
  Store(
    put: fn(s: str) {
      push(mut items, "{s}!")
    },
    get_all: {
      items
    },
    body: body,
  )
}

fn make_and_put(n: Int) -> str <Store, Alloc> {
  x = "value-{n}-abcdef-0123456789"
  y = "other-{n}-ghijkl-9876543210"
  put("OVERWRITTEN-{n}-XXXXXXXXXXXXXXXX")
  put("OVERWRITTEN-{n}-YYYYYYYYYYYYYYYY")
  if n > 0 {
    "{x}:{y}"
  } else {
    "{y}:{x}"
  }
}

struct TaskRow {
  task_id: str
  etag: str
  assignee: Option[str]
  deleted_at: Option[str]
}

struct AssigneeUpdate {
  task_id: str
  etag: str
  assignee: Option[str]
}

fn migrate_empty(tasks_t: sql.Table[TaskRow]) -> Result[Nat, sql.Error] <Sql, Alloc> {
  rows = try (sql.from(tasks_t)
    |> sql.where { t -> t.deleted_at == .none }
    |> sql.all())
  mut to_update: List[AssigneeUpdate] = []
  loop row in rows {
    match row.assignee {
      .some(cur) {
        push(mut to_update, AssigneeUpdate(task_id: row.task_id, etag: "e2", assignee: .some(cur)))
      }
      .none { () }
    }
  }
  if to_update.size == 0 {
    return .ok(0)
  }
  try sql.transaction {
    loop upd in to_update {
      tid = upd.task_id
      next_etag = upd.etag
      next_a = upd.assignee
      _ = try (sql.from(tasks_t)
        |> sql.where { t -> t.task_id == tid }
        |> sql.update { t -> TaskRow(..t, etag: next_etag, assignee: next_a) })
    }
    .ok(())
  }
  .ok(to_update.size)
}

fn run_in_task() -> str <Alloc> {
  stored = with_store {
    v1 = make_and_put(42)
    put(v1)
    v2 = make_and_put(99)
    put(v2)
    get_all()
  }
  tasks_t: sql.Table[TaskRow] = sql.table("tasks")
  sql_out = sql.memory {
    n = match migrate_empty(tasks_t) {
      .ok(v) { v }
      .err(_) { 999 }
    }
    _ = sql.insert(tasks_t, TaskRow(
      task_id: "t1",
      etag: "e1",
      assignee: .some("Alice"),
      deleted_at: .none,
    ))
    after = match (sql.from(tasks_t) |> sql.where { t -> t.task_id == "t1" } |> sql.all()) {
      .ok(rs) { rs.size }
      .err(_) { 999 }
    }
    "{n}:{after}"
  }
  if stored.size == 6 {
    "{stored[0]}|{stored[1]}|{stored[2]}|{stored[3]}|{stored[4]}|{stored[5]}|{sql_out}"
  } else {
    "bad-size:{stored.size}"
  }
}

fn main() <Console, Alloc> {
  with tasks()
  t = spawn { run_in_task() }
  print(join(take t))
}
"#;

const REENTRANT_REGION_SQL_EXPECTED: &str = "\
OVERWRITTEN-42-XXXXXXXXXXXXXXXX!|OVERWRITTEN-42-YYYYYYYYYYYYYYYY!|value-42-abcdef-0123456789:other-42-ghijkl-9876543210!|OVERWRITTEN-99-XXXXXXXXXXXXXXXX!|OVERWRITTEN-99-YYYYYYYYYYYYYYYY!|value-99-abcdef-0123456789:other-99-ghijkl-9876543210!|0:1
";

fn sql_memory_reentrant_region_call_inside_spawn_and_empty_tx_return() {
    let mut program = lower(REENTRANT_REGION_SQL_SOURCE.as_bytes()).unwrap_or_else(|e| {
        panic!("expected program to compile, got errors:\n{e:#?}")
    });
    let outcome = scalar::run(&program);
    assert_eq!(outcome.status, 0, "unpoisoned evaluator failed: {outcome:?}");
    let out = String::from_utf8(outcome.stdout).unwrap();
    assert_eq!(out, REENTRANT_REGION_SQL_EXPECTED);

    smith::scalar::handler::poison_freed(&mut program);
    let poisoned = scalar::run(&program);
    assert_eq!(
        poisoned.status, 0,
        "poisoned evaluator failed: {poisoned:?}"
    );
    let poisoned_out = String::from_utf8(poisoned.stdout).unwrap();
    assert_eq!(poisoned_out, REENTRANT_REGION_SQL_EXPECTED);
}

fn sql_memory_reentrant_region_call_native() {
    let runnable: Vec<Target> = targets::runnable();
    for target in runnable {
        let bytes = targets::build(REENTRANT_REGION_SQL_SOURCE.as_bytes(), target)
            .unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout, REENTRANT_REGION_SQL_EXPECTED);
    }
}

fn sql_wal_v2_frames_and_v1_backward_compatibility() {
    let source = r#"
use std.bits (bit_and, bit_xor, shift_right)
use std.console (Console, print)
use std.fs (memory as fs_memory, read_all, write_all)
use std.int (wrapping_mul)
use std.list (push)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Item {
  id: Int
  name: str
}

fn fnv1a_32(bytes: List[Byte], start: Nat, end: Nat) -> u32 {
  mut h: u32 = 2166136261
  if start <= end and end <= bytes.size {
    loop i in start..end {
      if i < bytes.size {
        b: u32 = bytes[i]
        h = wrapping_mul(bit_xor(h, b), 16777619)
      }
    }
  }
  h
}

fn push_u32(buf: mut List[Byte], n: u32) <Alloc> {
  push(mut buf, bit_and(n, 255))
  push(mut buf, bit_and(shift_right(n, 8), 255))
  push(mut buf, bit_and(shift_right(n, 16), 255))
  push(mut buf, bit_and(shift_right(n, 24), 255))
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  with fs_memory([])
  with sql.memory_backup_sink([])

  // 1. Write v2 WAL frames with monotonic seq and timestamps via open_replicated
  mut clock_ms: 0..4611686018427387904 = 1000
  cap = capture_telemetry {
    Time(
      now: {
        t = clock_ms
        if t < 1000000000 {
          clock_ms = t + 500
        }
        instant(t)
      },
      sleep: fn(_) {},
      body: {
        cfg = sql.backup_config("gen-v2", checkpoint_frames: 16)
        _ = sql.open_replicated("v2.smdb", cfg) {
          _ = sql.insert(items, Item(id: 1, name: "alpha"))
          _ = sql.insert(items, Item(id: 2, name: "beta"))
        }
      },
    )
  }
  _ = cap

  match read_all("v2.smdb.wal") {
    .ok(wal_bytes) {
      if wal_bytes.size > 4 {
        print("v2_version:{wal_bytes[4]}")
      }
      match sql.inspect_wal(wal_bytes) {
        .ok(metas) {
          print("v2_frames:{metas.size}")
          if metas.size >= 2 {
            print("v2_f0:{metas[0].seq}:{metas[0].timestamp_ms}:{metas[0].op_count}")
            print("v2_f1:{metas[1].seq}:{metas[1].timestamp_ms}:{metas[1].op_count}")
          }
        }
        .err(e) { print("v2_inspect_err:{e}") }
      }

      // Corrupt a byte in the v2 WAL and verify inspect_wal rejects checksum
      mut bad: List[Byte] = []
      loop i in 0..wal_bytes.size {
        if i == 12 {
          push(mut bad, bit_xor(wal_bytes[i], 1))
        } else {
          push(mut bad, wal_bytes[i])
        }
      }
      match sql.inspect_wal(bad) {
        .ok(_) { print("v2_corrupt:unexpected_ok") }
        .err(_) { print("v2_corrupt:rejected") }
      }

      // 2. Convert frame 0 payload from v2 into a legacy SMWL v1 WAL file
      //    and verify both inspect_wal and sql.open replay it cleanly!
      v2_frame_size = metas_size_helper(wal_bytes)
      mut v1_wal: List[Byte] = [83, 77, 87, 76, 1, 0, 0, 0]
      mut v1_frame: List[Byte] = [83, 77, 87, 70]
      loop i in 28..32 {
        if i < wal_bytes.size {
          push(mut v1_frame, wal_bytes[i])
        }
      }
      payload_end: Nat = if v2_frame_size >= 8 and v2_frame_size <= 1000000 { 8 + v2_frame_size - 8 } else { 32 }
      if payload_end > 32 {
        loop i in 32..payload_end {
          if i < wal_bytes.size {
            push(mut v1_frame, wal_bytes[i])
          }
        }
      }
      crc = fnv1a_32(v1_frame, 0, v1_frame.size)
      push_u32(mut v1_frame, crc)
      push(mut v1_frame, 69)
      push(mut v1_frame, 78)
      push(mut v1_frame, 68)
      push(mut v1_frame, 70)
      loop i in 0..v1_frame.size {
        push(mut v1_wal, v1_frame[i])
      }

      match sql.inspect_wal(v1_wal) {
        .ok(v1_metas) {
          if v1_metas.size > 0 {
            print("v1_frames:{v1_metas.size}:{v1_metas[0].seq}:{v1_metas[0].timestamp_ms}")
          }
        }
        .err(e) { print("v1_inspect_err:{e}") }
      }

      // Write v1 WAL beside an empty base and verify sql.open recovers row 1
      match read_all("v2.smdb") {
        .ok(base_bytes) {
          _ = write_all("v1.smdb", base_bytes)
          _ = write_all("v1.smdb.wal", v1_wal)
          _ = sql.open("v1.smdb") {
            match sql.from(items) |> sql.all() {
              .ok(rows) {
                if rows.size > 0 {
                  print("v1_replay:{rows.size}:{rows[0].id}:{rows[0].name}")
                }
              }
              .err(e) { print("v1_replay_err:{e}") }
            }
          }
        }
        .err(e) { print("base_err:{e}") }
      }
    }
    .err(e) { print("read_wal_err:{e}") }
  }
}

fn metas_size_helper(wal_bytes: List[Byte]) -> Nat <Alloc> {
  match sql.inspect_wal(wal_bytes) {
    .ok(ms) { if ms.size > 0 { ms[0].byte_size } else { 0 } }
    .err(_) { 0 }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "v2_version:2");
    assert_eq!(lines[1], "v2_frames:2");
    assert_eq!(lines[2], "v2_f0:1:1000:1");
    assert_eq!(lines[3], "v2_f1:2:1500:1");
    assert_eq!(lines[4], "v2_corrupt:rejected");
    assert_eq!(lines[5], "v1_frames:1:1:0");
    assert_eq!(lines[6], "v1_replay:1:1:alpha");
}

fn sql_continuous_wal_replication_checkpoint_and_cold_boot_restore() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Note {
  id: Int
  body: str
}

fn main() <Console, Alloc> {
  notes: sql.Table[Note] = sql.table("notes")
  with sql.memory_backup_sink([])

  mut clock_ms: 0..4611686018427387904 = 1000
  cap = capture_telemetry {
    Time(
      now: {
        t = clock_ms
        if t < 1000000000 {
          clock_ms = t + 1000
        }
        instant(t)
      },
      sleep: fn(_) {},
      body: {
        with fs_memory([])
        cfg = sql.backup_config("gen-prod-1", checkpoint_frames: 3)
        rep_res = sql.open_replicated("app.smdb", cfg) {
          _ = sql.create_primary_index(notes, "pk_notes") { n -> n.id }
          _ = sql.insert(notes, Note(id: 1, body: "first"))
          // 2 frames written so far (index + insert 1) -> no snapshot yet
          objs_before = match sql.list("generations/gen-prod-1/snapshots/") {
            .ok(xs) { xs.size }
            .err(_) { 99 }
          }
          // 3rd frame triggers auto-checkpoint and atomic snapshot upload!
          _ = sql.insert(notes, Note(id: 2, body: "second"))
          objs_after = match sql.list("generations/gen-prod-1/snapshots/") {
            .ok(xs) { xs.size }
            .err(_) { 99 }
          }
          // 4th frame is post-checkpoint incremental WAL segment (epoch 1)
          _ = sql.insert(notes, Note(id: 3, body: "third"))
          (objs_before, objs_after)
        }
        match rep_res {
          .ok(((snaps_before, snaps_after), status)) {
            print("snaps:{snaps_before}:{snaps_after}")
            print("status:{status.gen_id}:{status.last_replicated_epoch}:{status.last_replicated_seq}:{status.pending_items}:{status.lag_bytes}")
          }
          .err(e) { print("rep_err:{e}") }
        }
      },
    )
  }
  _ = cap

  // Cold-boot restore into a completely empty local filesystem!
  with fs_memory([])
  match sql.restore("recovered.smdb", .latest) {
    .ok(report) {
      print("restore:{report.gen_id}:{report.restored_epoch}:{report.restored_seq}:{report.frames_replayed}")
    }
    .err(e) { print("restore_err:{e}") }
  }

  _ = sql.open_ro("recovered.smdb") {
    match sql.from(notes) |> sql.order_by(.asc) { n -> n.id } |> sql.all() {
      .ok(rows) {
        print("rows:{rows.size}")
        loop i in 0..rows.size {
          print("row:{rows[i].id}:{rows[i].body}")
        }
      }
      .err(e) { print("read_err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "snaps:0:1");
    assert_eq!(lines[1], "status:gen-prod-1:1:4:0:0");
    assert_eq!(lines[2], "restore:gen-prod-1:1:4:1");
    assert_eq!(lines[3], "rows:3");
    assert_eq!(lines[4], "row:1:first");
    assert_eq!(lines[5], "row:2:second");
    assert_eq!(lines[6], "row:3:third");
}

fn sql_point_in_time_recovery_by_sequence_and_timestamp() {
    let source = r#"
use std.console (Console, print)
use std.fs (Fs, memory as fs_memory)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Record {
  id: Int
  val: str
}

fn dump_db(path: str, tag: str, records: sql.Table[Record]) <Fs, Console, Alloc> {
  _ = sql.open_ro(path) {
    match sql.from(records) |> sql.order_by(.asc) { r -> r.id } |> sql.all() {
      .ok(rows) {
        mut s = "{tag}:{rows.size}"
        loop i in 0..rows.size {
          s = "{s},{rows[i].id}={rows[i].val}"
        }
        print(s)
      }
      .err(e) { print("{tag}:err:{e}") }
    }
  }
}

fn main() <Console, Alloc> {
  records: sql.Table[Record] = sql.table("records")
  with sql.memory_backup_sink([])

  mut clock_ms: 0..4611686018427387904 = 1000
  cap = capture_telemetry {
    Time(
      now: {
        t = clock_ms
        if t < 1000000000 {
          clock_ms = t + 1000
        }
        instant(t)
      },
      sleep: fn(_) {},
      body: {
        with fs_memory([])
        cfg = sql.backup_config("gen-pitr", checkpoint_frames: 3)
        _ = sql.open_replicated("pitr.smdb", cfg) {
          // seq 1, ts 1000
          _ = sql.insert(records, Record(id: 1, val: "v1"))
          // seq 2, ts 2000
          _ = sql.insert(records, Record(id: 2, val: "v2"))
          // seq 3, ts 3000 -> triggers checkpoint snapshot (epoch 1, seq 3, ts 3000)
          _ = sql.from(records) |> sql.where { r -> r.id == 1 } |> sql.update { r -> Record(..r, val: "v1_edit") }
          // seq 4, ts 4000 (epoch 1 WAL)
          _ = sql.insert(records, Record(id: 3, val: "v3"))
          // seq 5, ts 5000 (epoch 1 WAL)
          _ = sql.from(records) |> sql.where { r -> r.id == 2 } |> sql.delete()
        }
      },
    )
  }
  _ = cap

  // PITR to seq 2 (before update and checkpoint)
  with fs_memory([])
  match sql.restore("r_seq2.smdb", .at_seq(2)) {
    .ok(rep) { print("seq2_meta:{rep.restored_seq}:{rep.frames_replayed}") }
    .err(e) { print("seq2_err:{e}") }
  }
  dump_db("r_seq2.smdb", "seq2", records)

  // PITR to timestamp 3500ms (after seq 3 checkpoint at 3000ms, before seq 4 at 4000ms)
  match sql.restore("r_ts3500.smdb", .at_timestamp_ms(3500)) {
    .ok(rep) { print("ts3500_meta:{rep.restored_seq}:{rep.frames_replayed}") }
    .err(e) { print("ts3500_err:{e}") }
  }
  dump_db("r_ts3500.smdb", "ts3500", records)

  // PITR to seq 4 (after insert 3, before delete 2)
  match sql.restore("r_seq4.smdb", .at_seq(4)) {
    .ok(rep) { print("seq4_meta:{rep.restored_seq}:{rep.frames_replayed}") }
    .err(e) { print("seq4_err:{e}") }
  }
  dump_db("r_seq4.smdb", "seq4", records)

  // Restore latest (seq 5: row 2 deleted)
  match sql.restore("r_latest.smdb", .latest) {
    .ok(rep) { print("latest_meta:{rep.restored_seq}:{rep.frames_replayed}") }
    .err(e) { print("latest_err:{e}") }
  }
  dump_db("r_latest.smdb", "latest", records)
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "seq2_meta:2:2");
    assert_eq!(lines[1], "seq2:2,1=v1,2=v2");
    assert_eq!(lines[2], "ts3500_meta:3:0");
    assert_eq!(lines[3], "ts3500:2,1=v1_edit,2=v2");
    assert_eq!(lines[4], "seq4_meta:4:1");
    assert_eq!(lines[5], "seq4:3,1=v1_edit,2=v2,3=v3");
    assert_eq!(lines[6], "latest_meta:5:2");
    assert_eq!(lines[7], "latest:2,1=v1_edit,3=v3");
}

fn sql_backup_generation_id_conditional_put_and_s3_sink() {
    let source = r#"
use std.console (Console, print)
use std.fetch (Fetch, Reply)
use std.fs (memory as fs_memory)
use std.list (push)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Row {
  id: Int
  v: str
}

fn main() <Console, Alloc> {
  rows: sql.Table[Row] = sql.table("rows")

  // 1. Split-brain protection: pre-seed key for gen-shared epoch 0 seq 1 ts 1000
  pre_key = "generations/gen-shared/wal/00000000_0000000000000001_0000000000000001_0000000000001000.smwl"
  sentinel: List[Byte] = [1, 2, 3, 4]
  with sql.memory_backup_sink([sql.MemoryBackupObject(key: pre_key, data: sentinel)])

  cap = capture_telemetry {
    Time(
      now: { instant(1000) },
      sleep: fn(_) {},
      body: {
        with fs_memory([])
        cfg = sql.backup_config("gen-shared", checkpoint_frames: 16)
        sb_res = sql.open_replicated("sb.smdb", cfg) {
          _ = sql.insert(rows, Row(id: 1, v: "conflict"))
          ()
        }
        match sb_res {
          .ok((_, status)) {
            print("conflicts:{status.conflict_count}")
          }
          .err(e) { print("sb_err:{e}") }
        }
      },
    )
  }
  mut saw_conflict_log = false
  loop i in 0..cap.events.size {
    if cap.events[i].message == "sql.wal.replication_conflict" {
      saw_conflict_log = true
    }
  }
  print("conflict_log:{saw_conflict_log}")
  // Verify the existing object was NOT overwritten!
  match sql.get(pre_key) {
    .ok(bs) {
      if bs.size >= 4 {
        print("preserved:{bs.size}:{bs[0]}:{bs[3]}")
      }
    }
    .err(e) { print("get_err:{e}") }
  }

  // 2. S3/R2 BackupSink handler over mock Fetch
  mut seen_if_none_match = false
  mut seen_auth = false
  mut seen_delete = false
  mut put_calls: Nat = 0
  Fetch(
    send: fn(req) {
      match req {
        .put(u) {
          pc = put_calls
          if pc < 1000 {
            put_calls = pc + 1
          }
          loop i in 0..u.headers.size {
            (hn, hv) = u.headers[i]
            if "{hn}" == "if-none-match" and "{hv}" == "*" {
              seen_if_none_match = true
            }
            if "{hn}" == "authorization" and "{hv}" == "Bearer tok123" {
              seen_auth = true
            }
          }
          if put_calls == 1 {
            .ok(Reply(status: 200, headers: [], body: []))
          } else if put_calls == 2 {
            .ok(Reply(status: 412, headers: [], body: []))
          } else {
            .ok(Reply(status: 503, headers: [], body: []))
          }
        }
        .get(u) {
          if u.url == "http://s3.local/mybucket/db/missing.smdb" {
            .ok(Reply(status: 404, headers: [], body: []))
          } else if u.url == "http://s3.local/mybucket?list-type=2&prefix=db%2Fgenerations%2F" {
            xml = "<ListBucketResult><Contents><Key>db/generations/g1/snapshots/00000001_0000000000000001_0000000000001000.smdb</Key><Size>42</Size></Contents></ListBucketResult>"
            mut body_bs: List[Byte] = []
            raw = xml.bytes
            loop i in 0..raw.size {
              push(mut body_bs, raw[i])
            }
            .ok(Reply(status: 200, headers: [], body: body_bs))
          } else {
            .ok(Reply(status: 200, headers: [], body: [9, 8, 7]))
          }
        }
        .delete(_) {
          seen_delete = true
          .ok(Reply(status: 204, headers: [], body: []))
        }
        _ { .ok(Reply(status: 200, headers: [], body: [])) }
      }
    },
    body: {
      s3_cfg = sql.s3_config("http://s3.local", "mybucket", prefix: "db", auth_header: "Bearer tok123")
      with sql.s3_backup_sink(s3_cfg)
      r1 = sql.put_if_absent("k1", [1, 2])
      r2 = sql.put_if_absent("k1", [1, 2])
      r3 = sql.put_if_absent("k2", [3])
      r4 = sql.get("missing.smdb")
      r5 = sql.list("generations/")
      r6 = sql.remove("k1")
      ok1 = match r1 {
        .ok(_) { true }
        _ { false }
      }
      ok2 = match r2 {
        .err(.already_exists(_)) { true }
        _ { false }
      }
      ok3 = match r3 {
        .err(.transient(_)) { true }
        _ { false }
      }
      ok4 = match r4 {
        .err(.not_found(_)) { true }
        _ { false }
      }
      ok5 = match r5 {
        .ok(xs) { xs.size == 1 and xs[0].key == "generations/g1/snapshots/00000001_0000000000000001_0000000000001000.smdb" and xs[0].size == 42 }
        _ { false }
      }
      ok6 = match r6 {
        .ok(_) { true }
        _ { false }
      }
      print("s3_results:{ok1}:{ok2}:{ok3}:{ok4}:{ok5}:{ok6}")
    },
  )
  print("s3_headers:{seen_if_none_match}:{seen_auth}:{seen_delete}")
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "conflicts:1");
    assert_eq!(lines[1], "conflict_log:true");
    assert_eq!(lines[2], "preserved:4:1:4");
    assert_eq!(lines[3], "s3_results:true:true:true:true:true:true");
    assert_eq!(lines[4], "s3_headers:true:true:true");
}

fn sql_replication_non_blocking_retry_queue_telemetry_and_retention_pruning() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Ev {
  id: Int
  msg: str
}

fn main() <Console, Alloc> {
  evs: sql.Table[Ev] = sql.table("evs")
  with sql.memory_backup_sink([])
  with fs_memory([])

  // 1. Transient outage: first 2 puts fail, commits must NOT fail or block!
  mut clock_ms: 0..4611686018427387904 = 1000
  cap = capture_telemetry {
    Time(
      now: { instant(clock_ms) },
      sleep: fn(_) {},
      body: {
        cfg = sql.backup_config(
          "gen-retry",
          retention_ms: 3000,
          min_snapshots_to_keep: 1,
          base_backoff_ms: 100,
          max_backoff_ms: 1000,
          checkpoint_frames: 2,
        )
        // Simulate 2 transient put failures during writes
        mut rep = sql.fail_next_backup_puts(2) {
          mut r = sql.start_replicator("retry.smdb", cfg)
          _ = sql.open_replicated_with("retry.smdb", mut r) {
            r1 = sql.insert(evs, Ev(id: 1, msg: "during_outage_1"))
            r2 = sql.insert(evs, Ev(id: 2, msg: "during_outage_2"))
            ok1 = match r1 {
              .ok(_) { true }
              .err(_) { false }
            }
            ok2 = match r2 {
              .ok(_) { true }
              .err(_) { false }
            }
            print("commits_ok:{ok1}:{ok2}")
          }
          r
        }
        st_during = sql.replication_status(rep)
        print("during_lag:{st_during.pending_items > 0}:{st_during.lag_bytes > 0}")

        // Advance clock past exponential backoff (100ms) and flush retry queue
        clock_ms = 2000
        st_after = sql.flush_replicator(mut rep)
        print("after_flush:{st_after.pending_items}:{st_after.lag_bytes}:{st_after.last_replicated_epoch}:{st_after.last_replicated_seq}")

        // 2. Write two more checkpoints at t=2500 and t=10000 to trigger retention pruning
        clock_ms = 2500
        _ = sql.open_replicated_with("retry.smdb", mut rep) {
          _ = sql.insert(evs, Ev(id: 3, msg: "batch2_a"))
          _ = sql.insert(evs, Ev(id: 4, msg: "batch2_b"))
        }
        clock_ms = 10000
        _ = sql.open_replicated_with("retry.smdb", mut rep) {
          _ = sql.insert(evs, Ev(id: 5, msg: "batch3_a"))
          _ = sql.insert(evs, Ev(id: 6, msg: "batch3_b"))
        }
        st_final = sql.replication_status(rep)
        print("pruned:{st_final.pruned_objects > 0}:{st_final.last_replicated_epoch}")
      },
    )
  }

  // Verify telemetry captured both non-zero lag during outage and zero lag after recovery
  mut saw_nonzero_lag = false
  mut saw_zero_lag = false
  mut saw_retry_warn = false
  mut saw_epoch_metric = false
  loop i in 0..cap.events.size {
    ev = cap.events[i]
    if ev.message == "sql.wal.replication_retry" {
      saw_retry_warn = true
    }
    if ev.message == "sql.wal.replication_metrics" {
      loop a in 0..ev.attrs.size {
        if ev.attrs[a].key == "wal_replication_lag_bytes" {
          match ev.attrs[a].value {
            .integer(n) {
              if n > 0 { saw_nonzero_lag = true }
              if n == 0 { saw_zero_lag = true }
            }
            _ {}
          }
        }
        if ev.attrs[a].key == "last_replicated_epoch" {
          saw_epoch_metric = true
        }
      }
    }
  }
  print("telemetry:{saw_retry_warn}:{saw_nonzero_lag}:{saw_zero_lag}:{saw_epoch_metric}")

  // Verify latest restore still succeeds with all 6 rows after retention pruning
  with fs_memory([])
  match sql.restore("pruned_restored.smdb", .latest) {
    .ok(_) {
      _ = sql.open_ro("pruned_restored.smdb") {
        match sql.from(evs) |> sql.count() {
          .ok(n) { print("restored_count:{n}") }
          .err(e) { print("count_err:{e}") }
        }
      }
    }
    .err(e) { print("restore_err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "commits_ok:true:true");
    assert_eq!(lines[1], "during_lag:true:true");
    assert_eq!(lines[2], "after_flush:0:0:1:2");
    assert_eq!(lines[3], "pruned:true:3");
    assert_eq!(lines[4], "telemetry:true:true:true:true");
    assert_eq!(lines[5], "restored_count:6");
}

fn sql_restore_rejects_corrupted_snapshot_and_wal_checksums() {
    let source = r#"
use std.bits (bit_xor)
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.list (push)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Item {
  id: Int
  v: str
}

fn flip_byte(bs: List[Byte], at: Nat) -> List[Byte] <Alloc> {
  mut acc: List[Byte] = []
  loop i in 0..bs.size {
    if i == at {
      push(mut acc, bit_xor(bs[i], 255))
    } else {
      push(mut acc, bs[i])
    }
  }
  acc
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  with sql.memory_backup_sink([])

  mut clock_ms: 0..4611686018427387904 = 1000
  cap = capture_telemetry {
    Time(
      now: {
        t = clock_ms
        if t < 1000000000 {
          clock_ms = t + 1000
        }
        instant(t)
      },
      sleep: fn(_) {},
      body: {
        with fs_memory([])
        cfg = sql.backup_config("gen-corrupt", checkpoint_frames: 2)
        _ = sql.open_replicated("c.smdb", cfg) {
          _ = sql.insert(items, Item(id: 1, v: "a"))
          _ = sql.insert(items, Item(id: 2, v: "b"))
          _ = sql.insert(items, Item(id: 3, v: "c"))
        }
      },
    )
  }
  _ = cap

  // Corrupt the post-checkpoint WAL segment and verify restore rejects it
  match sql.list("generations/gen-corrupt/wal/") {
    .ok(wals) {
      if wals.size > 0 {
        wal_key = wals[wals.size - 1].key
        match sql.get(wal_key) {
          .ok(orig_wal) {
            _ = sql.put(wal_key, flip_byte(orig_wal, 12))
            with fs_memory([])
            match sql.restore("bad_wal.smdb", .latest) {
              .ok(_) { print("bad_wal:unexpected_ok") }
              .err(_) { print("bad_wal:rejected") }
            }
            // Restore good WAL
            _ = sql.put(wal_key, orig_wal)
          }
          .err(e) { print("wal_get_err:{e}") }
        }
      }
    }
    .err(e) { print("wal_list_err:{e}") }
  }

  // Corrupt the snapshot and verify restore rejects it
  match sql.list("generations/gen-corrupt/snapshots/") {
    .ok(snaps) {
      if snaps.size > 0 {
        snap_key = snaps[snaps.size - 1].key
        match sql.get(snap_key) {
          .ok(orig_snap) {
            _ = sql.put(snap_key, flip_byte(orig_snap, 10))
            with fs_memory([])
            match sql.restore("bad_snap.smdb", .latest) {
              .ok(_) { print("bad_snap:unexpected_ok") }
              .err(_) { print("bad_snap:rejected") }
            }
          }
          .err(e) { print("snap_get_err:{e}") }
        }
      }
    }
    .err(e) { print("snap_list_err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "bad_wal:rejected");
    assert_eq!(lines[1], "bad_snap:rejected");
}

fn sql_pruning_preserves_pitr_anchor_wal_segments() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Item {
  id: Int
  v: str
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  with sql.memory_backup_sink([])
  with fs_memory([])

  // retention_ms = 5000. At t=10000, cutoff = 5000.
  // Epoch 1 snapshot at t=1000 is the PITR anchor for [5000, 10000].
  // Epoch 1 WAL at t=2000 (seq 3) is < cutoff, but belongs to oldest_kept_epoch (1),
  // so pruning MUST keep it to allow PITR to t=5500 without a sequence gap!
  mut clock_ms: 0..4611686018427387904 = 1000
  cap = capture_telemetry {
    Time(
      now: { instant(clock_ms) },
      sleep: fn(_) {},
      body: {
        cfg = sql.backup_config(
          "gen-anchor",
          retention_ms: 5000,
          min_snapshots_to_keep: 1,
          checkpoint_frames: 2,
        )
        mut rep = sql.start_replicator("anchor.smdb", cfg)
        // Epoch 0 -> Epoch 1 snapshot at t=1000 (seq 1, 2)
        clock_ms = 1000
        _ = sql.open_replicated_with("anchor.smdb", mut rep) {
          _ = sql.insert(items, Item(id: 1, v: "a"))
          _ = sql.insert(items, Item(id: 2, v: "b"))
        }
        // Epoch 1 WAL frame seq 3 at t=2000 (< cutoff 5000!), then seq 4 at t=6000 -> Epoch 2 snapshot
        _ = sql.open_replicated_with("anchor.smdb", mut rep) {
          clock_ms = 2000
          _ = sql.insert(items, Item(id: 3, v: "c"))
          clock_ms = 6000
          _ = sql.insert(items, Item(id: 4, v: "d"))
        }
        // Epoch 2 WAL frames seq 5, 6 at t=10000 -> Epoch 3 snapshot (triggers pruning with cutoff=5000)
        clock_ms = 10000
        _ = sql.open_replicated_with("anchor.smdb", mut rep) {
          _ = sql.insert(items, Item(id: 5, v: "e"))
          _ = sql.insert(items, Item(id: 6, v: "f"))
        }
      },
    )
  }
  _ = cap

  // PITR to t=5500 (inside [5000, 10000]) needs anchor snapshot ep=1 (seq 2, t=1000) + ep=1 WAL seq 3 (t=2000)
  with fs_memory([])
  match sql.restore("pitr_anchor.smdb", .at_timestamp_ms(5500)) {
    .ok(rep) {
      print("pitr_ok:{rep.restored_epoch}:{rep.restored_seq}:{rep.frames_replayed}")
      _ = sql.open_ro("pitr_anchor.smdb") {
        match sql.from(items) |> sql.count() {
          .ok(n) { print("pitr_count:{n}") }
          .err(e) { print("count_err:{e}") }
        }
      }
    }
    .err(e) { print("pitr_err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "pitr_ok:1:3:1");
    assert_eq!(lines[1], "pitr_count:3");
}

fn sql_retry_queue_fifo_ordering_and_stalled_status() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Row {
  id: Int
  v: str
}

fn main() <Console, Alloc> {
  rows: sql.Table[Row] = sql.table("rows")
  with sql.memory_backup_sink([])
  with fs_memory([])

  mut clock_ms: 0..4611686018427387904 = 1000
  cap = capture_telemetry {
    Time(
      now: { instant(clock_ms) },
      sleep: fn(_) {},
      body: {
        cfg = sql.backup_config(
          "gen-fifo",
          max_retries: 2,
          base_backoff_ms: 500,
          max_backoff_ms: 1000,
          checkpoint_frames: 16,
        )
        with sql.fail_next_backup_puts(2)
        // Frame 1 fails transiently (fail 1/2) -> stays at head in backoff until t=1500.
        // Frames 2 and 3 MUST NOT be uploaded out of order ahead of frame 1!
        mut rep = sql.start_replicator("fifo.smdb", cfg)
        _ = sql.open_replicated_with("fifo.smdb", mut rep) {
          _ = sql.insert(rows, Row(id: 1, v: "one"))
          _ = sql.insert(rows, Row(id: 2, v: "two"))
          _ = sql.insert(rows, Row(id: 3, v: "three"))
        }
        st1 = sql.replication_status(rep)
        objs1 = match sql.list("generations/gen-fifo/") {
          .ok(xs) { xs.size }
          .err(_) { 99 }
        }
        print("after_fail1:{st1.last_replicated_seq}:{st1.pending_items}:{objs1}:{st1.stalled}")

        // Before backoff window expires (t=1200), flush must keep FIFO blocked
        clock_ms = 1200
        st2 = sql.flush_replicator(mut rep)
        print("before_backoff:{st2.last_replicated_seq}:{st2.pending_items}")

        // Second failure (fail 2/2) reaches max_retries=2 -> marks stalled=true, does NOT drop frame 1!
        clock_ms = 1600
        st3 = sql.flush_replicator(mut rep)
        print("stalled:{st3.stalled}:{st3.last_error.size > 0}:{st3.pending_items}:{st3.last_replicated_seq}")

        // Once sink recovers and backoff elapses, all 3 frames drain in strict FIFO order!
        clock_ms = 3000
        st4 = sql.flush_replicator(mut rep)
        print("recovered:{st4.stalled}:{st4.pending_items}:{st4.last_replicated_seq}")
      },
    )
  }
  _ = cap

  with fs_memory([])
  match sql.restore("fifo_restored.smdb", .latest) {
    .ok(report) { print("restored:{report.restored_seq}:{report.frames_replayed}") }
    .err(e) { print("restore_err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "after_fail1:0:3:0:false");
    assert_eq!(lines[1], "before_backoff:0:3");
    assert_eq!(lines[2], "stalled:true:true:3:0");
    assert_eq!(lines[3], "recovered:false:0:3");
    assert_eq!(lines[4], "restored:3:3");
}

fn sql_restore_rejects_sequence_gaps_and_handles_timestamp_pitr_multi_gen() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

struct Row {
  id: Int
  v: str
}

fn main() <Console, Alloc> {
  rows: sql.Table[Row] = sql.table("rows")
  with sql.memory_backup_sink([])

  // 1. Sequence gap rejection: write seq 1, 2, 3, delete seq 2 from sink -> restore MUST reject!
  mut clock_ms: 0..4611686018427387904 = 1000
  cap1 = capture_telemetry {
    Time(
      now: { instant(clock_ms) },
      sleep: fn(_) {},
      body: {
        with fs_memory([])
        cfg = sql.backup_config("gen-gap", checkpoint_frames: 16)
        _ = sql.open_replicated("gap.smdb", cfg) {
          clock_ms = 1000
          _ = sql.insert(rows, Row(id: 1, v: "a"))
          clock_ms = 2000
          _ = sql.insert(rows, Row(id: 2, v: "b"))
          clock_ms = 3000
          _ = sql.insert(rows, Row(id: 3, v: "c"))
        }
      },
    )
  }
  _ = cap1
  _ = sql.remove("generations/gen-gap/wal/00000000_0000000000000002_0000000000000002_0000000000002000.smwl")
  with fs_memory([])
  match sql.restore("gap_out.smdb", .latest, gen_id: .some("gen-gap")) {
    .ok(_) { print("gap:unexpected_ok") }
    .err(_) { print("gap:rejected") }
  }

  // 2. Prefix replay under .at_timestamp_ms with clock skew (t=1000, t=3000, t=2000):
  //    .at_timestamp_ms(2500) MUST stop at seq 1 and NOT apply seq 3!
  cap2 = capture_telemetry {
    Time(
      now: { instant(clock_ms) },
      sleep: fn(_) {},
      body: {
        with fs_memory([])
        cfg = sql.backup_config("gen-skew", checkpoint_frames: 16)
        _ = sql.open_replicated("skew.smdb", cfg) {
          clock_ms = 1000
          _ = sql.insert(rows, Row(id: 1, v: "s1"))
          clock_ms = 3000
          _ = sql.insert(rows, Row(id: 2, v: "s2"))
          clock_ms = 2000
          _ = sql.insert(rows, Row(id: 3, v: "s3"))
        }
      },
    )
  }
  _ = cap2
  match sql.restore("skew_out.smdb", .at_timestamp_ms(2500), gen_id: .some("gen-skew")) {
    .ok(rep) { print("skew:{rep.restored_seq}:{rep.frames_replayed}") }
    .err(e) { print("skew_err:{e}") }
  }

  // 3. Multi-generation auto-selection with .at_timestamp_ms:
  //    gen-old has t=1000, 2000; gen-new has t=5000, 6000.
  //    restore(.at_timestamp_ms(2500)) with gen_id: .none MUST pick gen-old!
  with sql.memory_backup_sink([])
  cap3 = capture_telemetry {
    Time(
      now: { instant(clock_ms) },
      sleep: fn(_) {},
      body: {
        with fs_memory([])
        _ = sql.open_replicated("old.smdb", sql.backup_config("gen-old", checkpoint_frames: 16)) {
          clock_ms = 1000
          _ = sql.insert(rows, Row(id: 1, v: "old1"))
          clock_ms = 2000
          _ = sql.insert(rows, Row(id: 2, v: "old2"))
        }
        with fs_memory([])
        _ = sql.open_replicated("new.smdb", sql.backup_config("gen-new", checkpoint_frames: 16)) {
          clock_ms = 5000
          _ = sql.insert(rows, Row(id: 10, v: "new1"))
          clock_ms = 6000
          _ = sql.insert(rows, Row(id: 11, v: "new2"))
          clock_ms = 7000
          _ = sql.insert(rows, Row(id: 12, v: "new3"))
        }
      },
    )
  }
  _ = cap3
  match sql.restore("multi_out.smdb", .at_timestamp_ms(2500)) {
    .ok(rep) { print("multi_gen:{rep.gen_id}:{rep.restored_seq}:{rep.frames_replayed}") }
    .err(e) { print("multi_err:{e}") }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "gap:rejected");
    assert_eq!(lines[1], "skew:1:1");
    assert_eq!(lines[2], "multi_gen:gen-old:2:2");
}

fn sql_s3_list_pagination_percent_encoding_and_sync_replicator() {
    let source = r#"
use std.console (Console, print)
use std.fetch (Fetch, Reply)
use std.fs (memory as fs_memory)
use std.list (push)
use std.sql
use std.telemetry (capture as capture_telemetry)
use std.time (Time, instant)

fn bytes_of_str(s: str) -> List[Byte] <Alloc> {
  mut acc: List[Byte] = []
  raw = s.bytes
  loop i in 0..raw.size {
    push(mut acc, raw[i])
  }
  acc
}

fn main() <Console, Alloc> {
  // 1. S3 ListObjectsV2 pagination + percent-encoding of prefix & continuation-token
  mut page1_ok = false
  mut page2_ok = false
  Fetch(
    send: fn(req) {
      match req {
        .get(u) {
          if u.url == "http://s3.local/bkt?list-type=2&prefix=p%2Fgenerations%2F" {
            page1_ok = true
            xml1 = "<ListBucketResult><IsTruncated>true</IsTruncated><NextContinuationToken>tok+1/2=3</NextContinuationToken><Contents><Key>p/generations/g1/wal/a.smwl</Key><Size>10</Size></Contents></ListBucketResult>"
            .ok(Reply(status: 200, headers: [], body: bytes_of_str(xml1)))
          } else if u.url == "http://s3.local/bkt?list-type=2&prefix=p%2Fgenerations%2F&continuation-token=tok%2B1%2F2%3D3" {
            page2_ok = true
            xml2 = "<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>p/generations/g1/wal/b.smwl</Key><Size>20</Size></Contents></ListBucketResult>"
            .ok(Reply(status: 200, headers: [], body: bytes_of_str(xml2)))
          } else {
            .ok(Reply(status: 404, headers: [], body: []))
          }
        }
        _ { .ok(Reply(status: 200, headers: [], body: [])) }
      }
    },
    body: {
      cfg = sql.s3_config("http://s3.local", "bkt", prefix: "p")
      with sql.s3_backup_sink(cfg)
      match sql.list("generations/") {
        .ok(objs) {
          if objs.size == 2 {
            print("s3_pages:{objs.size}:{objs[0].key}:{objs[1].key}")
          } else {
            print("s3_pages:wrong:{objs.size}")
          }
        }
        .err(e) { print("s3_pages_err:{e}") }
      }
    },
  )
  print("s3_urls:{page1_ok}:{page2_ok}")

  // 2. sync_replicator called twice on an epoch-0 DB does NOT re-enqueue initial snapshot
  with fs_memory([])
  with sql.memory_backup_sink([])
  _ = sql.open("empty.smdb") { () }
  _ = sql.checkpoint("empty.smdb")
  cap = capture_telemetry {
    Time(
      now: { instant(1000) },
      sleep: fn(_) {},
      body: {
        mut rep = sql.start_replicator("empty.smdb", sql.backup_config("gen-sync"))
        _ = sql.sync_replicator(mut rep)
        st2_res = sql.sync_replicator(mut rep)
        match st2_res {
          .ok(st) {
            snaps = match sql.list("generations/gen-sync/snapshots/") {
              .ok(xs) { xs.size }
              .err(_) { 99 }
            }
            print("sync_idempotent:{snaps}:{st.conflict_count}:{st.pending_items}")
          }
          .err(e) { print("sync_err:{e}") }
        }
      },
    )
  }
  _ = cap
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "s3_pages:2:generations/g1/wal/a.smwl:generations/g1/wal/b.smwl");
    assert_eq!(lines[1], "s3_urls:true:true");
    assert_eq!(lines[2], "sync_idempotent:1:0:0");
}

fn sql_query_fragment_under_handlers() {
    let source = r#"
use std.console (Console, print)
use std.fs (memory as fs_memory)
use std.sql

struct Item {
  id: Int
  name: str
}

fn load_items() -> Result[List[Item], sql.Error] <sql.SqlRo, Alloc> {
  f = sql.fragment("SELECT id, name FROM items WHERE id > ")
    |> sql.param(0)
  sql.query_fragment(f)
}

fn load_items_rw() -> Result[List[Item], sql.Error] <sql.Sql, Alloc> {
  f = sql.fragment("SELECT id, name FROM items")
  sql.query_fragment(f)
}

fn main() <Console, Alloc> {
  mut calls: 0..100 = 0
  sql.SqlRo(
    query: fn(stmt) {
      c = calls
      if c < 99 {
        calls = c + 1
      }
      match stmt {
        .fragment(frag) {
          rendered = sql.render_fragment_sqlite(frag)
          row = sql.RowData(columns: [
            sql.ColumnValue(name: "id", value: .integer(42)),
            sql.ColumnValue(name: "name", value: .text(rendered.sql)),
          ])
          .ok([row])
        }
        _ { .ok([]) }
      }
    },
    body: {
      match load_items() {
        .ok(items) {
          if items.size == 1 {
            print("custom:{items[0].id}:{items[0].name}")
          } else {
            print("custom:wrong:{items.size}")
          }
        }
        .err(e) { print("custom:err:{e}") }
      }
    },
  )
  print("calls:{calls}")

  with sql.memory()
  match load_items_rw() {
    .ok(_) { print("mem:ok") }
    .err(e) { print("mem:err:{e}") }
  }

  with fs_memory([])
  _ = sql.open("test.smdb") {
    match load_items_rw() {
      .ok(_) { print("open:ok") }
      .err(e) { print("open:err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "custom:42:SELECT id, name FROM items WHERE id > ?");
    assert_eq!(lines[1], "calls:1");
    assert!(
        lines[2].starts_with("mem:err:"),
        "expected sql.memory() to return an error for raw fragment, got: {}",
        lines[2]
    );
    assert!(
        lines[3].starts_with("open:err:"),
        "expected sql.open() to return an error for raw fragment, got: {}",
        lines[3]
    );
}

const TOP_CONST_AND_UPDATE_SOME_SOURCE: &str = r#"
use std.console (Console, print)
use std.sql
use std.sql (Sql)

DELETED = "deleted"
ACTIVE: str = "active"
MIN_PRIO = 2
MAX_PRIO: Int = 10
FLAG_ON = true

struct Event {
  id: Int
  status: str
  priority: Int
  active: bool
  deleted_at: Option[str]
}

fn opt_text(v: Option[str]) -> str {
  match v {
    .some(s) { s }
    .none { "none" }
  }
}

fn run_case() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  events: sql.Table[Event] = sql.table("events")

  try sql.insert(events, Event(id: 1, status: ACTIVE, priority: 5, active: true, deleted_at: .none))
  try sql.insert(events, Event(id: 2, status: DELETED, priority: 5, active: true, deleted_at: .some("2026-01-01")))
  try sql.insert(events, Event(id: 3, status: ACTIVE, priority: 1, active: true, deleted_at: .none))
  try sql.insert(events, Event(id: 4, status: ACTIVE, priority: 8, active: false, deleted_at: .none))

  // Top-level str, Int, and bool constants in sql.where
  live = try (sql.from(events)
    |> sql.where { e -> e.status != DELETED and e.priority >= MIN_PRIO and e.priority <= MAX_PRIO and e.active == FLAG_ON }
    |> sql.all())
  if live.size >= 1 {
    print("live:{live.size}:{live[0].id}")
  }

  // Top-level constants inside sql.in_list
  in_rows = try (sql.from(events)
    |> sql.where { e -> sql.in_list(e.status, [ACTIVE, DELETED]) and e.priority >= MIN_PRIO }
    |> sql.order_by(.asc) { e -> e.id }
    |> sql.all())
  print("in_list:{in_rows.size}")

  // Top-level str constant + dot-shorthand .some(x) in sql.update
  now_iso = "2026-05-01"
  upd_n = try (sql.from(events)
    |> sql.where { e -> e.id == 1 }
    |> sql.update { e -> Event(..e, status: DELETED, deleted_at: .some(now_iso)) })
  e1 = try (sql.from(events) |> sql.where { e -> e.id == 1 } |> sql.one())
  print("soft_del:{upd_n}:{e1.status}:{opt_text(e1.deleted_at)}")

  // Dot-shorthand .some(x) in sql.where
  matched = try (sql.from(events)
    |> sql.where { e -> e.deleted_at == .some(now_iso) }
    |> sql.all())
  if matched.size >= 1 {
    print("where_some:{matched.size}:{matched[0].id}")
  }

  // Dot-shorthand .none in sql.update
  clr_n = try (sql.from(events)
    |> sql.where { e -> e.id == 1 }
    |> sql.update { e -> Event(..e, status: ACTIVE, deleted_at: .none) })
  e1_restored = try (sql.from(events) |> sql.where { e -> e.id == 1 } |> sql.one())
  print("restored:{clr_n}:{e1_restored.status}:{opt_text(e1_restored.deleted_at)}")

  // Dot-shorthand .some(literal) in sql.update_returning
  ret_rows = try (sql.from(events)
    |> sql.where { e -> e.id == 3 }
    |> sql.update_returning { e -> Event(..e, deleted_at: .some("2026-06-01")) })
  if ret_rows.size >= 1 {
    print("ret_some:{ret_rows.size}:{opt_text(ret_rows[0].deleted_at)}")
  }

  .ok(())
}

fn main() <Console, Alloc> {
  sql.memory {
    match run_case() {
      .ok(_) {}
      .err(e) { print("err:{e}") }
    }
  }
}
"#;

const TOP_CONST_AND_UPDATE_SOME_EXPECTED: &str = concat!(
    "live:1:1\n",
    "in_list:3\n",
    "soft_del:1:deleted:2026-05-01\n",
    "where_some:1:1\n",
    "restored:1:active:none\n",
    "ret_some:1:2026-06-01\n",
);

fn sql_where_top_level_constants_and_update_some_shorthand() {
    let out = run_eval(TOP_CONST_AND_UPDATE_SOME_SOURCE);
    assert_eq!(out, TOP_CONST_AND_UPDATE_SOME_EXPECTED);
}

fn sql_where_top_level_constants_and_update_some_shorthand_native() {
    let runnable: Vec<Target> = targets::runnable();
    for target in runnable {
        let bytes = targets::build(TOP_CONST_AND_UPDATE_SOME_SOURCE.as_bytes(), target)
            .unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout, TOP_CONST_AND_UPDATE_SOME_EXPECTED);
    }
}

fn sql_update_error_reports_sane_position() {
    // 1. Type error before splicing (wrong field type inside sql.update).
    let pre_splice = r#"
use std.sql
use std.sql (Sql)

struct Task {
  id: Int
  title: str
}

fn bad(tasks: sql.Table[Task]) -> Result[Nat, sql.Error] <Sql, Alloc> {
  sql.from(tasks)
    |> sql.update { t -> Task(..t, title: 123) }
}

fn main() <Alloc> {
  sql.memory {
    tasks: sql.Table[Task] = sql.table("tasks")
    _ = bad(tasks)
  }
}
"#;

    // 2. Type error after splicing (nested `.some(.none)` passes pre-splice check
    //    against `Option[Option[str]]`, then fails type inference inside the
    //    spliced `param_expr(.none)` call).
    let post_splice = r#"
use std.sql
use std.sql (Sql)

struct Nested {
  id: Int
  note: Option[Option[str]]
}

fn bad(rows: sql.Table[Nested]) -> Result[Nat, sql.Error] <Sql, Alloc> {
  sql.from(rows)
    |> sql.update { r -> Nested(..r, note: .some(.none)) }
}

fn main() <Alloc> {
  sql.memory {
    rows: sql.Table[Nested] = sql.table("nested")
    _ = bad(rows)
  }
}
"#;

    for (label, source) in [("pre_splice", pre_splice), ("post_splice", post_splice)] {
        let lines: Vec<&str> = source.lines().collect();
        let errors = check(source.as_bytes())
            .err()
            .unwrap_or_else(|| panic!("{label}: expected compile-time error, but checked cleanly"));
        assert!(!errors.is_empty(), "{label}: expected at least one error");
        for e in &errors {
            assert!(
                e.pos.line >= 1 && e.pos.line <= lines.len(),
                "{label}: line out of range in error: {e}"
            );
            let line_len = lines[e.pos.line - 1].chars().count();
            assert!(
                e.pos.col >= 1 && e.pos.col <= line_len + 1,
                "{label}: garbled column {} (line length {line_len}) in error: {e}",
                e.pos.col
            );
        }
    }
}

const SQL_FIRST_AND_UPDATE_EXPRS_SOURCE: &str = r#"
use std.console (Console, print)
use std.fs
use std.sql
use std.sql (Sql, SqlRo)

struct Thread {
  id: Int
  bucket: str
  is_spam: bool
  message_count: Int
  triaged_message_count: Int
  priority: Int
  first_seen_at: Option[str]
  label: str
}

fn find_first_ro(threads: sql.Table[Thread], min_id: Int) -> Result[Option[Thread], sql.Error] <SqlRo, Alloc> {
  sql.from(threads)
    |> sql.where { t -> t.id >= min_id }
    |> sql.order_by(.asc) { t -> t.id }
    |> sql.first()
}

fn fmt_opt(o: Option[str]) -> str {
  match o {
    .some(s) { s }
    .none { "none" }
  }
}

fn run_demo() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  threads: sql.Table[Thread] = sql.table("threads")

  // 1. sql.first() on empty/untouched table -> .none
  f0 = try (sql.from(threads) |> sql.first())
  match f0 {
    .none { print("first_empty:none") }
    .some(r) { print("first_empty:some:{r.id}") }
  }

  try sql.insert(threads, Thread(
    id: 1, bucket: "inbox", is_spam: false, message_count: 5,
    triaged_message_count: 0, priority: 0, first_seen_at: .none, label: "",
  ))
  try sql.insert(threads, Thread(
    id: 2, bucket: "inbox", is_spam: true, message_count: 3,
    triaged_message_count: 1, priority: 1, first_seen_at: .some("2026-01-01"), label: "",
  ))
  try sql.insert(threads, Thread(
    id: 3, bucket: "sent", is_spam: false, message_count: 0,
    triaged_message_count: 0, priority: 2, first_seen_at: .none, label: "",
  ))

  // 2. sql.first() with 0 matching rows, 1 matching row, >1 matching rows, LIMIT 0, and SqlRo
  f_miss = try (sql.from(threads) |> sql.where { t -> t.id == 99 } |> sql.first())
  match f_miss {
    .none { print("first_miss:none") }
    .some(r) { print("first_miss:some:{r.id}") }
  }

  f_one = try (sql.from(threads) |> sql.where { t -> t.id == 2 } |> sql.first())
  match f_one {
    .some(r) { print("first_one:{r.id}:{r.bucket}") }
    .none { print("first_one:none") }
  }

  f_many = try (sql.from(threads) |> sql.order_by(.desc) { t -> t.id } |> sql.first())
  match f_many {
    .some(r) { print("first_many:{r.id}:{r.bucket}") }
    .none { print("first_many:none") }
  }

  f_zero = try (sql.from(threads) |> sql.limit(0) |> sql.first())
  match f_zero {
    .none { print("first_limit0:none") }
    .some(r) { print("first_limit0:some:{r.id}") }
  }

  f_ro = try sql.read_only { find_first_ro(threads, 2) }
  match f_ro {
    .some(r) { print("first_ro:{r.id}") }
    .none { print("first_ro:none") }
  }

  // 3. sql.update with column-to-column ref, if/else, chained else if, arithmetic, and sql.coalesce
  now = "2026-06-15"
  _ = try (sql.from(threads)
    |> sql.update { r ->
      Thread(
        ..r,
        triaged_message_count: r.message_count,
        bucket: if r.is_spam { "spam" } else if r.bucket == "sent" { "archive" } else { "inbox" },
        message_count: if r.message_count > 0 { r.message_count - 1 } else { 0 },
        first_seen_at: .some(sql.coalesce(r.first_seen_at, now)),
        label: match r.priority {
          0 { "low" }
          1 { "med" }
          _ { "high" }
        },
      )
    })

  rows1 = try (sql.from(threads) |> sql.order_by(.asc) { t -> t.id } |> sql.all())
  loop i in 0..rows1.size {
    r = rows1[i]
    print("u1:{r.id}:{r.bucket}:{r.message_count}:{r.triaged_message_count}:{fmt_opt(r.first_seen_at)}:{r.label}")
  }

  // 4. sql.update_returning with Option match (COALESCE & CASE WHEN), string match, bool match, ?? and arithmetic
  updated = try (sql.from(threads)
    |> sql.where { t -> t.id == 1 or t.id == 2 }
    |> sql.update_returning { r ->
      Thread(
        ..r,
        bucket: match r.bucket {
          "inbox" { "triaged" }
          "spam" { "junk" }
          _ { r.bucket }
        },
        label: match r.is_spam {
          true { "flagged" }
          false { r.first_seen_at ?? "unknown" }
        },
        priority: if r.priority >= 0 and r.priority < 1000000 and r.triaged_message_count >= 0 and r.triaged_message_count < 1000000 { r.priority + r.triaged_message_count } else { r.priority },
      )
    })
  loop i in 0..updated.size {
    r = updated[i]
    print("u2:{r.id}:{r.bucket}:{r.priority}:{r.label}")
  }

  // 5. match on Option with non-trivial .some(v) arm + sql.do_update with arithmetic & coalesce
  _ = try (sql.from(threads)
    |> sql.where { t -> t.id == 3 }
    |> sql.update { r ->
      Thread(
        ..r,
        first_seen_at: match r.first_seen_at {
          .some(v) { .some(v) }
          .none { .some("fallback") }
        },
        label: match r.first_seen_at {
          .none { "was_none" }
          .some(_) { "was_some" }
        },
      )
    })

  r3 = try (sql.from(threads) |> sql.where { t -> t.id == 3 } |> sql.one())
  print("u3:{r3.id}:{fmt_opt(r3.first_seen_at)}:{r3.label}")

  up = try (sql.upsert(
    threads,
    Thread(
      id: 1, bucket: "incoming", is_spam: false, message_count: 10,
      triaged_message_count: 0, priority: 0, first_seen_at: .some("2026-07-01"), label: "new",
    ),
    on_conflict: { t -> t.id },
  )
    |> sql.do_update { existing, incoming ->
      Thread(
        ..existing,
        message_count: if existing.message_count >= 0 and existing.message_count < 1000000 and incoming.message_count >= 0 and incoming.message_count < 1000000 { existing.message_count + incoming.message_count } else { existing.message_count },
        first_seen_at: .some(sql.coalesce(existing.first_seen_at, "2026-07-01")),
      )
    }
    |> sql.returning())
  if up.size > 0 {
    print("up:{up[0].id}:{up[0].message_count}:{fmt_opt(up[0].first_seen_at)}")
  }
  .ok(())
}

fn check_reopen() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  threads: sql.Table[Thread] = sql.table("threads")
  f = try (sql.from(threads) |> sql.order_by(.asc) { t -> t.id } |> sql.first())
  match f {
    .some(r) { print("reopen:{r.id}:{r.bucket}:{r.message_count}:{r.priority}:{fmt_opt(r.first_seen_at)}") }
    .none { print("reopen:none") }
  }
  .ok(())
}

fn main() <Console, Alloc> {
  // Also check SqlRo via sql.memory_ro
  ro_empty: Result[Option[Thread], sql.Error] = sql.memory_ro {
    threads: sql.Table[Thread] = sql.table("threads")
    find_first_ro(threads, 0)
  }
  match ro_empty {
    .ok(.none) { print("memory_ro:none") }
    _ { print("memory_ro:unexpected") }
  }

  // Test under sql.open with fs.memory + reopen to verify WAL round-trip of new Expr variants
  fs.memory([]) {
    res = sql.open("mail.db") {
      run_demo()
    }
    match res {
      .ok(.ok(())) {}
      .ok(.err(e)) { print("err:{e}") }
      .err(e) { print("open_err:{e}") }
    }
    reopen = sql.open("mail.db") {
      check_reopen()
    }
    match reopen {
      .ok(.ok(())) {}
      .ok(.err(e)) { print("reopen_err:{e}") }
      .err(e) { print("reopen_open_err:{e}") }
    }
  }
}
"#;

const SQL_FIRST_AND_UPDATE_EXPRS_EXPECTED: &str = concat!(
    "memory_ro:none\n",
    "first_empty:none\n",
    "first_miss:none\n",
    "first_one:2:inbox\n",
    "first_many:3:sent\n",
    "first_limit0:none\n",
    "first_ro:2\n",
    "u1:1:inbox:4:5:2026-06-15:low\n",
    "u1:2:spam:2:3:2026-01-01:med\n",
    "u1:3:archive:0:0:2026-06-15:high\n",
    "u2:1:triaged:5:2026-06-15\n",
    "u2:2:junk:4:flagged\n",
    "u3:3:2026-06-15:was_some\n",
    "up:1:14:2026-06-15\n",
    "reopen:1:triaged:14:5:2026-06-15\n",
);

fn sql_first_returns_option_applies_limit_1_and_works_under_sql_ro() {
    // Verify sql.first() injects LIMIT 1 into the SelectPlan passed to SqlRo.query.
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (SqlRo)

struct Item {
  id: Int
  name: str
}

fn main() <Console, Alloc> {
  items: sql.Table[Item] = sql.table("items")
  res: Result[Option[Item], sql.Error] = SqlRo(
    query: fn(stmt) {
      r = sql.render_sqlite(stmt)
      print("sql:{r.sql}")
      .ok([])
    },
    body: {
      sql.from(items)
        |> sql.order_by(.asc) { x -> x.id }
        |> sql.first()
    },
  )
  match res {
    .ok(.none) { print("res:none") }
    _ { print("res:other") }
  }
}
"#;
    let out = run_eval(source);
    assert_eq!(
        out,
        "sql:SELECT * FROM \"items\" ORDER BY \"id\" ASC LIMIT 1\nres:none\n"
    );
}

fn sql_update_case_when_coalesce_arith_and_col_refs() {
    let out = run_eval(SQL_FIRST_AND_UPDATE_EXPRS_SOURCE);
    assert_eq!(out, SQL_FIRST_AND_UPDATE_EXPRS_EXPECTED);

    // Verify SQLite & PostgreSQL dialect rendering for CASE WHEN, COALESCE, arith, and col-to-col refs.
    let render_src = r#"
use std.console (Console, print)
use std.sql
use std.sql (SqlRo, SqlWrite)

struct Thread {
  id: Int
  bucket: str
  is_spam: bool
  count: Int
  triaged: Int
  first_seen_at: Option[str]
}

fn main() <Console, Alloc> {
  threads: sql.Table[Thread] = sql.table("threads")
  now = "2026-06-15"
  _ = SqlRo(
    query: fn(_stmt) { .ok([]) },
    body: {
      SqlWrite(
        execute: fn(stmt) {
          sq = sql.render_sqlite(stmt)
          pg = sql.render_postgres(stmt)
          print("sqlite:{sq.sql}")
          print("postgres:{pg.sql}")
          print("params:{sq.params.size}")
          .ok(0)
        },
        query_write: fn(_stmt) { .ok([]) },
        begin: { .ok(sql.make_tx(1)) },
        commit: fn(tx) {
          _ = sql.release_tx(take tx)
          .ok(())
        },
        rollback: fn(tx) {
          _ = sql.release_tx(take tx)
          .ok(())
        },
        body: {
          sql.from(threads)
            |> sql.where { r -> r.id == 1 }
            |> sql.update { r ->
              Thread(
                ..r,
                triaged: r.count,
                bucket: if r.is_spam { "spam" } else if r.count == 0 { "empty" } else { "inbox" },
                count: if r.count > 0 { r.count - 1 } else { 0 },
                first_seen_at: .some(sql.coalesce(r.first_seen_at, now)),
              )
            }
        },
      )
    },
  )
}
"#;
    let rendered = run_eval(render_src);
    let expected_rendered = concat!(
        "sqlite:UPDATE \"threads\" SET \"bucket\" = CASE WHEN \"is_spam\" THEN 'spam' WHEN \"count\" = 0 THEN 'empty' ELSE 'inbox' END, \"count\" = CASE WHEN \"count\" > 0 THEN (\"count\" - 1) ELSE 0 END, \"triaged\" = \"count\", \"first_seen_at\" = COALESCE(\"first_seen_at\", ?) WHERE \"id\" = 1\n",
        "postgres:UPDATE \"threads\" SET \"bucket\" = CASE WHEN \"is_spam\" THEN 'spam' WHEN \"count\" = 0 THEN 'empty' ELSE 'inbox' END, \"count\" = CASE WHEN \"count\" > 0 THEN (\"count\" - 1) ELSE 0 END, \"triaged\" = \"count\", \"first_seen_at\" = COALESCE(\"first_seen_at\", $1) WHERE \"id\" = 1\n",
        "params:1\n",
    );
    assert_eq!(rendered, expected_rendered);

    // Compile-time refusal: arbitrary function call inside if branch of sql.update.
    let bad_call = r#"
use std.sql
use std.sql (Sql)

struct Row {
  id: Int
  flag: bool
  label: str
}

fn helper(s: str) -> str { s }

fn bad(t: sql.Table[Row]) -> Result[Nat, sql.Error] <Sql, Alloc> {
  sql.from(t)
    |> sql.update { r -> Row(..r, label: if r.flag { helper(r.label) } else { "ok" }) }
}

fn main() <Alloc> {
  sql.memory {
    t: sql.Table[Row] = sql.table("rows")
    _ = bad(t)
  }
}
"#;
    let errs = check(bad_call.as_bytes())
        .expect_err("arbitrary function call inside sql.update if branch must be refused");
    assert!(
        errs.iter().any(|e| e.message.contains("helper")),
        "expected error mentioning `helper`, got: {errs:#?}"
    );
}

fn sql_first_and_update_exprs_native() {
    let runnable: Vec<Target> = targets::runnable();
    for target in runnable {
        let bytes = targets::build(SQL_FIRST_AND_UPDATE_EXPRS_SOURCE.as_bytes(), target)
            .unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout, SQL_FIRST_AND_UPDATE_EXPRS_EXPECTED);
    }
}

const SQL_REAL_F64_SOURCE: &str = r#"use std.console (Console, print)
use std.deserialize (ReadError)
use std.fs (Fs, memory as fs_memory)
use std.json (encode, from_json)
use std.sql
use std.sql (Sql)

struct LabResult {
  id: Int
  name: str
  score: f64
  value_numeric: Option[f64]
  ref_low: Option[f64]
  ref_high: Option[f64]
}

fn fmt_opt_f64(v: Option[f64]) -> str <Alloc> {
  match v {
    .some(x) { "{x}" }
    .none { "none" }
  }
}

fn fmt_opt_opt_f64(v: Option[Option[f64]]) -> str <Alloc> {
  match v {
    .some(inner) { fmt_opt_f64(inner) }
    .none { "none" }
  }
}

fn run_mem() -> Result[(), sql.Error] <Sql, Console, Alloc> {
  labs: sql.Table[LabResult] = sql.table("lab_results")
  try sql.create_primary_index(labs, "pk_labs") { r -> r.id }
  try sql.create_index(labs, "idx_score") { r -> r.score }

  try sql.insert(labs, LabResult(id: 1, name: "Glucose", score: 2.5, value_numeric: .some(95.5), ref_low: .some(70.0), ref_high: .some(99.0)))
  try sql.insert(labs, LabResult(id: 2, name: "TSH", score: -1.25, value_numeric: .some(2.1), ref_low: .some(0.4), ref_high: .some(4.0)))
  try sql.insert(labs, LabResult(id: 3, name: "NoteOnly", score: 0.0, value_numeric: .none, ref_low: .none, ref_high: .none))

  // WHERE with float literal, outer f64 param, and Option[f64] != .none
  hi: f64 = 3.0
  filtered = try (sql.from(labs)
    |> sql.where { r -> r.score >= -1.5 and r.score <= hi and r.value_numeric != .none }
    |> sql.order_by(.asc) { r -> r.score }
    |> sql.all())
  if filtered.size == 2 {
    print("filtered:{filtered.size}:{filtered[0].name}:{fmt_opt_f64(filtered[0].value_numeric)}:{filtered[1].name}:{fmt_opt_f64(filtered[1].value_numeric)}")
  }

  // Aggregates: SUM, MIN, MAX over f64 and Option[f64]
  s_score = try (sql.from(labs) |> sql.sum { r -> r.score })
  mn_score = try (sql.from(labs) |> sql.min { r -> r.score })
  mx_score = try (sql.from(labs) |> sql.max { r -> r.score })
  s_val = try (sql.from(labs) |> sql.sum { r -> r.value_numeric })
  print("agg:{fmt_opt_f64(s_score)}:{fmt_opt_f64(mn_score)}:{fmt_opt_f64(mx_score)}:{fmt_opt_opt_f64(s_val)}")

  // UPDATE with float arithmetic, COALESCE, and .some(f64)
  _ = try (sql.from(labs)
    |> sql.where { r -> r.id == 3 }
    |> sql.update { r -> LabResult(..r, score: r.score + 1.5, value_numeric: .some(98.6), ref_low: sql.coalesce(r.ref_low, 70.0)) })
  got3 = try (sql.from(labs) |> sql.where { r -> r.id == 3 } |> sql.one())
  print("upd:{got3.score}:{fmt_opt_f64(got3.value_numeric)}:{fmt_opt_f64(got3.ref_low)}:{fmt_opt_f64(got3.ref_high)}")

  // UPSERT with DO UPDATE returning Option[f64]
  up = try (sql.upsert(labs, LabResult(id: 2, name: "TSH", score: 0.5, value_numeric: .some(1.75), ref_low: .some(0.4), ref_high: .some(4.0)), on_conflict: { r -> r.id })
    |> sql.do_update { e, i -> LabResult(..e, score: i.score, value_numeric: i.value_numeric) }
    |> sql.returning())
  if up.size == 1 {
    print("ups:{up.size}:{up[0].score}:{fmt_opt_f64(up[0].value_numeric)}")
  }
  .ok(())
}

fn run_disk_write() -> Result[(), sql.Error] <Sql, Alloc> {
  labs: sql.Table[LabResult] = sql.table("lab_results")
  try sql.insert(labs, LabResult(id: 1, name: "A1C", score: 5.4, value_numeric: .some(5.4), ref_low: .some(4.0), ref_high: .some(5.6)))
  try sql.insert(labs, LabResult(id: 2, name: "Blank", score: -0.5, value_numeric: .none, ref_low: .none, ref_high: .none))
  _ = try (sql.from(labs)
    |> sql.where { r -> r.id == 1 }
    |> sql.update { r -> LabResult(..r, value_numeric: .some(5.75)) })
  .ok(())
}

fn run_disk_read(tag: str) -> Result[(), sql.Error] <Sql, Console, Alloc> {
  labs: sql.Table[LabResult] = sql.table("lab_results")
  rows = try (sql.from(labs) |> sql.order_by(.asc) { r -> r.id } |> sql.all())
  if rows.size == 2 {
    print("{tag}:{rows.size}:{rows[0].score}:{fmt_opt_f64(rows[0].value_numeric)}:{rows[1].score}:{fmt_opt_f64(rows[1].value_numeric)}")
  }
  .ok(())
}

fn main() <Console, Alloc> {
  // 1. to_value & JSON wire round-trip (sql.host)
  v_real = sql.to_value(98.6)
  none_f: Option[f64] = .none
  v_null = sql.to_value(none_f)
  is_real = match v_real {
    .real(x) { x == 98.6 }
    _ { false }
  }
  is_null = match v_null {
    .null { true }
    _ { false }
  }
  encoded = encode(v_real)
  decoded: Result[sql.Value, ReadError] = from_json(encoded)
  json_ok = match decoded {
    .ok(.real(x)) { x == 98.6 }
    _ { false }
  }
  print("val:{is_real}:{is_null}:{json_ok}")

  // 2. In-memory query execution
  mem_res = sql.memory { run_mem() }
  match mem_res {
    .ok(_) {}
    .err(e) { print("mem_err:{e}") }
  }

  // 3. WAL + checkpoint persistence round-trip
  fs_memory([]) {
    w_res = sql.open("labs.smdb") { run_disk_write() }
    match w_res {
      .ok(.ok(_)) {}
      _ { print("disk_write_err") }
    }
    r1_res = sql.open("labs.smdb") { run_disk_read("wal") }
    match r1_res {
      .ok(.ok(_)) {}
      _ { print("disk_wal_err") }
    }
    ck_res = sql.checkpoint("labs.smdb")
    match ck_res {
      .ok(_) {}
      .err(e) { print("ckpt_err:{e}") }
    }
    r2_res = sql.open("labs.smdb") { run_disk_read("ckpt") }
    match r2_res {
      .ok(.ok(_)) {}
      _ { print("disk_ckpt_err") }
    }
  }

  // 4. SQLite & PostgreSQL rendering (finite, NaN, +Inf, -Inf, and params)
  labs: sql.Table[LabResult] = sql.table("lab_results")
  lim: f64 = 100.5
  q = sql.from(labs) |> sql.where { r -> r.score >= 1.25 and r.score <= lim }
  rq_s = sql.render_query_sqlite(q)
  rq_p = sql.render_query_postgres(q)
  print("rs:{rq_s.sql}|{rq_s.params.size}")
  print("rp:{rq_p.sql}|{rq_p.params.size}")

  nan_v: f64 = 0.0 / 0.0
  pinf_v: f64 = 1.0 / 0.0
  ninf_v: f64 = -1.0 / 0.0
  s_nan = sql.Statement.select(sql.SelectPlan(
    table: "t",
    columns: [],
    distinct: false,
    filters: [
      sql.Expr.compare(sql.CompareExpr(op: .eq, left: .column("a"), right: .literal(.real(nan_v)))),
      sql.Expr.compare(sql.CompareExpr(op: .lt, left: .column("b"), right: .literal(.real(pinf_v)))),
      sql.Expr.compare(sql.CompareExpr(op: .gt, left: .column("c"), right: .literal(.real(ninf_v)))),
    ],
    orders: [],
    limit: .none,
    offset: .none,
  ))
  rn_s = sql.render_sqlite(s_nan)
  rn_p = sql.render_postgres(s_nan)
  print("spec_s:{rn_s.sql}")
  print("spec_p:{rn_p.sql}")
}
"#;

const SQL_REAL_F64_EXPECTED: &str = "\
val:true:true:true
filtered:2:TSH:2.1:Glucose:95.5
agg:1.25:-1.25:2.5:97.6
upd:1.5:98.6:70.0:none
ups:1:0.5:1.75
wal:2:5.4:5.75:-0.5:none
ckpt:2:5.4:5.75:-0.5:none
rs:SELECT * FROM \"lab_results\" WHERE (\"score\" >= 1.25 AND \"score\" <= ?)|1
rp:SELECT * FROM \"lab_results\" WHERE (\"score\" >= 1.25 AND \"score\" <= $1)|1
spec_s:SELECT * FROM \"t\" WHERE \"a\" = NULL AND \"b\" < 9e999 AND \"c\" > -9e999
spec_p:SELECT * FROM \"t\" WHERE \"a\" = 'NaN'::double precision AND \"b\" < 'Infinity'::double precision AND \"c\" > '-Infinity'::double precision
";

fn sql_real_f64_end_to_end_wal_rendering_and_option_columns() {
    let out = run_eval(SQL_REAL_F64_SOURCE);
    assert_eq!(out, SQL_REAL_F64_EXPECTED);
}

fn sql_real_f64_native() {
    let runnable: Vec<Target> = targets::runnable();
    for target in runnable {
        let bytes = targets::build(SQL_REAL_F64_SOURCE.as_bytes(), target)
            .unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let out = output_of(&bytes, &[]);
        assert!(
            out.status.success(),
            "{} ended with {} and said {:?}",
            target.name(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout, SQL_REAL_F64_EXPECTED);
    }
}

fn smith_test_runs_ten_plus_sql_memory_blocks() {
    let dir = folder("sql_many_memory_blocks");
    std::fs::write(
        dir.join("many_memory_test.smith"),
        r#"use std.sql
use std.test (Failed, expect, expect_ok)

struct Lab {
  id: Int
  name: str
  value_numeric: Option[f64]
  ref_low: Option[f64]
  ref_high: Option[f64]
}

fn test_mem_01() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 1, name: "Glucose", value_numeric: .some(95.5), ref_low: .some(70.0), ref_high: .some(99.0))))
    rows = try expect_ok(sql.from(t) |> sql.where { r -> r.id == 1 } |> sql.all())
    try expect { rows.size == 1 }
    .ok(())
  }
}

fn test_mem_02() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 2, name: "LDL", value_numeric: .some(110.2), ref_low: .none, ref_high: .some(100.0))))
    rows = try expect_ok(sql.from(t) |> sql.where { r -> r.id == 2 } |> sql.all())
    try expect { rows.size == 1 }
    .ok(())
  }
}

fn test_mem_03() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 3, name: "HDL", value_numeric: .some(60.0), ref_low: .some(40.0), ref_high: .none)))
    n = try expect_ok(sql.from(t) |> sql.where { r -> r.id == 3 } |> sql.delete())
    try expect { n == 1 }
    .ok(())
  }
}

fn test_mem_04() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 4, name: "A1C", value_numeric: .some(5.4), ref_low: .some(4.0), ref_high: .some(5.6))))
    _ = try expect_ok(sql.from(t) |> sql.where { r -> r.id == 4 } |> sql.update { r -> Lab(..r, value_numeric: .some(5.5)) })
    got = try expect_ok(sql.from(t) |> sql.where { r -> r.id == 4 } |> sql.one())
    ok = match got.value_numeric {
      .some(v) { v == 5.5 }
      .none { false }
    }
    try expect { ok }
    .ok(())
  }
}

fn test_mem_05() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 5, name: "TSH", value_numeric: .some(2.1), ref_low: .some(0.4), ref_high: .some(4.0))))
    got = try expect_ok(sql.from(t) |> sql.where { r -> r.id == 5 } |> sql.first())
    found = match got {
      .some(_) { true }
      .none { false }
    }
    try expect { found }
    .ok(())
  }
}

fn test_mem_06() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 6, name: "B12", value_numeric: .some(500.0), ref_low: .some(200.0), ref_high: .some(900.0))))
    c = try expect_ok(sql.from(t) |> sql.count())
    try expect { c == 1 }
    .ok(())
  }
}

fn test_mem_07() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 7, name: "VitD", value_numeric: .some(45.5), ref_low: .some(30.0), ref_high: .some(100.0))))
    rows = try expect_ok(sql.from(t) |> sql.where { r -> r.name == "VitD" } |> sql.all())
    try expect { rows.size == 1 }
    .ok(())
  }
}

fn test_mem_08() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 8, name: "Ferritin", value_numeric: .some(80.0), ref_low: .some(30.0), ref_high: .some(400.0))))
    rows = try expect_ok(sql.from(t) |> sql.where { r -> r.name == "Ferritin" } |> sql.all())
    try expect { rows.size == 1 }
    .ok(())
  }
}

fn test_mem_09() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 9, name: "Iron", value_numeric: .some(100.0), ref_low: .some(60.0), ref_high: .some(170.0))))
    rows = try expect_ok(sql.from(t) |> sql.where { r -> r.name == "Iron" } |> sql.all())
    try expect { rows.size == 1 }
    .ok(())
  }
}

fn test_mem_10() -> Result[(), Failed] <Alloc> {
  sql.memory {
    t: sql.Table[Lab] = sql.table("labs")
    _ = try expect_ok(sql.insert(t, Lab(id: 10, name: "CRP", value_numeric: .none, ref_low: .none, ref_high: .some(3.0))))
    rows = try expect_ok(sql.from(t) |> sql.where { r -> r.value_numeric == .none } |> sql.all())
    try expect { rows.size == 1 }
    .ok(())
  }
}

fn test_mem_11_sequential() -> Result[(), Failed] <Alloc> {
  t: sql.Table[Lab] = sql.table("labs")
  r1: Result[(), Failed] = sql.memory {
    _ = try expect_ok(sql.insert(t, Lab(id: 11, name: "Na", value_numeric: .some(140.0), ref_low: .none, ref_high: .none)))
    c = try expect_ok(sql.from(t) |> sql.count())
    try expect { c == 1 }
    .ok(())
  }
  try r1
  r2: Result[(), Failed] = sql.memory {
    _ = try expect_ok(sql.insert(t, Lab(id: 12, name: "K", value_numeric: .some(4.2), ref_low: .none, ref_high: .none)))
    c = try expect_ok(sql.from(t) |> sql.count())
    try expect { c == 1 }
    .ok(())
  }
  try r2
  r3: Result[(), Failed] = sql.memory {
    _ = try expect_ok(sql.insert(t, Lab(id: 13, name: "Cl", value_numeric: .some(102.0), ref_low: .none, ref_high: .none)))
    c = try expect_ok(sql.from(t) |> sql.count())
    try expect { c == 1 }
    .ok(())
  }
  try r3
  .ok(())
}
"#,
    )
    .unwrap();

    let ran = smith(&dir, &["test"]);
    assert!(
        ran.status.success(),
        "smith test with 13 sql.memory blocks failed ({}):\nstdout:\n{}\nstderr:\n{}",
        ran.status,
        String::from_utf8_lossy(&ran.stdout),
        stderr(&ran)
    );
    let out = String::from_utf8_lossy(&ran.stdout);
    assert!(
        out.contains("11 passed, 0 failed"),
        "expected all 11 tests to pass, got:\n{out}"
    );
}

fn sql_query_fragment_ro_validation_and_handlers() {
    let source = r#"
use std.console (Console, print)
use std.sql
use std.sql (SqlRo)

struct Summary {
  label: str
  cnt: Int
}

fn run_ro_agg(status: str, min_cnt: Int) -> Result[List[Summary], sql.Error] <SqlRo, Alloc> {
  f = sql.fragment("  -- leading line comment\n  /* leading block comment */\n  SELECT u.name AS label, COUNT(*) AS cnt FROM users u INNER JOIN orders o ON u.id = o.user_id WHERE o.status = ")
    |> sql.param(status)
    |> sql.text(" AND u.deleted_at IS NULL AND u.updated_at >= u.created_at GROUP BY u.name HAVING COUNT(*) >= ")
    |> sql.param(min_cnt)
    |> sql.text("; -- trailing comment")
  sql.query_fragment_ro(f)
}

fn run_ro_cte(note_filter: str) -> Result[List[Summary], sql.Error] <SqlRo, Alloc> {
  f = sql.fragment("WITH active AS (SELECT \"delete\" AS label, 1 AS cnt FROM notes WHERE body = 'DELETE FROM users; DROP TABLE x' AND extra = 'it''s UPDATE' AND tag = ")
    |> sql.param(note_filter)
    |> sql.text(") SELECT label, cnt FROM active /* DELETE; DROP */ ; ")
  sql.query_fragment_ro(f)
}

fn check_ro_frag(f: sql.Fragment) -> Result[List[Summary], sql.Error] <SqlRo, Alloc> {
  sql.query_fragment_ro(f)
}

fn expect_rejected(tag: str, f: sql.Fragment) <SqlRo, Console, Alloc> {
  match check_ro_frag(f) {
    .ok(_) { print("{tag}:unexpected_ok") }
    .err(_) { print("{tag}:rejected") }
  }
}

fn main() <Console, Alloc> {
  mut calls: 0..100 = 0
  sql.SqlRo(
    query: fn(stmt) {
      c = calls
      if c < 99 {
        calls = c + 1
      }
      match stmt {
        .fragment(frag) {
          rendered = sql.render_fragment_sqlite(frag)
          row = sql.RowData(columns: [
            sql.ColumnValue(name: "label", value: .text(rendered.sql)),
            sql.ColumnValue(name: "cnt", value: .integer(rendered.params.size)),
          ])
          .ok([row])
        }
        _ { .ok([]) }
      }
    },
    body: {
      // 1. Valid SELECT ... JOIN ... GROUP BY ... HAVING with params + comments + trailing ;
      match run_ro_agg("paid", 2) {
        .ok(rows) {
          if rows.size > 0 {
            print("agg:ok:{rows.size}:{rows[0].cnt}")
          } else {
            print("agg:empty")
          }
        }
        .err(e) { print("agg:err:{e}") }
      }

      // 2. Valid WITH ... SELECT CTE with write keywords inside quotes, comments, and bound param
      match run_ro_cte("DELETE FROM users; DROP TABLE x") {
        .ok(rows) {
          if rows.size > 0 {
            print("cte:ok:{rows.size}:{rows[0].cnt}")
          } else {
            print("cte:empty")
          }
        }
        .err(e) { print("cte:err:{e}") }
      }

      // 3. Works under sql.read_only(...) bridging an active SqlRo handler
      sql.read_only {
        match run_ro_agg("open", 1) {
          .ok(rows) {
            if rows.size > 0 {
              print("ro_bridge:ok:{rows.size}:{rows[0].cnt}")
            } else {
              print("ro_bridge:empty")
            }
          }
          .err(e) { print("ro_bridge:err:{e}") }
        }
      }

      // 3b. Valid array subscript arr[1] and dollar-quoted string literals containing write keywords
      match check_ro_frag(sql.fragment("SELECT arr[1] AS label, 1 AS cnt FROM items")) {
        .ok(_) { print("arr_sub:ok") }
        .err(e) { print("arr_sub:err:{e}") }
      }
      match check_ro_frag(sql.fragment("SELECT $$DELETE$$ AS label, 1 AS cnt")) {
        .ok(_) { print("dollar_lit:ok") }
        .err(e) { print("dollar_lit:err:{e}") }
      }
      match check_ro_frag(sql.fragment("SELECT $tag$DELETE; DROP TABLE x$tag$ AS label, 1 AS cnt")) {
        .ok(_) { print("dollar_tag_lit:ok") }
        .err(e) { print("dollar_tag_lit:err:{e}") }
      }

      // 4. Rejects non-SELECT, write/DDL/pragma, stacked statements, write CTEs, empty, unterminated,
      //    and parser-differential bypasses (dollar-quoting, E'...' escapes, nested block comments,
      //    bracket-quoted delimiters, SELECT INTO, SELECTIVE, double semicolon)
      expect_rejected("insert", sql.fragment("INSERT INTO users (id) VALUES (1)"))
      expect_rejected("update", sql.fragment("UPDATE users SET name = 'bad'"))
      expect_rejected("delete", sql.fragment("DELETE FROM users WHERE id = 1"))
      expect_rejected("drop", sql.fragment("DROP TABLE users"))
      expect_rejected("create", sql.fragment("CREATE TABLE evil (id INT)"))
      expect_rejected("pragma", sql.fragment("PRAGMA journal_mode = WAL"))
      expect_rejected("stacked_del", sql.fragment("SELECT 1; DELETE FROM users"))
      expect_rejected("stacked_sel", sql.fragment("SELECT 1; SELECT 2"))
      expect_rejected("double_semi", sql.fragment("SELECT 1; ;"))
      expect_rejected("cte_del", sql.fragment("WITH x AS (DELETE FROM users RETURNING *) SELECT * FROM x"))
      expect_rejected("cte_ins", sql.fragment("WITH x AS (INSERT INTO users VALUES (1) RETURNING *) SELECT * FROM x"))
      expect_rejected("empty", sql.fragment("   -- only a comment\n"))
      expect_rejected("unterm_str", sql.fragment("SELECT 'unterminated"))
      expect_rejected("unterm_cmt", sql.fragment("SELECT /* unterminated"))
      expect_rejected("dollar_bypass", sql.fragment("SELECT $$'$$; DROP TABLE users -- '"))
      expect_rejected("dollar_tag_bypass", sql.fragment("SELECT $t$'$t$; DROP TABLE users -- '"))
      expect_rejected("dollar_unterm", sql.fragment("SELECT $$unterminated"))
      expect_rejected("pg_escape_bypass", sql.fragment("SELECT E'foo\\' , ' ; DROP TABLE users -- '"))
      expect_rejected("pg_escape_lower", sql.fragment("SELECT e'foo\\' , ' ; DROP TABLE users -- '"))
      expect_rejected("nested_cmt_bypass", sql.fragment("SELECT /* /* */ ' */ ; DROP TABLE users -- '"))
      expect_rejected("bracket_quote_bypass", sql.fragment("SELECT [a'b]; DROP TABLE users -- '"))
      expect_rejected("bracket_unterm", sql.fragment("SELECT arr[1"))
      expect_rejected("select_into", sql.fragment("SELECT * INTO new_table FROM users"))
      expect_rejected("selective", sql.fragment("SELECTIVE FROM users"))
    },
  )
  // Only the 6 valid queries should have reached the SqlRo handler; all 24 rejected ones must not!
  print("calls:{calls}")

  // 5. Works under sql.memory + sql.read_only (validation rejects write before reaching engine,
  //    valid SELECT reaches built-in engine cleanly without panic)
  with sql.memory()
  sql.read_only {
    match check_ro_frag(sql.fragment("DELETE FROM users")) {
      .ok(_) { print("mem_del:unexpected_ok") }
      .err(e) { print("mem_del:err:{e}") }
    }
    match run_ro_agg("paid", 1) {
      .ok(_) { print("mem_sel:ok") }
      .err(e) { print("mem_sel:err:{e}") }
    }
  }
}
"#;
    let out = run_eval(source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "agg:ok:1:2");
    assert_eq!(lines[1], "cte:ok:1:1");
    assert_eq!(lines[2], "ro_bridge:ok:1:2");
    assert_eq!(lines[3], "arr_sub:ok");
    assert_eq!(lines[4], "dollar_lit:ok");
    assert_eq!(lines[5], "dollar_tag_lit:ok");
    let rejected_tags = [
        "insert",
        "update",
        "delete",
        "drop",
        "create",
        "pragma",
        "stacked_del",
        "stacked_sel",
        "double_semi",
        "cte_del",
        "cte_ins",
        "empty",
        "unterm_str",
        "unterm_cmt",
        "dollar_bypass",
        "dollar_tag_bypass",
        "dollar_unterm",
        "pg_escape_bypass",
        "pg_escape_lower",
        "nested_cmt_bypass",
        "bracket_quote_bypass",
        "bracket_unterm",
        "select_into",
        "selective",
    ];
    for (idx, tag) in rejected_tags.iter().enumerate() {
        assert_eq!(
            lines[6 + idx],
            format!("{tag}:rejected"),
            "case `{tag}` was not rejected"
        );
    }
    let after_rejected = 6 + rejected_tags.len();
    assert_eq!(lines[after_rejected], "calls:6");
    assert!(
        lines[after_rejected + 1].contains("SELECT or WITH"),
        "expected read-only validation error before engine, got: {}",
        lines[after_rejected + 1]
    );
    assert!(
        lines[after_rejected + 2].starts_with("mem_sel:err:"),
        "expected built-in engine error for valid raw SELECT fragment, got: {}",
        lines[after_rejected + 2]
    );
}





