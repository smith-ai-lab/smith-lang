---
type: specification
title: List functions
description: The functions of std.list that search and compare any list, such as starts_with, find, and contains, which a text uses as its bytes, and append.
status: built
---

# List functions

The module `std.list` holds the functions that ask a question of a [`List`](list.md) and the one that joins two. Each is written once, for a list of any `T`, and a [`str`](../language/text.md) is used as its bytes, so the same function answers for text.

```
use std.list (starts_with)

fn is_arrow(source: str) -> bool { starts_with(source, "->") }
```

`is_arrow("->x")` is `true`, and `is_arrow("-")` is `false`. A `str` is passed where a `List[u8]` is expected, with no call and no copy.

## Asking where an element is

`contains` says whether an element is in the list, and `index_of` says where the first one equal to it is. Both need `T` to have [`Eq`](../language/comparisons.md), to tell one element from another.

```
fn contains[T: Eq](xs: List[T], x: T) -> bool
fn index_of[T: Eq](xs: List[T], x: T) -> Option[Nat]
```

```
use std.list (contains, index_of)

fn demo() -> (bool, Option[Nat], Option[Nat]) <Alloc> {
  xs: List[Nat] = [3, 5, 8]
  ys: List[Nat] = [3, 5, 8, 5]
  (contains(xs, 5), index_of(ys, 5), index_of("a=b", '='))
}
```

`contains(xs, 5)` is `true`. `index_of(ys, 5)` is `.some(1)`, the place of the first one. `index_of("a=b", '=')` is `.some(1)`, a place in bytes. An element that is not there gives `false` and `.none`, and the empty list holds nothing, so `contains(empty, 5)` is `false` and `index_of(empty, 5)` is `.none`.

## Asking where a part is

`find` gives the place where a part first begins, and `starts_with` and `ends_with` ask whether a part is at the front or at the back. The part is a list of the same type.

```
fn find[T: Eq](xs: List[T], part: List[T]) -> Option[Nat]
fn starts_with[T: Eq](xs: List[T], prefix: List[T]) -> bool
fn ends_with[T: Eq](xs: List[T], suffix: List[T]) -> bool
```

```
use std.list (ends_with, find, starts_with)

fn demo() -> (Option[Nat], bool, bool) <Alloc> {
  xs: List[Nat] = [1, 2, 3]
  (find("let x = 1", "x ="), starts_with(xs, [1, 2]), ends_with("main.smith", ".smith"))
}
```

`find("let x = 1", "x =")` is `.some(4)`. `starts_with(xs, [1, 2])` is `true`, and `ends_with("main.smith", ".smith")` is `true`.

A part is found where it first begins, so `find("abab", "ab")` is `.some(0)`. A part that is not there gives `.none`.

## What they give at the edges

- An empty `part` is found at 0, in any list, even an empty one: `find([1, 2], [])` is `.some(0)` and `find("", "")` is `.some(0)`.
- An empty `prefix` or `suffix` is one every list has: `starts_with(xs, [])` and `ends_with(xs, [])` are `true`, for an empty `xs` too.
- A part longer than the list is not in it. `find([1], [1, 2])` is `.none`, and `starts_with([1], [1, 2])` and `ends_with([1], [1, 2])` are `false`.
- A list that is empty holds no element, so `contains` is `false` and `index_of` is `.none` of it.

## Joining two lists

`append` adds the elements of `b` after those of `a`, which it is passed `mut`. It needs no `Eq`, as it compares nothing, and it allocates, as [`push`](list.md) does.

```
fn append[T: Copy](a: mut List[T], b: List[T]) <Alloc>
```

```
use std.list (append)

fn demo() -> (List[Nat], List[Nat]) <Alloc> {
  mut a: List[Nat] = [1, 2]
  append(mut a, [3])
  mut b: List[Nat] = []
  append(mut b, [3])
  (a, b)
}
```

`a` is `[1, 2, 3]` and `b` is `[3]`. With an empty `b`, `a` is as it was.

`append` is built as `push` is. It changes `a` as `push` changes its list, so `append(mut out, more)` grows `out` in place, as [a list is never copied unasked](../language/ownership.md#a-list-is-never-copied-unasked). It tests once whether `a`'s memory has room for the elements of `b`, and when it has not, asks once for memory that holds both and copies `a`'s elements, then it copies the elements of `b` after them in one go. `b` is lent, and its elements are copied, so `T` has `Copy`: a list of lists is joined with `push`.

## The forms

| Written | Gives |
| --- | --- |
| `contains(xs, x)` | `true` when an element of `xs` equals `x` |
| `index_of(xs, x)` | `.some` of the place of the first element equal to `x`, or `.none` |
| `find(xs, part)` | `.some` of the place where `part` first begins, or `.none`; an empty `part` is at 0 |
| `starts_with(xs, prefix)` | `true` when `xs` begins with `prefix`; an empty `prefix` is always one |
| `ends_with(xs, suffix)` | `true` when `xs` ends with `suffix`; an empty `suffix` is always one |
| `append(mut a, b)` | `a` with the elements of `b` after its own, with `Alloc` |
