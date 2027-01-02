---
type: specification
title: SQL queries
description: The SqlRo and SqlWrite effects (grouped as Sql), linear Tx transactions, the typed |> query builder with compile-time predicate, projection, and struct-update lowering, parameterized fragments, and swappable handlers including pure-Smith <Fs> persistence (sql.open, sql.open_ro, sql.memory, sql.memory_ro, sql.read_only) and SQLite/PostgreSQL dialect rendering.
status: partial
built:
  - "`std.sql` with `pub effect SqlRo` (`query`), `pub effect SqlWrite` (`execute`, `query_write`, `begin`, `commit`, `rollback`), `pub effects Sql = <SqlRo, SqlWrite>`, linear `Tx` (`without Copy` and `without Discard`), `make_tx`, `tx_id`, `release_tx`, and `transaction`"
  - "compile-time read-only query enforcement via `<SqlRo>`: read terminals (`all`, `one`, `first`, `count`, `sum`, `min`, `max`, `query_fragment`, `query_fragment_ro`) require `<SqlRo, Alloc>` and run under both `<SqlRo>` and `<Sql>`, while write/transaction operations (`insert`, `insert_returning`, `update`, `update_returning`, `do_nothing`, `apply`, `returning`, `delete`, `create_index*`, `exec_fragment`, `transaction`) require `<Sql>` and are refused at compile time inside `<SqlRo>`, with defensive runtime refusal of write statements in `SqlRo` handlers"
  - "typed `|>` query and mutation builder (`table`, `from`, `inner_join`, `left_join`, `where`, `select`, `distinct`, `group_by`, `having`, `select_group`, `order_by` with chained multi-column tie-breakers, `limit`, `offset`, `all`, `one`, `first`, `count`, `sum`, `min`, `max`, `insert`, `insert_returning`, `update`, `update_returning`, `upsert`, `do_nothing`, `do_update`, `apply`, `returning`, `delete`) over plain row structs using `Serialize` and `Deserialize`"
  - "pure-Smith `Code[T]` compile-time predicate, join, projection, aggregate, and struct-update lowering in `sql.inner_join` / `sql.left_join` (`{ a, b -> a.id == b.a_id }`, chained `{ (a, b), c -> ... }`), `sql.where` (`u.field`, tuple-destructured `{ (a, b) -> ... }`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `and`, `or`, `not`, `sql.in_list`, `sql.like`, `sql.coalesce`, literals, `.none` including `b == .none` / `b != .none` on `LEFT JOIN` rows, and outer-scope captured variables bound as `Value` parameters), `sql.select` (`{ r -> Summary(id: r.id, title: r.title) }` and joined `{ (a, b) -> ... }`), `sql.group_by` (`{ r -> r.col }` or composite `{ r -> (r.a, r.b) }`), `sql.having` (with `sql.agg_count()`, `sql.agg_sum(r.col)`, `sql.agg_min(r.col)`, `sql.agg_max(r.col)`), `sql.select_group` (`{ r -> GroupOut(k: r.k, n: sql.agg_count(), total: sql.agg_sum(r.v)) }`), `sql.order_by` (`{ u -> u.field }` and joined `{ (a, b) -> b.field }`), `sql.sum` / `sql.min` / `sql.max` (`{ u -> u.field }` and joined `{ (a, b) -> b.field }`), `sql.update` / `sql.update_returning` (`{ t -> Row(..t, field: expr) }` supporting column-to-column references, arithmetic `+`/`-`/`*`/`/`, `if`/`else if`/`else` and `match` lowered to `CASE WHEN ... THEN ... ELSE ... END`, and `sql.coalesce` / `??` / `Option` `match` lowered to `COALESCE`), `sql.upsert` (`on_conflict: { r -> r.id }` or composite `{ r -> (r.a, r.b, r.c) }`), `sql.do_update` (`{ existing, incoming -> Row(..existing, field: incoming.field) }`), and `sql.create_index` / `sql.create_unique_index` / `sql.create_primary_index` (`{ u -> u.field }` or composite `{ u -> (u.a, u.b) }`), with compile-time refusal of unsupported expressions"
  - "parameterized `Fragment` escape hatch (`fragment`, `text` as pure-Smith `Code[T]` functions refusing dynamic or interpolated SQL strings at compile time, plus `param`, `append_fragment`, `query_fragment`, `query_fragment_ro` with strict read-only SQL validation under `<SqlRo, Alloc>`, and `exec_fragment`)"
  - "single pure-Smith `<Fs>`-backed storage and query engine: `open(path)` persists to `path` with an append-only checksummed WAL (`<path>.wal`) over `<Fs, Alloc>` (initializing empty if missing, appending O(1) framed commits for `insert`, `update`, `upsert`, `delete`, and `create_index` without rewriting `path`, ignoring truncated or corrupted WAL tails on crash recovery, compacting atomically via `<path>.ckpt` automatically or via `checkpoint(path)`, and rejecting corrupted base files cleanly); `open_ro(path)` opens an existing database read-only under `<SqlRo>` without creating, checkpointing, or modifying any files on disk (replaying valid WAL frames in memory and rejecting missing or corrupted files cleanly); `memory` and `memory_ro` run the same engine in a private in-memory store without intercepting the caller's `<Fs>`; `read_only` bridges an active `<Sql>` handler to `<SqlRo>` with runtime write refusal; plus `render_sqlite` (`?`) and `render_postgres` (`$1, $2, ...`) dialect renderers for `SELECT` (including `INNER JOIN` / `LEFT JOIN` with table-qualified column aliases, column and aggregate projections, `DISTINCT`, `GROUP BY`, `HAVING`, multi-column `ORDER BY`, `LIMIT`, `OFFSET`, `IN`, `LIKE`, `COALESCE`), `COUNT`, `SUM`, `MIN`, `MAX`, `INSERT`, `UPDATE`, `ON CONFLICT` (`DO NOTHING` / `DO UPDATE`), `DELETE`, `CREATE INDEX`, and `RETURNING *`"
  - "primary and secondary single-column and composite-column sorted B+ tree indexes (`create_primary_index`, `create_unique_index`, `create_index`, `create_index_columns`) maintained across `insert`, `update`, `upsert`, `delete`, nested `transaction` commit/rollback, WAL replay, and checkpointing, with automatic O(log N) / O(log N + k) execution for equality, composite-prefix, range (`>=`, `>`, `<=`, `<`), `ORDER BY ... [ASC|DESC] LIMIT k`, and equijoin key lookups"
  - "`host`, the WebAssembly host handler, which renders SQL requests as JSON and exchanges them through the module's `sql.send` and `sql.take` imports"
  - "built-in WAL v2 replication, snapshot backup, and point-in-time recovery (PITR): `SMWL` v2 WAL frames carry monotonic 64-bit sequence numbers and millisecond timestamps with full v1 read compatibility (`inspect_wal`); `pub effect BackupSink` (`put`, `put_if_absent`, `get`, `list`, `remove`) with `memory_backup_sink`, `fail_next_backup_puts`, and S3/R2-compatible `s3_backup_sink` over `std.fetch` (`If-None-Match: *` conditional puts); generation-tagged continuous incremental WAL shipping and atomic checkpoint snapshots (`open_replicated`, `open_replicated_with`, `backup`, `start_replicator`, `sync_replicator`, `flush_replicator`, `replication_status`, `prune_backups`) with a non-blocking exponential-backoff retry queue, `std.telemetry` lag metrics (`wal_replication_lag_bytes`, `last_replicated_epoch`, `wal_last_replicated_seq`), and retention pruning; plus `sql.restore` (`.latest`, `.at_seq`, `.at_timestamp_ms`) with end-to-end FNV-1a checksum verification"
  - "`std.sql.Value` carries `null`, `boolean: bool`, `integer: Int`, `unsigned: u64`, `real: f64`, and `text: str` across `Serialize`/`Deserialize` (`f64` and `Option[f64]` columns), compile-time float literal lowering, in-memory comparisons/ordering/arithmetic/`SUM`/`MIN`/`MAX`/`COALESCE`/`CASE`, bit-exact IEEE 754 WAL/disk persistence, `sql.host` JSON wire encoding, and SQLite/PostgreSQL dialect rendering (including finite values, `NaN`, and `±Infinity`)"
