---
type: specification
title: SQL queries
description: The Sql effect, linear Tx transactions, the typed |> query builder with compile-time predicate and projection lowering, parameterized fragments, and swappable handlers including pure-Smith <Fs> persistence (sql.open and scoped sql.memory) and SQLite/PostgreSQL dialect rendering.
status: partial
built:
  - "`std.sql` with `pub effect Sql` (`query`, `execute`, `begin`, `commit`, `rollback`), linear `Tx` (`without Copy` and `without Discard`), `make_tx`, `tx_id`, `release_tx`, and `transaction`"
  - "typed `|>` query builder (`table`, `from`, `where`, `order_by`, `limit`, `all`, `one`, `max`, `insert`, `delete`) over plain row structs using `Serialize` and `Deserialize`"
  - "pure-Smith `Code[T]` compile-time predicate and projection lowering in `sql.where` (`u.field`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `and`, `or`, `not`, literals, `.none`, and outer-scope captured variables bound as `Value` parameters), `sql.order_by` (`{ u -> u.field }`), and `sql.max` (`{ u -> u.field }`), with compile-time refusal of unsupported expressions"
  - "parameterized `Fragment` escape hatch (`fragment`, `text` as pure-Smith `Code[T]` functions refusing dynamic or interpolated SQL strings at compile time, plus `param`, `append_fragment`, `query_fragment`, `exec_fragment`)"
  - "single pure-Smith `<Fs>`-backed storage and query engine: `open(path)` persists to `path` with an append-only checksummed WAL (`<path>.wal`) over `<Fs, Alloc>` (initializing empty if missing, appending O(1) framed commits without rewriting `path`, ignoring truncated or corrupted WAL tails on crash recovery, compacting atomically via `<path>.ckpt` automatically or via `checkpoint(path)`, and rejecting corrupted base files cleanly), and `memory` runs the same `<Fs>`-backed engine in a private `fs.memory` scoped inside its `<Sql>` handler operations without intercepting the caller's `<Fs>`; plus `render_sqlite` (`?`) and `render_postgres` (`$1, $2, ...`) dialect renderers"
  - "`host`, the WebAssembly host handler, which renders SQL requests as JSON and exchanges them through the module's `sql.send` and `sql.take` imports"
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

`users` is a `sql.Table[User]` created with `users: sql.Table[User] = sql.table("users")`. Rows are plain structs encoded with [`Serialize`](serialize.md) on `insert` and decoded with [`Deserialize`](deserialize.md) on `all` and `one`.

## The effect

The effect carries dialect-agnostic structured statements and raw column/value rows (`RowData`), with no generic parameters on its operations.

```
pub effect Sql {
  pub fn query(stmt: Statement) -> Result[List[RowData], Error] <Alloc>
  pub fn execute(stmt: Statement) -> Result[Nat, Error] <Alloc>
  pub fn begin() -> Result[Tx, Error]
  pub fn commit(tx: take Tx) -> Result[(), Error]
  pub fn rollback(tx: take Tx) -> Result[(), Error]
}

pub struct Tx {
  id: Nat
}

without Copy for Tx
without Discard for Tx
```

- `query` executes a `Statement` (`SelectPlan`, `MaxPlan`, or `Fragment`) and returns rows of `ColumnValue` pairs.
- `execute` executes a write `Statement` (`InsertPlan`, `DeletePlan`, or `Fragment`) and returns the number of affected rows.
- `begin`, `commit`, and `rollback` manage a transaction using a linear `Tx` handle.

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

`sql.where`, `sql.order_by`, and `sql.max` are ordinary [functions over code](../language/code.md) over `Code[T]`, so predicates and column projections are checked and lowered at **compile time**:

