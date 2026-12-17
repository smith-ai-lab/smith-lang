---
type: specification
title: Importing a module
description: A use with no list brings in the module itself under its last path segment, as gives it another name, and a name two modules share is written with its module.
status: partial
built:
  - "`use a.b`, which brings in the module of a project or of the library itself under its last segment, and `use a.b as c`, which brings it in as `c`, so that `b.name(x)` or `c.name(x)` calls a name of the module that the module writes with `pub`, a function or the construction of a struct, with the module's own names, as in the file that defines them, and an `impl` where it was; nothing is added to the executable by writing the module"
  - "an error at its place for a module whose last segment is the last segment of another imported without `as`, for a name of a module that the file defines, lists, or the prelude holds, for a name written with a module that is not imported, and for a name the module keeps private or does not have; and a warning from `smith check` for a module imported and never written before a name"
  - "combining `as` after a module with a selective name list (`use a.b as c (name)` and `use a.b as c (name as local)`), binding both `c` as the module qualifier and the listed names unqualified in one `use` line, with all collision and unused-import checks applying to both `c` and the listed names, while refusing `as` on a module prefix (`use std as s (...)`) and refusing an empty list `()`"
  - "a `pub` type of a module written with the module, as in `transaction.Transaction` or `anim.Frame`, wherever a type is written and in a `match` pattern of an enum's case (`b.T.case`), with the same errors at their places"
  - "grouped module imports `use parent (a, b)` (and `use parent (a as c, b)`) for `std` and for project folders whose prefix is not itself a module, identical to writing `use parent.a` and `use parent.b` on separate lines, with errors for a missing submodule, a module listed twice in a group, or a second qualifier import of the same module, and a warning from `smith check` at an unused module in the group"
  - "a module qualifier import (`use a.b` or `use a (b)`) alongside a name-list import (`use a.b (name)`) of the same module in one file, allowing both `b.other` and `name`"
  - "calling compiler-built functions and naming compiler-built items of a standard library module through its module qualifier, as in `list.push(mut xs, 1)`, `list.freeze(take xs)`, or `int.wrapping_add(a, b)`, identical to importing them directly"
  - "a `pub` effect or effect group of a module written with the module, as in `<console.Console>`, `<c.Console>`, `fn(str) <console.Console>`, or `with console.Console(...)`, identical to importing the effect directly, with the same errors at their places for a private, missing, or unimported module qualifier"
  - "importing names from an already-imported module qualifier (`use std (console)` or `use std.console` followed by `use console (Console)`, or `use std.console as c` followed by `use c (Console, print)`, and the same for project modules), identical to writing the full module path, with ambiguity refused at the `use` line when a top-level project module or folder shares the qualifier's name"
---

# Importing a module

A `use` with no list brings in the module itself, under its last path segment. Its names are written with the module's name before them.

```
use db.transaction

fn transfer(db: Db) -> Result[(), DbError] <Net> {
  t: transaction.Transaction = transaction.begin(db)
  transaction.commit(t)
}
```

`db.transaction` is imported as `transaction`, its last segment, so `Transaction` is written `transaction.Transaction` and `begin` is written `transaction.begin`.

## A type of a module

A `pub` type of an imported module is written with the module's name wherever a type goes: a binding, a parameter, a result, a field, a type argument, or a `match` pattern of an enum's case.

```
use db.transaction

fn finish(t: transaction.Transaction) -> transaction.State {
  match transaction.status(t) {
    transaction.State.open { transaction.State.closed }
    transaction.State.closed { transaction.State.closed }
  }
}
```

## An effect of a module

A `pub` effect or effect group of an imported module is written with the module's name wherever an effect goes: a signature, a function type, an effect group, or a handler.

```
use std (console)

fn main() <console.Console> {
  console.print("hi")
}
```

Naming an effect through its module means the same as listing the effect with `use` and writing its name alone.

## A name that two modules share

