---
type: specification
title: Set
description: Set, which keeps distinct values in the order they were added and tests membership in constant time.
status: built
built:
  - "`Set`, `insert`, and `has` in `std.set`, written in Smith: `[]` as the empty set where a set is expected, `insert(mut s, v) -> bool` growing in place in a single hash and probe, `has(s, v) -> bool`, `s.size` and `s.items` as `pub` fields in insertion order, and elements without `Eq` or `Hash` refused"
  - "`impl[T] Iterate[Set[T], T]` in `std.set` (with `Discard[T]`), walking items in insertion order with no allocation"
---

# Set

A `Set[T]` holds distinct values and tests whether a value is present in a time that does not grow with the size of the set.

```
use std.set (Set, has, insert)

fn seen_names() -> Set[str] <Alloc> {
  mut s: Set[str] = []
  _ = insert(mut s, "ada")
  _ = insert(mut s, "alan")
  _ = insert(mut s, "ada")
  s
}

fn knows(s: Set[str], name: str) -> bool {
  has(s, name)
}
```

- `[]` is the empty set where a set is expected.
- `insert(mut s, v)` adds `v` to `s` in place and returns `true` when `v` was not already present, or leaves `s` unchanged and returns `false` when `v` was already present, in a single hash and probe. A set is a value, as a [`List`](list.md) is: it has no `Copy`, and `insert` changes the `mut` set it is given in place.
- `has(s, v)` returns `true` when `v` is in `s`, and `false` otherwise.
- `s.size` is the number of distinct elements.

A set keeps its elements in the order they were first added. `s.items` is a list of the elements in that order. `Set[T]` implements [`Iterate`](../language/iterate.md) with elements of type `T` (requiring `Discard[T]`), so `loop v in s` visits each element in insertion order with no allocation.

```
use std.int (saturating_add)
use std.set (Set)

fn sum_unique(s: Set[Nat]) -> Nat {
  mut total: Nat = 0
  loop v in s {
    total = saturating_add(total, v)
  }
  total
}
```

An element needs [`Eq`](../language/comparisons.md) and [`Hash`](map.md) (and `Discard` for `insert` and `Iterate`).

A set uses the same flat open-addressing layout as [`Map`](map.md): a dense `items` list in insertion order, a compact array of 1-byte control tags (`0` for empty, `0x80 | h2` for occupied), and a parallel array of slot indices into `items`.