- Smith's normal typechecker checks the lambda against `Row`: unknown columns (`u.missing`), mismatched operand types (`u.age >= "oops"`), and non-boolean predicates are refused as ordinary type errors.
- Supported predicate expressions are lowered into structured `sql.Expr` values at compile time:
  - row column reads (`u.field`)
  - comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`)
  - boolean logic (`and`, `or`, `not`)
  - literals (`true`, `false`, numbers, strings, `.none`)
  - outer-scope captured variables and field reads (`min_age`, `cfg.limit`), which are always bound as `sql.Value` parameters via `Serialize` and never interpolated into SQL text
- Unsupported expressions inside `sql.where` — such as calling an arbitrary Smith function (`helper(u.age) > 0`), indexing a list, interpolated strings, local bindings, or mutations — are refused at compile time.
- `sql.order_by` and `sql.max` accept only a single column projection `{ u -> u.field }` and refuse any other expression at compile time.
- `sql.max` executes `SELECT MAX("field") FROM "table" [WHERE ...]` and returns `Result[Option[K], Error] <Sql, Alloc>`: `.ok(.none)` when no rows match (or all values are null), and `.ok(.some(value))` otherwise.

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
- `query_fragment` and `exec_fragment` run a `Fragment` through the `Sql` effect.

## Swappable handlers and dialect rendering

Because queries target the `Sql` effect, the same `<Sql>` function runs unchanged under different handlers:

- `sql.open(path)` runs the pure-Smith `<Fs>`-backed storage and query engine over the caller's [`Fs`](fs.md) effect and returns `Result[T, Error]`. Use it with [`with`](../language/with.md) (`with sql.open(path)`) in a function returning `Result[T, sql.Error]` so open failures propagate cleanly. Opening a non-existent `path` initializes an empty database. Each standalone write and each outermost `commit(take tx)` appends a single framed, FNV-1a checksummed commit record to `<path>.wal` in O(1) without rewriting `path`, while rolled-back transactions write nothing to the WAL. On open, `sql.open` loads `path` (falling back to `<path>.ckpt` if a crash interrupted a checkpoint) and replays every valid WAL frame in order, safely ignoring any truncated or corrupted trailing frame while rejecting corrupted base files without a valid checkpoint as `.err(.storage(...))`. Checkpointing stages a checksummed snapshot with an incremented epoch to `<path>.ckpt`, replaces `path`, and clears `<path>.wal` and `<path>.ckpt`; it runs automatically once the WAL reaches 64 committed frames or 64 KiB, and can also be invoked explicitly with `sql.checkpoint(path)`. Because `sql.open` uses `<Fs, Alloc>`, it works identically against real files on disk and under an outer `fs.memory(...)`.
- `sql.checkpoint(path)` loads `path` and any valid frames in `<path>.wal`, compacts them atomically into `path` via `<path>.ckpt`, and clears `<path>.wal`.
- `sql.memory` runs the exact same `<Fs>`-backed engine in a private `fs.memory` scoped strictly inside its `<Sql>` handler operations, so code inside `sql.memory { ... }` that calls `fs.read_all` or `fs.write_all` still hits the caller's outer `<Fs>` untouched.
- `sql.host` is the WebAssembly host handler: it renders each `Statement` via `render_sqlite`, encodes requests and decodes responses as JSON over the module's `sql.send(address, length) -> i32` and `sql.take(address, length)` imports, and maps negative host error codes (including `-38`) to `Error.storage(...)`.
- `sql.render_sqlite(stmt)` renders any `Statement` into `Rendered(sql, params)` with `?` placeholders.
- `sql.render_postgres(stmt)` renders any `Statement` into `Rendered(sql, params)` with `$1, $2, ...` placeholders.
- Convenience helpers `render_query_sqlite`, `render_query_postgres`, `render_fragment_sqlite`, and `render_fragment_postgres` render a `Query` or `Fragment` directly.

## The forms

| Written | Is |
| --- | --- |
| `t: sql.Table[Row] = sql.table("name")` | A typed handle for table `"name"` |
| `sql.from(t)` | A `Query[Row]` reading from `t` |
| `q \|> sql.where { u -> ... }` | A compile-time typechecked and lowered SQL `WHERE` predicate |
| `q \|> sql.order_by(.asc) { u -> u.col }` | A compile-time checked `ORDER BY` clause (`.asc` or `.desc`) |
| `q \|> sql.limit(n)` | A `LIMIT n` clause |
| `q \|> sql.all()`, `q \|> sql.one()` | Execute a `SELECT` and decode rows via `Deserialize` |
| `q \|> sql.max { u -> u.col }` | Execute a `SELECT MAX("col")` aggregate and return `Result[Option[K], Error]` |
| `sql.insert(t, row)`, `q \|> sql.delete()` | Execute an `INSERT` (`Result[(), Error]`, via `Serialize`) or `DELETE` (`Result[Nat, Error]`) |
| `sql.transaction { ... }` | Run a block in a transaction; commit on `.ok`, roll back on `.err` |
| `sql.begin()`, `sql.commit(take tx)`, `sql.rollback(take tx)` | Low-level linear `Tx` operations |
| `sql.fragment("...") \|> sql.param(v) \|> sql.text("...")` | Parameterized SQL fragment refusing dynamic SQL strings at compile time |
| `with sql.open(path)` / `sql.open(path) { ... }` | Persistent `<Fs, Alloc>`-backed `<Sql>` handler with append-only WAL and crash recovery |
| `sql.checkpoint(path)` | Atomically compact `<path>.wal` into `path` and clear the WAL |
| `sql.memory { ... }` | Same `<Fs>`-backed `<Sql>` engine in a private in-memory filesystem without intercepting the caller's `<Fs>` |
| `sql.host { ... }` | WebAssembly host `<Sql>` handler over `sql.send` / `sql.take` imports |
| `sql.render_sqlite(stmt)`, `sql.render_postgres(stmt)` | Dialect-specific SQL rendering (`?` vs `$1, $2, ...`) |
