---
type: specification
title: Map
description: Map, which finds a value by its key, kept in the order its entries were added, and the Hash trait a key needs.
status: built
built:
  - "`Hash`, which a whole number, `bool`, `()`, `str`, and every struct, enum, tuple, or list is given unless a part lacks it, which `without Hash for T` takes away, and which a type's own `impl` replaces"
  - "`Map` and `insert` in `std.map`, written in Smith: `[]` as the empty map where a map is expected, `insert(mut m, k, v)` growing in place, `m[k]` through `Index` with `valid` `true`, `m.size`, `m.keys`, and `m.values` as `pub` fields in insertion order with `same_size: keys.size == values.size` as a proof field, and a key type without `Eq` or `Hash` refused"
  - "`update(mut m, k, initial, f)` in `std.map`, updating an existing value in place with `f` or inserting `initial` in one lookup"
  - "`insert_if_absent(mut m, k, v)` and `get_or_insert(mut m, k, initial)` in `std.map`, probing once and keeping insertion order"
  - "`impl[K, V] Iterate[Map[K, V], (K, V)]` in `std.map` (with `Discard[K]` and `Discard[V]`), walking `(key, value)` pairs in insertion order with no allocation"
  - "`impl[T] Serialize[Map[str, T]]` (with `Serialize[T]`) and `impl[T] Deserialize[Map[str, T]]` (with `Deserialize[T]` and `Discard[T]`) in `std.map`, writing and reading maps with string keys in insertion order"
---

# Map

A `Map[K, V]` holds values, each under a key, and finds a value by its key in a time that does not grow with the size of the map.

```
use std.map (Map, insert)

fn ages() -> Map[str, Byte] <Alloc> {
  mut m: Map[str, Byte] = []
  insert(mut m, "ada", 36)
  insert(mut m, "alan", 41)
  m
}

fn age_of(m: Map[str, Byte], name: str) -> Byte {
  match m[name] {
    .some(age) { age }
    .none { 0 }
  }
}
```

- `[]` is the empty map where a map is expected.
- `insert(mut m, k, v)` puts the value under the key, in place of any value the key had. A map is a value, as a [`List`](list.md) is: it has no `Copy`, and `insert` changes the `mut` map it is given in place.
- `insert_if_absent(mut m, k, v)` inserts `v` under `k` and returns `true` when `k` is not in `m`, or leaves `m` unchanged and returns `false` when `k` is already present, in a single hash and probe.
- `get_or_insert(mut m, k, initial)` returns the existing value under `k` when `k` is in `m`, or inserts `initial` under `k` and returns it when `k` is absent, in a single hash and probe (requiring `Copy[V]`).
- `update(mut m, k, initial, f)` replaces the value under `k` with `f(v)` if `k` is in `m`, or inserts `initial` if it is not, looking up `k` once.
- `m[key]` is `.some` of the value under the key, or `.none`. A map implements [`Index`](../language/indexing.md) with a `valid` that is `true`, since it answers for every key.
- `m.size` is the number of entries.

```
use std.int (saturating_add)
use std.map (Map, update)

fn count_words(words: List[str]) -> Map[str, Nat] <Alloc> {
  mut counts: Map[str, Nat] = []
  loop w in words {
    update(mut counts, w, 1, fn(c) { saturating_add(c, 1) })
  }
  counts
}
```

A map keeps its entries in the order their keys were first added. `m.keys` and `m.values` are lists in that order, and the value at a place belongs to the key at the same place. `Map` carries a [proof field](../language/proof-fields.md) that `keys.size == values.size`, so a loop over `0..m.keys.size` indexes `m.values[i]` without an extra check. `Map[K, V]` also implements [`Iterate`](../language/iterate.md) with elements of type `(K, V)` (requiring `Discard[K]` and `Discard[V]`), so `loop (k, v) in m` visits each `(m.keys[i], m.values[i])` pair in insertion order with no allocation.

```
fn oldest(m: Map[str, Byte]) -> Byte {
  mut top: Byte = 0
  loop (_, age) in m {
    if age > top { top = age }
  }
  top
}
```

A key needs [`Eq`](../language/comparisons.md), to be told from another key, and `Hash`, to be found. `Hash` is given automatically, as `Eq` is: a struct, an enum, a tuple, or a list has it unless one of its parts lacks it, `without Hash for T` takes it away, and a type's own `impl` replaces the one it was given. Two keys that are equal have the same hash, whoever wrote the `hash`: equal keys are the same value, and a function gives the same answer for the same value. So a type's own `Hash` cannot break a map.

```
trait Hash[T] {
  fn hash(value: T) -> u64
}
```

The hash of a value is the same in every run, so nothing about a map differs from one run to the next.

A map is laid out for the processor's cache in flat arrays with no links between entries.

- The keys lie one after another, and so do the values, apart from the keys. A search reads keys and never a value, and reads a value only once its key is found.
- A flat array of 1-byte control tags (`0` for empty, `0x80 | h2` for occupied) sits alongside a parallel array of slot indices into `keys` and `values`. A search probes linearly through the compact control bytes and touches `slots` and `keys` only when a control byte matches.