When two modules export the same name and a file uses both, the name cannot be listed from both, as [Importing with use](use.md#two-names-that-are-the-same) says. The modules are imported and the name is written with its module.

```
use db.transaction
use ui.animation

t = transaction.begin(db)
a = animation.begin(view)
```

Both modules export `begin`. Each call says which module's it is. Where the file uses only that one name of a module, giving the name another name in the list, as `use ui.animation (begin as start)`, says the same with less.

## A different name for a module

`as` gives the module another name. It is written when two last segments clash.

```
use db.transaction
use ui.animation as anim

t = transaction.begin(db)
a = anim.begin(view)
```

Here `ui.animation` is imported as `anim`, and the other is still `transaction`.

## Grouping modules under one prefix

Several submodules under the same prefix can be imported on one line by listing them in parentheses after the prefix.

```
use std (int, map, text)
use db (rows, transaction)
```

Each name in the list brings in that submodule under its own name, or under another name with `as`, behaving the same as writing `use std.int`, `use std.map`, and `use std.text` on separate lines.

```
use std (map as m, text)
```

`std` is always a prefix for submodules of the standard library. Any other prefix is a group of submodules when no module exists at the prefix itself and at least one listed name is a submodule under it; when a module exists at that path, `use m (a, b)` lists names of `m` as [Importing with use](use.md) describes.

Listing the same submodule twice in a group, as `use std (map, map)`, or importing the same module again as a qualifier, as `use std (map)` together with `use std.map`, is refused.

## A module and its names together

A file may bind a module qualifier and list specific names from that same module in a single `use` line by writing `as` before the list:

```
use std.sql as sql (Sql)
use std.nn.attention as attn (Attention)
```

Here `sql` is the module qualifier (`sql.from(...)`) and `Sql` is in scope unqualified (`<Sql>`). Item aliases work inside the list as usual (`use std.sql as db (Sql, Error as DbError)`). `as` applies only to a module, not to a module prefix (`use std as s (sql, http)` is refused), and an empty list `()` is refused.

A file may also import a module as a qualifier and list specific names from it on a second `use` line, writing either the full module path or the qualifier already imported above it.

```
use std (map, text)
use map (Map)
```

Then `Map` is written unqualified while other names of `std.map` are written as `map.insert` or `map.update`. The same holds after `use db.transaction` followed by `use transaction (Transaction)`, or after `use std.console as c` followed by `use c (Console, print)`. If a top-level project file or folder shares the qualifier's name (such as a local `console.smith` alongside `use std (console)`), `use console (...)` is refused as ambiguous rather than picking one silently. A listed name still cannot clash with the module's qualifier name in the same file, and two name-list `use` lines for the same module are refused.

## The same rules as a list

All `use` lines sit at the top of the file, at most one qualifier import and one name-list import per module, and nothing is re-exported, as [Importing with use](use.md) describes.

## The forms

| Written | Means |
| --- | --- |
| `use m (a, b)` | The names `a` and `b` of module `m` are in this file |
| `use m (a as c)` | The name `a` of `m` is in this file as `c` |
| `use a.b` | The module itself, as `b`, so `b.name` is a name of it |
| `use a.b as c` | The module itself, as `c`, so `c.name` is a name of it |
| `use a.b as c (name)` | Both the module itself as `c` (`c.other`) and `name` unqualified |
| `use a.b as c (name as local)` | Both the module itself as `c` and `name` unqualified as `local` |
| `use p (a, b)` | The submodules `p.a` and `p.b`, as `a` and `b` |
| `use p (a as c, b)` | The submodule `p.a` as `c` and `p.b` as `b` |
| `use a.b` and `use a.b (name)` | Both `b.other` and `name` are in this file |
| `use a.b` and `use b (name)` | Same as `use a.b` and `use a.b (name)`, using the imported qualifier |
| `use a.b as c` and `use c (name)` | Same as `use a.b as c` and `use a.b (name)` |

Next: [Where an impl lives](impl-placement.md)