---

# SQL queries

The module `std.sql` declares the `Sql` [effect](../language/effect-declarations.md) and a typed query builder chained with [`|>`](../language/operators.md#the-pipe-operator) and trailing [lambdas](../language/lambdas.md). A program writes queries over plain row structs and runs the same `<Sql>` functions unchanged under any handler: an in-memory handler for tests, or a SQLite or PostgreSQL handler in deployment.

```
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
```

`users` is a `sql.Table[User]` created with `users: sql.Table[User] = sql.table("users")`. Rows are plain structs encoded with [`Serialize`](serialize.md) on `insert` and `upsert` and decoded with [`Deserialize`](deserialize.md) on `all`, `one`, `first`, `insert_returning`, `update_returning`, and `returning`.

## The effect

The module splits read-only queries (`SqlRo`) from mutations and transactions (`SqlWrite`), and groups them into `Sql`. Read-only query terminals (`all`, `one`, `first`, `count`, `sum`, `min`, `max`, `query_fragment`, `query_fragment_ro`) require only `<SqlRo, Alloc>` and therefore work seamlessly under both `<SqlRo>` and `<Sql>`. Write and transaction operations (`insert`, `insert_returning`, `update`, `update_returning`, `do_nothing`, `apply`, `returning`, `delete`, `create_index*`, `exec_fragment`, `transaction`) require `<Sql>` and are refused at compile time inside a function declaring only `<SqlRo>`.

```
pub effect SqlRo {
  pub fn query(stmt: Statement) -> Result[List[RowData], Error] <Alloc>
}

pub effect SqlWrite {
  pub fn execute(stmt: Statement) -> Result[Nat, Error] <Alloc>
  pub fn query_write(stmt: Statement) -> Result[List[RowData], Error] <Alloc>
  pub fn begin() -> Result[Tx, Error]
  pub fn commit(tx: take Tx) -> Result[(), Error]
  pub fn rollback(tx: take Tx) -> Result[(), Error]
}

pub effects Sql = <SqlRo, SqlWrite>

pub struct Tx {
  id: Nat
}

without Copy for Tx
without Discard for Tx
```

- `query` (on `SqlRo`) executes a read-only `Statement` (`SelectPlan`, `CountPlan`, `SumPlan`, `MinPlan`, `MaxPlan`, or `Fragment`) and returns rows of `ColumnValue` pairs; `SqlRo` handlers also defensively refuse write statements (`InsertPlan`, `UpdatePlan`, `UpsertPlan`, `DeletePlan`, `IndexPlan`) at runtime with `.err(.query(...))`.
- `execute` and `query_write` (on `SqlWrite`) execute write `Statement`s (`InsertPlan`, `UpdatePlan`, `UpsertPlan`, `DeletePlan`, `IndexPlan`, or `Fragment`), returning either the affected row count (`execute`) or `RETURNING *` rows (`query_write`).
- `begin`, `commit`, and `rollback` (on `SqlWrite`) manage a transaction using a linear `Tx` handle.

## Linear transactions

`Tx` has neither `Copy` nor `Discard`, so it is a value [used exactly once](../language/resources.md): every control-flow path must pass `take tx` to `commit` or `rollback`, and using `tx` twice or dropping it on any branch is refused at compile time.

Most code uses `transaction`, which opens a `Tx`, commits when the block returns `.ok`, and rolls back when it returns `.err`:

```
res: Result[(), sql.Error] = sql.transaction {
  try sql.insert(users, alice)
  try sql.insert(users, bob)
  .ok(())
}
```

A custom handler creates a `Tx` with `make_tx(id)`, inspects it with `tx_id(tx)`, and consumes it with `release_tx(take tx)`.

## Compile-time predicate and projection lowering

`sql.where`, `sql.select`, `sql.group_by`, `sql.having`, `sql.select_group`, `sql.order_by`, `sql.sum`, `sql.min`, `sql.max`, `sql.update`, `sql.update_returning`, `sql.upsert`, `sql.do_update`, and the index builders (`sql.create_index`, `sql.create_unique_index`, `sql.create_primary_index`) are ordinary [functions over code](../language/code.md) over `Code[T]`, so predicates, projections, aggregates, and struct updates are checked and lowered at **compile time**:

- Smith's normal typechecker checks the lambda against `Row`: unknown columns (`u.missing`), mismatched operand types (`u.age >= "oops"`), and non-boolean predicates are refused as ordinary type errors.
- Supported predicate expressions are lowered into structured `sql.Expr` values at compile time:
  - row column reads (`u.field`)
  - comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`)
  - boolean logic (`and`, `or`, `not`)
  - `sql.in_list(col, values)` for parameterized `IN (?, ...)` / `IN ($1, ...)` membership tests (an empty list evaluates to `false` and renders as `1 = 0`)
  - `sql.like(col, pattern)` for parameterized `LIKE ?` / `LIKE $1` wildcard matching (`%` matches 0+ characters, `_` matches 1 Unicode character; `sql.open` and `sql.memory` fold ASCII case like SQLite's default `LIKE`)
  - `sql.coalesce(col, fallback)` for `COALESCE("col", ?)` / `COALESCE("col", $1)` null-coalescing over `Option[T]`
  - literals (`true`, `false`, numbers, strings, `.none`)
  - outer-scope captured variables and field reads (`min_age`, `cfg.limit`), which are always bound as `sql.Value` parameters via `Serialize` and never interpolated into SQL text
- Unsupported expressions inside `sql.where` — such as calling an arbitrary Smith function (`helper(u.age) > 0`), calling an aggregate (`sql.agg_count()`), indexing a list, interpolated strings, local bindings, or mutations — are refused at compile time.
- `sql.select { r -> Summary(id: r.id, title: r.name) }` lowers a struct literal of direct column projections into `SELECT "id", "name" AS "title"` at compile time, returning `Query[Summary]` so `sql.all()` and `sql.one()` decode directly into `Summary`.
- `sql.order_by` accepts a single column projection `{ u -> u.field }` and refuses any other expression at compile time; chaining multiple `|> sql.order_by(...)` calls appends tie-breaker sort keys in order.
- `sql.distinct()` deduplicates projected rows preserving order (`SELECT DISTINCT ...`). `sql.offset(n)` skips the first `n` rows after sorting and `DISTINCT` and before `LIMIT`, rendering `LIMIT k OFFSET n` when paired with `limit`, `LIMIT -1 OFFSET n` in SQLite without `limit`, and `OFFSET n` in PostgreSQL without `limit`.
- `sql.count()` executes `SELECT COUNT(*)` (respecting `where`, `distinct`, and `group_by`/`having`) and returns `Result[Nat, Error] <Sql, Alloc>` (`0` on an untouched or empty table).
- `sql.sum`, `sql.min`, and `sql.max` each accept a single column projection `{ u -> u.field }`, execute `SELECT SUM/MIN/MAX("field") FROM "table" [WHERE ...]`, and return `Result[Option[K], Error] <Sql, Alloc>`: `.ok(.none)` when no rows match (or all values are null), and `.ok(.some(value))` otherwise.
- `sql.group_by` accepts a single column `{ e -> e.category }` or composite tuple `{ e -> (e.household_id, e.category) }` checked at compile time and returns a `GroupedQuery[Row]`. Chain with optional `|> sql.having { g -> ... }` (which supports group key columns plus `sql.agg_count()`, `sql.agg_sum(g.col)`, `sql.agg_min(g.col)`, and `sql.agg_max(g.col)`) and `|> sql.select_group { e -> CategoryTotal(category: e.category, n: sql.agg_count(), total: sql.agg_sum(e.amount)) }` to produce a `Query[Out]` that chains directly with `order_by`, `limit`, `offset`, `all()`, `one()`, and `count()`.
- `sql.delete()` and `sql.update()` on an untouched or empty table return `.ok(0)` (and `.ok([])` for `sql.update_returning()`).

## Joins

`sql.inner_join` and `sql.left_join` combine tables with compile-time typechecked `ON` predicates, producing typed tuple rows:

```
// INNER JOIN -> Query[(User, Purchase)]
pairs = try (sql.from(users)
  |> sql.inner_join(orders) { u, o -> u.id == o.user_id }
  |> sql.where { (u, o) -> u.active and o.amount >= min_amount }
  |> sql.order_by(.desc) { (u, o) -> o.amount }
  |> sql.all())

// LEFT JOIN -> Query[(User, Option[Purchase])]
all_users = try (sql.from(users)
  |> sql.left_join(orders) { u, o -> u.id == o.user_id }
  |> sql.where { (u, o) -> u.active and o == .none }
  |> sql.order_by(.asc) { (u, _) -> u.id }
  |> sql.all())
```

- `q |> sql.inner_join(other) { a, b -> ... }` produces `Query[(A, B)]`, dropping unmatched rows. `q |> sql.left_join(other) { a, b -> ... }` produces `Query[(A, Option[B])]`, emitting `.some(b)` for matched right rows and `.none` when no right row matches (or when `other` is empty).
- Chaining joins nests tuples to the left: joining `Query[(A, B)]` with `Table[C]` produces `Query[((A, B), C)]` (or `Query[((A, B), Option[C])]`), and destructuring patterns (`{ (u, o), p -> ... }`, `{ ((u, o), p) -> ... }`) work in `inner_join`, `left_join`, `where`, `order_by`, `select`, `sum`, `min`, and `max`.
- Inside `sql.where` over a `LEFT JOIN`, `o == .none` and `o != .none` test whether the right-side row is absent or present.
- `render_sqlite` and `render_postgres` assign deterministic table aliases (`"t0"`, `"t1"`, `"t2"`, ...) and emit table-qualified column references (`"t0"."id"`, `"t1"."id"`) so identical column names across joined tables and self-joins never collide.
- In `sql.open` and `sql.memory`, equijoin predicates (`l.key == r.key`) automatically use matching B+ tree indexes on the right-hand table when present, matching full-scan semantics identically.

## Updates, upserts, and returning

`sql.update`, `sql.update_returning`, and `sql.do_update` reuse Smith's [base-first struct update syntax](../language/structs.md#updating-a-struct) (`Row(..base, field: expr)`) so only explicitly overridden fields appear in `SET` and unmentioned columns (such as `created_at`) are never clobbered:

```
// UPDATE matching rows (returns affected row count)
_ = try (sql.from(tasks)
  |> sql.where { t -> t.task_id == id and t.deleted_at == .none }
  |> sql.update { t -> Task(..t, title: new_title, updated_at: now_iso) })

// UPSERT with composite conflict key, partial DO UPDATE, and RETURNING *
saved = try (sql.upsert(findings, row, on_conflict: { f -> (f.household_id, f.member_id, f.id) })
  |> sql.do_update { existing, incoming ->
    Finding(..existing, summary: incoming.summary, updated_at: incoming.updated_at)
  }
  |> sql.returning())

// UPSERT with composite conflict key and DO NOTHING
_ = try (sql.upsert(cursors, row, on_conflict: { c -> (c.household_id, c.member_id, c.domain) })
  |> sql.do_nothing())
```

- `sql.update` and `sql.update_returning` lower overridden fields of `{ r -> Row(..r, field: expr) }` into `Assignment` clauses at compile time, supporting direct column-to-column references (`r.other_col`), arithmetic (`+`, `-`, `*`, `/`), comparisons and boolean logic, `if` / `else if` / `else` and simple `match` (over `Option`, `bool`, `str`, and `Int`) lowered to `CASE WHEN ... THEN ... ELSE ... END`, and `sql.coalesce(a, b)` / `??` / `Option` `match` lowered to `COALESCE`, while refusing bodies that are not struct updates, update zero columns, or call arbitrary functions.
- `sql.upsert(table, row, on_conflict: { r -> ... })` accepts a single column `{ r -> r.id }` or composite tuple `{ r -> (r.a, r.b, r.c) }` conflict key checked at compile time, returning an `Upsert[Row]` builder that defaults to `DO NOTHING`.
- `sql.do_nothing` executes `ON CONFLICT (...) DO NOTHING` and returns `Result[Nat, Error]` (`1` if inserted, `0` if skipped).
- `sql.do_update` lowers `{ existing, incoming -> Row(..existing, field: incoming.field) }` into `ON CONFLICT (...) DO UPDATE SET "field" = EXCLUDED."field"` (supporting `existing.col`, `incoming.col`, literals, `.none`, outer parameters, arithmetic, `COALESCE`, and `CASE WHEN`). Chain with `|> sql.apply()` for the affected row count or `|> sql.returning()` for decoded `List[Row]`.
- `sql.insert_returning(table, row)`, `q |> sql.update_returning { ... }`, and `u |> sql.returning()` execute with `RETURNING *` and decode affected rows into `Result[List[Row], Error]`.

## Indexes

Tables in `std.sql` support primary, unique, and secondary sorted B+ tree indexes over single columns or composite column tuples, executed through the existing `<Sql>` effect as `Statement.create_index(IndexPlan)`:

```
try sql.create_primary_index(users, "pk_users") { u -> u.id }
try sql.create_unique_index(users, "idx_email") { u -> u.email }
try sql.create_index(users, "idx_dept_age") { u -> (u.dept, u.age) }
```

- `create_primary_index`, `create_unique_index`, and `create_index` check column projections at compile time (accepting `{ u -> u.field }` or a tuple `{ u -> (u.a, u.b) }` and refusing unknown fields or arbitrary expressions). `create_index_columns(table, name, columns, unique)` constructs the same `IndexPlan` from explicit column names.
- Primary and unique indexes reject duplicate non-null keys on `insert`, `update`, `upsert`, and index creation over existing rows with `.err(.query(...))`, while allowing multiple `NULL` keys. Creating an index with the same name and definition is idempotent; redefining an existing index name with different columns or uniqueness returns `.err(.query(...))`.
- The built-in `<Fs>`-backed engine (`sql.open` and `sql.memory`) maintains every active B+ tree index in O(log N) across `insert`, `update`, `upsert`, `delete`, and nested `transaction` commit/rollback. Index creations are logged in `<path>.wal` and persisted in `<path>` across checkpoints so indexes are rebuilt automatically on reopen.
- `SELECT` (and indexed `UPDATE` / `DELETE` / `UPSERT`) automatically matches active indexes for:
  - equality predicates (`WHERE col == ?` and composite prefixes `WHERE c1 == ? AND c2 == ?`)
  - range predicates (`>=`, `>`, `<=`, `<`, including composite prefixes `WHERE c1 == ? AND c2 >= ?`)
  - sorted limits (`ORDER BY col [ASC|DESC] LIMIT k`, reading only the matching prefix or suffix of the B+ tree without scanning or sorting the full table)
- Residual non-indexed `WHERE` conjuncts are evaluated on candidate rows returned by the index scan, and results match full-table-scan semantics identically across duplicates, `NULL`s, rollbacks, and reopen/checkpoint cycles.
- `render_sqlite` and `render_postgres` render `Statement.create_index` as `CREATE [UNIQUE ]INDEX IF NOT EXISTS "name" ON "table" ("col1", ...)`.

## Parameterized fragments

For SQL features beyond the structured builder — such as CTEs and window functions — `std.sql` provides `Fragment`:

```
frag = sql.fragment("WITH ranked AS (SELECT *, ROW_NUMBER() OVER (ORDER BY age DESC) AS rn FROM users WHERE age >= ")
  |> sql.param(min_age)
  |> sql.text(") SELECT * FROM ranked WHERE rn <= ")
  |> sql.param(10)
```

- `fragment` and `text` require a plain compile-time SQL string literal. Passing an interpolated string (`"... {name}"`), a variable, or a function call is refused at compile time.
- `param` binds any `Serialize` value as a typed `Value` parameter, rendered as `?` (SQLite) or `$1, $2, ...` (PostgreSQL).
- `query_fragment` runs a `Fragment` through `SqlRo`, `query_fragment_ro` validates that the fragment is a single read-only `SELECT` or `WITH ... SELECT` statement before running it through `<SqlRo, Alloc>` (skipping leading whitespace and `--`/`/* ... */` comments, ignoring quoted literals/identifiers, dollar-quoted strings `$$...$$`/`$tag$...$tag$`, and comments, allowing a trailing semicolon and array subscripts like `arr[1]`, and returning `.err(.query(...))` on stacked statements, nested block comments, `E'...'` backslash escapes, quotes/comments/semicolons inside `[...]`, or any unquoted write/DDL/transaction/pragma keyword such as `INSERT`, `UPDATE`, `DELETE`, `REPLACE`, `MERGE`, `CREATE`, `DROP`, `ALTER`, `TRUNCATE`, `INTO`, `PRAGMA`, `BEGIN`, `COMMIT`, `ROLLBACK`, etc., including write CTEs), and `exec_fragment` runs a `Fragment` through `<Sql, Alloc>`.

## Swappable handlers and dialect rendering

Because queries target the `Sql` effect, the same `<Sql>` function runs unchanged under different handlers:

- `sql.open(path)` runs the pure-Smith `<Fs>`-backed storage and query engine over the caller's [`Fs`](fs.md) effect and returns `Result[T, Error]`. Use it with [`with`](../language/with.md) (`with sql.open(path)`) in a function returning `Result[T, sql.Error]` so open failures propagate cleanly. Opening a non-existent `path` initializes an empty database. Each standalone write and each outermost `commit(take tx)` appends a single framed, FNV-1a checksummed commit record to `<path>.wal` in O(1) without rewriting `path`, while rolled-back transactions write nothing to the WAL. On open, `sql.open` loads `path` (falling back to `<path>.ckpt` if a crash interrupted a checkpoint) and replays every valid WAL frame in order, safely ignoring any truncated or corrupted trailing frame while rejecting corrupted base files without a valid checkpoint as `.err(.storage(...))`. Checkpointing stages a checksummed snapshot with an incremented epoch to `<path>.ckpt`, replaces `path`, and clears `<path>.wal` and `<path>.ckpt`; it runs automatically once the WAL reaches 64 committed frames or 64 KiB, and can also be invoked explicitly with `sql.checkpoint(path)`. Because `sql.open` uses `<Fs, Alloc>`, it works identically against real files on disk and under an outer `fs.memory(...)`.
- `sql.open_ro(path)` opens an existing database file at `path` read-only over `<Fs, Alloc>` and handles only `<SqlRo>`. It loads `path` (falling back to `<path>.ckpt` if a checkpoint was interrupted) and replays any valid frames from `<path>.wal` in memory without creating, checkpointing, or modifying any files on disk; missing or corrupted database files return `.err(.storage(...))`.
- `sql.checkpoint(path)` loads `path` and any valid frames in `<path>.wal`, compacts them atomically into `path` via `<path>.ckpt`, and clears `<path>.wal`.
- `sql.memory` runs the exact same `<Fs>`-backed engine in a private in-memory store without intercepting the caller's outer `<Fs>`.
- `sql.memory_ro` runs an empty immutable in-memory database with only `<SqlRo>` handled.
- `sql.read_only` bridges an active `<Sql>` (or `<SqlRo>`) handler to `<SqlRo>`, enforcing read-only execution and defensively refusing write statements at runtime.
- `sql.host` is the WebAssembly host handler: it renders each `Statement` via `render_sqlite`, encodes requests and decodes responses as JSON over the module's `sql.send(address, length) -> i32` and `sql.take(address, length)` imports, and maps negative host error codes (including `-38`) to `Error.storage(...)`.
- `sql.render_sqlite(stmt)` renders any `Statement` into `Rendered(sql, params)` with `?` placeholders.
- `sql.render_postgres(stmt)` renders any `Statement` into `Rendered(sql, params)` with `$1, $2, ...` placeholders.
- Convenience helpers `render_query_sqlite`, `render_query_postgres`, `render_fragment_sqlite`, and `render_fragment_postgres` render a `Query` or `Fragment` directly.

## Continuous WAL replication, backup, and point-in-time recovery

`std.sql` includes built-in continuous WAL replication, atomic checksummed snapshot backups, and point-in-time recovery (PITR) over a swappable `BackupSink` effect:

```
pub effect BackupSink {
  pub fn put(key: str, data: List[Byte]) -> Result[(), BackupError] <Alloc>
  pub fn put_if_absent(key: str, data: List[Byte]) -> Result[(), BackupError] <Alloc>
  pub fn get(key: str) -> Result[List[Byte], BackupError] <Alloc>
  pub fn list(prefix: str) -> Result[List[BackupObject], BackupError] <Alloc>
  pub fn remove(key: str) -> Result[(), BackupError] <Alloc>
}
```

- **WAL v2 frames (`SMWL` v2 with v1 read compatibility)**: Each WAL frame carries a monotonic 64-bit sequence number (`seq: u64`) and millisecond timestamp (`timestamp_ms: u64`) covered by the frame's FNV-1a checksum (`SMWF` + `seq` + `timestamp_ms` + `len` + payload + `crc32` + `ENDF`). Existing `SMWL` v1 WAL files remain fully readable during crash recovery, `inspect_wal`, and restore.
- **Swappable `BackupSink` handlers**:
  - `sql.memory_backup_sink(initial) { ... }` provides an in-memory object store for deterministic testing with `fs.memory`, paired with `sql.fail_next_backup_puts(count) { ... }` to simulate transient outages.
  - `sql.s3_backup_sink(s3_config(endpoint, bucket, prefix: ..., auth_header: ...)) { ... }` ships objects to S3 or Cloudflare R2 over [`Fetch`](fetch.md), sending `If-None-Match: *` on `put_if_absent` (mapping HTTP 412/409 to `BackupError.already_exists` and HTTP 429/5xx/network errors to `BackupError.transient`).
- **Generation IDs and split-brain protection**: Every WAL segment (`generations/<gen_id>/wal/<epoch>_<first_seq>_<last_seq>_<last_ts>.smwl`) and snapshot (`generations/<gen_id>/snapshots/<epoch>_<seq>_<ts>.smdb`) is tagged with a generation ID from `BackupConfig` and uploaded with `put_if_absent`. Overlapping instances during rolling deploys cannot silently overwrite each other's WAL streams; conflicts are counted in `ReplicationStatus.conflict_count` and logged via `std.telemetry`.
- **Non-blocking incremental replication, retry queue, and lag telemetry**:
  - `sql.open_replicated(path, config) { ... }` and `sql.open_replicated_with(path, mut rep) { ... }` ship only newly appended WAL frames on each commit and upload an atomic FNV-1a checksummed snapshot on checkpoint.
  - Transient `BackupSink` errors never block or fail SQL commits: failed uploads remain in the replicator's retry queue with bounded exponential backoff (`base_backoff_ms`, `max_backoff_ms`, `max_retries`) and are drained automatically on subsequent commits or explicitly via `sql.flush_replicator(mut rep)`.
  - Every replication cycle emits structured [`std.telemetry`](telemetry.md) `Log` metrics (`sql.wal.replication_metrics`) carrying `wal_replication_lag_bytes`, `last_replicated_epoch`, `wal_last_replicated_seq`, and `pending_uploads`.
  - `sql.start_replicator(path, config)` and `sql.sync_replicator(mut rep)` incrementally ship new WAL bytes and checkpoints from an existing `sql.open(path)` database; `sql.backup(path, config)` uploads an atomic snapshot directly.
- **Retention pruning**: Whenever a new snapshot is uploaded (or when `sql.prune_backups(config)` is called), superseded snapshots and compacted WAL segments older than `config.retention_ms` are automatically pruned while keeping at least `config.min_snapshots_to_keep` snapshots and the PITR anchor snapshot needed for the retention window.
- **Latest and point-in-time recovery (`sql.restore`)**: `sql.restore(path, target; gen_id: ...)` reconstructs a clean local database at `path` from the latest eligible snapshot and WAL segments for `.latest`, `.at_seq(seq)`, or `.at_timestamp_ms(ts_ms)`, verifying FNV-1a checksums end-to-end and rejecting any corrupted snapshot or WAL frame with `.err(.storage(...))`.

## The forms

| Written | Is |
| --- | --- |
| `t: sql.Table[Row] = sql.table("name")` | A typed handle for table `"name"` |
| `sql.from(t)` | A `Query[Row]` reading from `t` |
| `q \|> sql.inner_join(other) { a, b -> ... }` | A compile-time checked `INNER JOIN` producing `Query[(A, B)]` |
| `q \|> sql.left_join(other) { a, b -> ... }` | A compile-time checked `LEFT JOIN` producing `Query[(A, Option[B])]` |
| `q \|> sql.where { u -> ... }` | A compile-time typechecked and lowered SQL `WHERE` predicate |
| `sql.in_list(u.col, xs)`, `sql.like(u.col, pat)`, `sql.coalesce(u.col, v)` | Compile-time `IN`, `LIKE`, and `COALESCE` helpers inside `sql.where` |
| `q \|> sql.select { r -> Summary(id: r.id, title: r.name) }` | Compile-time checked column projection returning `Query[Summary]` |
| `q \|> sql.distinct()` | Deduplicate projected result rows (`SELECT DISTINCT`) |
| `q \|> sql.order_by(.asc) { u -> u.col }` | A compile-time checked `ORDER BY` clause (`.asc` or `.desc`); chain to append tie-breakers |
| `q \|> sql.limit(n)`, `q \|> sql.offset(n)` | `LIMIT n` and `OFFSET n` pagination clauses |
| `q \|> sql.all()`, `q \|> sql.one()` | Execute a `SELECT` under `<SqlRo>` (or `<Sql>`) and decode rows via `Deserialize` |
| `q \|> sql.first()` | Execute a `SELECT` with `LIMIT 1` under `<SqlRo>` (or `<Sql>`) returning `Result[Option[Row], Error]` |
| `q \|> sql.count()` | Execute a `SELECT COUNT(*)` aggregate under `<SqlRo>` (respecting `where`, `distinct`, `joins`, and `group_by`/`having`) returning `Result[Nat, Error]` |
| `q \|> sql.sum { u -> u.col }`, `q \|> sql.min { u -> u.col }`, `q \|> sql.max { u -> u.col }` | Execute `SELECT SUM/MIN/MAX("col")` under `<SqlRo>` and return `Result[Option[K], Error]` |
| `q \|> sql.group_by { e -> e.col }` / `{ e -> (e.a, e.b) }` | Group rows by a single column or composite tuple, returning `GroupedQuery[Row]` |
| `gq \|> sql.having { g -> ... }` | Compile-time checked `HAVING` predicate over group columns and `sql.agg_count()` / `agg_sum` / `agg_min` / `agg_max` |
| `gq \|> sql.select_group { e -> Out(...) }` | Compile-time checked grouped struct projection returning `Query[Out]` |
| `sql.insert(t, row)`, `sql.insert_returning(t, row)` | Execute an `INSERT` (`Result[(), Error]`) or `INSERT ... RETURNING *` (`Result[List[Row], Error]`) under `<Sql>` |
| `q \|> sql.update { r -> Row(..r, f: v) }` | Compile-time checked `UPDATE ... SET` under `<Sql>` returning `Result[Nat, Error]` |
| `q \|> sql.update_returning { r -> Row(..r, f: v) }` | Compile-time checked `UPDATE ... SET ... RETURNING *` under `<Sql>` returning `Result[List[Row], Error]` |
| `sql.upsert(t, row, on_conflict: { r -> ... })` | Start an `INSERT ... ON CONFLICT (...)` over a single column or composite tuple |
| `u \|> sql.do_nothing()` | Execute `ON CONFLICT (...) DO NOTHING` under `<Sql>` returning `Result[Nat, Error]` |
| `u \|> sql.do_update { e, i -> Row(..e, f: i.f) }` | Configure partial `ON CONFLICT (...) DO UPDATE SET ...` without clobbering unmentioned columns |
| `u \|> sql.apply()`, `u \|> sql.returning()` | Execute an upsert under `<Sql>` returning `Result[Nat, Error]` or `RETURNING *` decoded as `Result[List[Row], Error]` |
| `q \|> sql.delete()` | Execute a `DELETE` under `<Sql>` returning `Result[Nat, Error]` |
| `sql.create_primary_index(t, name) { u -> u.id }` | Create a primary (unique) sorted B+ tree index checked at compile time |
| `sql.create_unique_index(t, name) { u -> u.col }` | Create a unique sorted B+ tree index on a single column or composite tuple |
| `sql.create_index(t, name) { u -> (u.a, u.b) }` | Create a secondary sorted B+ tree index on a single column or composite tuple |
| `sql.create_index_columns(t, name, cols, unique)` | Create a sorted B+ tree index from explicit column names |
| `sql.transaction { ... }` | Run a block in a transaction under `<Sql>`; commit on `.ok`, roll back on `.err` |
| `sql.begin()`, `sql.commit(take tx)`, `sql.rollback(take tx)` | Low-level linear `Tx` operations |
| `sql.fragment("...") \|> sql.param(v) \|> sql.text("...")` | Parameterized SQL fragment refusing dynamic SQL strings at compile time |
| `sql.query_fragment_ro(f)` | Validate a single read-only `SELECT` / `WITH ... SELECT` fragment and execute it under `<SqlRo, Alloc>` |
| `with sql.open(path)` / `sql.open(path) { ... }` | Persistent `<Fs, Alloc>`-backed `<Sql>` handler with append-only WAL and crash recovery |
| `with sql.open_ro(path)` / `sql.open_ro(path) { ... }` | Read-only `<Fs, Alloc>`-backed `<SqlRo>` handler; replays WAL in memory without modifying disk |
| `sql.checkpoint(path)` | Atomically compact `<path>.wal` into `path` and clear the WAL |
| `sql.inspect_wal(bytes)` | Strictly parse and verify all frames in a `SMWL` v1 or v2 WAL buffer |
| `sql.memory_backup_sink(initial) { ... }` | In-memory `<BackupSink>` handler for deterministic tests |
| `sql.fail_next_backup_puts(n) { ... }` | Fault-injection `<BackupSink>` wrapper simulating `n` transient put failures |
| `sql.s3_backup_sink(cfg) { ... }` | S3 / Cloudflare R2 `<BackupSink>` handler over `<Fetch>` with `If-None-Match: *` |
| `sql.open_replicated(path, cfg) { ... }` / `open_replicated_with` | Persistent `<Sql>` handler with continuous WAL replication, checkpoint snapshots, retry queue, telemetry, and pruning |
| `sql.backup(path, cfg)` | Upload an atomic checksummed snapshot of `path` to `<BackupSink>` with pruning and telemetry |
| `sql.start_replicator`, `sql.sync_replicator`, `sql.flush_replicator`, `sql.prune_backups` | Incremental WAL replicator, non-blocking retry queue flush, and retention pruning |
| `sql.restore(path, .latest \| .at_seq(s) \| .at_timestamp_ms(ts))` | Reconstruct a clean local database from snapshot + WAL with end-to-end FNV-1a verification |
| `sql.memory { ... }` | In-memory `<Sql>` engine without intercepting the caller's `<Fs>` |
| `sql.memory_ro { ... }` | Empty immutable in-memory `<SqlRo>` handler |
| `sql.read_only { ... }` | Bridge an active `<Sql>` handler to `<SqlRo>` with defensive runtime write refusal |
| `sql.host { ... }` | WebAssembly host `<Sql>` handler over `sql.send` / `sql.take` imports |
| `sql.render_sqlite(stmt)`, `sql.render_postgres(stmt)` | Dialect-specific SQL rendering (`?` vs `$1, $2, ...`) |

