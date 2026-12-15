---
type: specification
title: List
description: List, an array kept together with its size, which can grow.
status: partial
built:
  - "a `List` of any type a program can make, written `List[u8]` or `List[Person]`, built from `[]` or a literal such as `[1, 2, 3]` where a list of a known type is expected, grown with `push`, which changes the list it is passed `mut` and writes in place while the memory has room, wherever the list is held, in a `mut`, in a field, or as what a function takes and returns, and read with `size`, a `Nat`, and an index, a `Nat` that is proven in range, of a `mut` as of any name, where `xs[i].field` reads only that field"
  - "a list may be held inside a struct, a tuple, an enum, or another list, and be a function's parameter and result, and a list is held by one name, so no name sees another's `push`, and `copy` of `std.list` gives a new list of the same elements"
  - "a function with a type parameter, bounded by `Eq` or `Ord` or by nothing, takes and gives a `List[T]`, reads its size and elements, compares them, loops over them, and pushes, and is specialised for each element type as any generic function is; a list written out where `T` is settled by no other argument is refused with one error, as is `[]`, and one where another argument settles it takes that type"
  - "`loop v in xs` over a `List` of any type, which is built as [`loop`](../language/loop.md) says"
  - "`==` of two lists of one type, and `Fmt` and `Repr` of a list, each as its element has them, alone and inside a struct, a tuple, an `Option`, or another list; the same for a `Slice`"
  - "a pattern in brackets in a `match` on a `List`, which matches a list of exactly that many elements, each part being any pattern, a bare name at the end taking the whole list"
  - "an element of a `mut` list assigned as `xs[i] = e`, as [Indexing](../language/indexing.md#assigning-an-element) says"
  - "`xs[..]`, `xs[a..]`, `xs[..b]`, and `xs[a..b]` on a `List`, producing a borrowed [`Slice`](slice.md) without consuming `xs`, as [A slice of a list](../language/ranges.md#a-slice-of-a-list) says"
  - "`with_capacity` of `std.list`, which returns an empty list with pre-allocated storage for at least `cap` elements"
  - "`get` of `std.list`, which gives `.some(xs[i])` when `i < xs.size` and `.none` otherwise in O(1) time"
  - "not `items`, summing, or a name for an element that cannot be copied in a pattern in brackets"
---

# List

A `List[T]` is an [array](../language/arrays.md) kept together with its size, for a sequence whose length is known only when the program runs. It is an ordinary struct, in which the type of one field mentions the field before it.

```
struct List[T] {
  size: Nat
  items: [size]T
}
```

- `size` is a `Nat` below 2 to the 48, as each element has at least a byte and no address of x86-64 or arm64 has more than 48 bits, so `arith` knows that the `size` of a list is a `0..2^48` wherever the list is read from, a `loop` over a list has fewer than 2 to the 48 passes, and a count of elements is proven, as [Inference](../language/inference.md#a-name-a-loop-changes-by-itself) says. A `requires` on the size gives a smaller bound.
- `items` is an array like any other, so an index proven to be below `size` needs no check, and it can be sliced, looped over, and summed.
- A list implements [`Index`](../language/indexing.md), so `list[i]` reads the element `list.items[i]`, and it compiles where `i < list.size` is proven:

  ```
  impl[T] Index[List[T], Nat, T] {
    fn valid(c: List[T], i: Nat) -> bool { i < c.size }
    fn at(c: List[T], i: Nat) -> T { c.items[i] }
  }

  fn total(list: List[f32]) -> f32 {
    mut sum = 0.0
    loop i in 0..list.size { sum = sum + list[i] }
    sum
  }
  ```
- `[]` is the empty list, and a literal such as `[1, 2, 3]` becomes a list where one is expected.
- A pattern in brackets matches a list of exactly that many elements, as [Patterns in brackets](../language/array-patterns.md) says, which is how a program reads its arguments:

  ```
  fn main(args: List[str]) -> Result[(), CliError] <Console, Fs, Alloc> {
    match args {
      [] { usage() }
      ["build", path] { build(path) }
      ["run", path] { run(path) }
      other { unknown(other) }
    }
  }
  ```
- `push` adds one element to the end of a list it is passed [`mut`](../language/mut-parameters.md), as `push(mut xs, 3)`. When the list has room it is written in place, wherever it is held, and otherwise its elements are copied into memory with room for twice as many, or for one when there are none. The memory of a list holds its elements and nothing else.

```
fn push[T](list: mut List[T], item: take T) <Alloc>
```

- `with_capacity` gives an empty list with room already allocated for at least `cap` elements, so the first `cap` calls to `push` write in place without reallocating. When `cap` is `0`, no memory is allocated.

```
fn with_capacity[T](cap: Nat) -> List[T] <Alloc>
```

A list is what a program builds, and [`freeze`](slice.md), a function of `std.list` as `push`, `with_capacity`, and `copy` are, turns one that is done into a `Slice`, which is shared freely. A list is never copied unless `copy` is written: `push` changes the list it is given where it is, and a list used after it is given away is refused, as [Ownership](../language/ownership.md#a-list-is-never-copied-unasked) says.

```
fn copy[T: Copy](list: List[T]) -> List[T] <Alloc>
```

`copy(xs)` gives a new list of the same elements, which `xs` lends and `push` to either does not change in the other. It needs `T: Copy`, so a list of lists is copied by copying each list in it.

```
fn get[T: Copy](xs: List[T], i: Nat) -> Option[T]
```

`get(xs, i)` gives `.some(xs[i])` when `i < xs.size` and `.none` otherwise, in O(1) time, without requiring `i < xs.size` to be proven at the call site. `xs` is lent and `T` has `Copy`, so it works on a `List`, a `Slice`, or a `str`.

The functions that search a list, compare its ends, and join two lists are in [List functions](list-functions.md).
