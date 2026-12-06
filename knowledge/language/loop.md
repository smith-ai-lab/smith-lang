---
type: specification
title: loop
description: loop runs a block once for each number in a range, in order, and break ends it early.
status: partial
built:
  - "`loop i in a..b` over whole numbers of one type, whose counter `arith` knows is in range of a `mut` list's `size` as of any other, which runs in order, ended by `break`"
  - "`loop v in xs` over a `List` of any type, which gives `v` each element from the first to the last, once each, over the list the loop began with, which a `mut` list assigned in the block does not change, and ended by `break` or left by `return`; the scalar form of its round is one comparison and one load, with no call and no check of the index"
  - "`loop x in take xs` over a `List` the function owns, which gives `xs` away and gives each round ownership of its element, once each in order; `break` and `return` drop the remaining elements and are refused when the element type has no `Discard`; the scalar form of a round is one comparison and one load, with no call, no copy of the element, and no check of the index"
  - "`loop v in x` over a `str`, which gives `v` each byte of it, and over a type of a program's own that implements [`Iterate`](iterate.md)"
  - "`loop i in a..b` written only where `arith` proves `a <= b`, as [Ranges and slices](ranges.md#a-range-is-ordered) says, so `0..n` needs nothing written and `loop i in 5..2` is refused"
  - "not a `loop` over an array or `reversed`, or a counter whose type is a range"
  - "an end beside a `Nat`, two ends of different ranges from 0, or a number written out that the range of the other end does not hold, each taken as a `Nat` where it is shown not to be below 0, with a `Nat` counter, as [Ranges and slices](ranges.md#a-slice-must-be-proven-inside) says of an end"
  - "an `invariant` after the head of a `loop` over a range, a `List`, or a `str`, which `arith` proves holds before the first pass, with the counter as the first end, and holds at the end of each pass, with the counter one more, from its holding at the start of the pass, and which it uses in the block and, where no `break` ends the loop, after it, with the counter as the greater of the two ends"
  - "not an `invariant` that is not a comparison of whole numbers or a [`boundary`](text.md#a-piece-of-a-text), joined with `and`, `or`, and `not`, which is refused as one `arith` cannot prove"
  - "a `mut` that a loop gives a value that does not depend on it, given the range that holds every value it is given, one that adds to itself or takes from itself given the range its templates over the count of passes bound, and one that gives itself a value in any other way refused when it starts as a number written out, with the range to state"
  - "an unparenthesized `|>` pipeline in the head of a `loop`, such as `loop ch in s |> iter.skip(r) |> iter.step(k) { ... }` or `loop v in xs |> iter.filter { x -> x > 0 } { ... }`, with the loop's `{ ... }` body not taken as a trailing lambda"
---

# `loop`

A `loop` runs a block once for each number in a range, in order, one step at a time.

```
use std.int (wrapping_add)

fn sum_below(n: Nat) -> Nat {
  mut total: Nat = 0
  loop i in 0..n {
    step: Nat = i
    total = wrapping_add(total, step)
  }
  total
}
```

`sum_below(10)` is `45`. The block runs with `i` as `0`, then `1`, and so on up to `9`, and `total` is what it is after the last round. The keyword states whether order matters: a [`for`](for.md) has no order, and a `loop` runs in order. There is no `while`: a loop that goes on while something holds is an [open-ended loop](open-loop.md).

## Which numbers

The head of a loop is a range `a..b`, as [Ranges and slices](ranges.md) says, and it is not a `Range` value. It runs from `a` up to `b` and excludes `b`, so the block of `loop i in 0..3` runs with `0`, `1`, and `2`. A range whose ends are equal has no numbers, and runs the block no times. The first end is proven not to be above the second, as [Ranges and slices](ranges.md#a-range-is-ordered) says: `0..n` needs nothing written, and `loop i in a..b` needs `a <= b` from an `if` or a `requires`.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  loop i in 2..2 { print("{i}") }
  print("done")
}
```

This prints only `done`. The counter is a name for the number of this round and not a `mut`, so the block cannot assign it. `loop i in 0..3 { i = 5 }` is refused: "`i` is not a `mut`, so it cannot be assigned to", with the fix "declare it with `mut`: write `mut i` where it is defined". When the block does not use the counter or element, writing `_` in its place defines no name, as in [`_ = e`](bindings.md#a-value-that-nothing-uses), so nested and sequential loops may each write `_`. A `loop` gives nothing, so a function whose block ends in one gives nothing. `fn count() -> u64 { loop i in 0..3 { } }` is refused: "this gives nothing, where a `u64` is needed".

## The type of the counter

The counter is a range: from the least value the first end can have to the greatest value the second end can have, which it stays below. With `n: 0..11`, the counter of `loop i in 0..n` is a `0..10`, as `n` is at most 10 and the counter is below it.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  loop j in 0..3 {
    x: Byte = 250
    print("{x + j}")
  }
}
```

This prints `250`, `251`, and `252`. Here `j` is a `0..3`, so `x + j` is a `0..258`, as [Integer arithmetic](arithmetic.md) says. The two ends may be of any ranges, and an end that is a literal is the range that holds it alone, so `loop i in 0..300` counts `i` to `299`, a number a `u8` does not hold.

### A `mut` the loop changes

A `mut` with no stated type has the range that holds every value it is given, as [`mut`](mut.md#the-range-of-a-mut) says, so a loop that gives it `i` makes it the range of `i`.

```
fn last_index(n: 0..11) -> 0..11 {
  mut last = 0
  loop i in 0..n { last = i }
  last
}
```

`last_index(4)` is `3`. `last` holds the `0` and each `i`, a `0..11`, so it is that. A `mut` can state a narrower range, and then each assignment in the loop is proven to stay in it.

```
fn last_index(n: 0..11) -> 0..10 {
  mut last: 0..10 = 0
  loop i in 0..n { last = i }
  last
}
```

`last_index(4)` is `3`. A `mut` that starts as a number written out and that the loop gives itself plus a value, as `acc = acc + x`, has its range from the number of passes, as [Inference](inference.md#a-name-a-loop-changes-by-itself) says, so a sum of the bytes of an array or a count over a list is a range with nothing written. A change that no template covers states its range.

## An invariant

A loop may state a fact that holds at the start of every pass, an `invariant`. It is for what [the templates](inference.md#a-name-a-loop-changes-by-itself) do not find: how one name stands to another, or to the counter.

```
fn total(xs: [8]0..4) -> 0..25 {
  mut acc: 0..25 = 0
  loop i in 0..8 invariant acc <= 3 * i {
    acc = acc + xs[i]
  }
  acc
}
```

`total([3, 3, 3, 3, 3, 3, 3, 3])` is `24`. Each element is at most `3`, so a pass adds at most `3` to `acc`. [`arith`](arith.md) proves two things of the invariant, and searches for nothing: that it holds before the first pass, where `i` is `0` and `acc` is `0`, and that it holds at the end of a pass if it holds at the start of it, where the next pass has `i` one more. It then knows `acc <= 3 * i` in the block, so `acc + xs[i]` is at most `3 * 7 + 3` and fits a `0..25`, which it does not know without the invariant, as `acc` may be anything the type holds when a pass begins. A `mut` that the loop assigns is in the invariant what it holds at the start of the pass, and the counter is the counter of that pass.

An invariant is never computed when the program runs, so it adds nothing to the executable, as a [`decreases`](open-loop.md#a-loop-that-is-proven-to-end) does not. A loop may have more than one `invariant`, each on its line, and the `{` that opens the block may follow them on a line of its own.

```
fn gap() -> Nat {
  mut a: 0..11 = 0
  mut b: 0..11 = 0
  loop i in 0..10
    invariant a == i
    invariant b == a
  {
    a = a + 1
    b = b + 1
  }
  a - b
}
```

`gap()` is `0`. An invariant is also what is known after the loop, where nothing ends it with a `break`: the last pass left it holding with `i` as the end of the range, or as the first end where the loop ran no pass. So `b <= a` is known, and `a - b` fits a `Nat`. A `break` may end the loop in the middle of a pass, where the invariant need not hold, so after such a loop nothing of it is known.

An invariant that is false when the loop starts is refused at the invariant: "cannot prove that the invariant `acc <= 3 * i` holds before the first pass, where `i` is `0`". One that a pass breaks is refused where the pass ends, at the `}`: "cannot prove that the invariant `acc <= 3 * i` holds after a pass, where `i` is one more". With `0..5` in place of the `0..4` of `total`, a pass adds up to `4`, and it is refused so. An invariant that is not a comparison of whole numbers, joined with `and`, `or`, and `not`, is refused the same way, as nothing is proven of it.

A `loop` over a list or a `str` takes an `invariant` too, with no counter: it names only what is outside the loop, and holds before the first pass, at the end of each pass, and after the loop. [Inference](inference.md#when-to-write-an-invariant) says when to write one.

## Ending early with `break`

`break` ends the loop at once, and the code after the loop goes on. [`return`](return.md) ends the loop and the function with it.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  loop i in 0..10 {
    if i == 3 { break }
    print("{i}")
  }
}
```

This prints `0`, `1`, and `2`. When `i` is `3` the loop ends, and the rounds for `4` to `9` never run.

`break` ends the nearest loop around it and no other. In this one it ends the inner loop each time, so the outer loop still runs three rounds.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  loop i in 0..3 {
    loop j in 0..3 {
      if j == 1 { break }
      print("{i} {j}")
    }
  }
}
```

This prints `0 0`, `1 0`, and `2 0`.

A `break` that is in no loop has nothing to end: "`break` is outside a `loop`, so there is nothing for it to end". A `break` inside a [lambda](lambdas.md) does not reach a loop outside the lambda, and it is refused.

```
use std.console (Console)

fn twice(body: fn()) { body() }

fn main() <Console, Alloc> {
  loop i in 0..3 {
    twice { break }
  }
}
```

This is refused: "`break` is inside a lambda, which cannot end a `loop` outside it".

## The ends are worked out once

The two ends of a range are worked out when the loop starts. Assigning a `mut` that an end was read from changes nothing about how many rounds there are.

```
use std.console (Console, print)
use std.int (wrapping_add)

fn main() <Console, Alloc> {
  mut n: u64 = 3
  loop i in 0..n {
    n = wrapping_add(n, 1)
    print("{i}")
  }
  print("n is {n}")
}
```

This prints `0`, `1`, and `2`, and then `n is 6`: the loop ran three rounds, though `n` grew in each.

## What the compiler knows inside a loop

Inside the block, [`arith`](arith.md) knows that the counter is at least the first end and below the second, as they were when the loop started. So an operation on the counter that fits only because of that compiles.

```
fn next(n: Byte) -> Byte {
  mut last: Byte = 0
  loop i in 0..n { last = i + 1 }
  last
}
```

`next(4)` is `4`. The counter is below `n`, which is at most `255`, so `i` is a `0..255`, `i + 1` is at most `255`, and a `u8` holds it. With `i + 2` it is refused, as `i` may be `254` and `254 + 2` is above `255`, with the fix to check the operands first.

This is what makes `xs[i]` compile in `loop i in 0..xs.size`, as [Indexing](indexing.md#from-a-loop) shows. The ends are worked out once, so `arith` ties them to nothing that a `mut` the loop assigns holds in a later round, or after an assignment in this one. So the `ys[i]` below is refused, since `ys` is assigned before it.

```
fn last_of(xs: List[u32]) -> u32 {
  mut ys = xs
  mut t: u32 = 0
  loop i in 0..ys.size {
    ys = []
    t = ys[i]
  }
  t
}
```

This is refused: "cannot prove that `i < ys.size`, which indexing `ys` needs", with the fix "put `i` in the range of a `loop` over `0..ys.size`, check `i < ys.size` with an `if`, or state it in a `requires`". It is refused the same way when `ys = []` comes after the line `t = ys[i]`, because the next round reads a `ys` that `arith` knows nothing of.

## A loop over an array

A `loop` runs over an array as well as over a range. It runs once for each element in order, and the name is the element.

```
fn largest(a: [3]u32) -> u32 {
  mut best: u32 = 0
  loop v in a { if v > best { best = v } }
  best
}
```

`largest([4, 9, 6])` is `9`. `break` ends a loop over an array as it ends one over a range.

```
use std.int (wrapping_add)

fn before_zero(a: [4]Byte) -> u64 {
  mut n: u64 = 0
  loop v in a {
    if v == 0 { break }
    n = wrapping_add(n, 1)
  }
  n
}
```

`before_zero([5, 7, 0, 3])` is `2`.

## Using up a list with `take`

`loop v in xs` lends each element, so a block cannot take an element whose type has no [`Copy`](ownership.md). `loop x in take xs` takes the list and gives each round ownership of its element, once each, from the first to the last.

```
use std.int (wrapping_add)

struct Ticket {
  id: Nat
}

without Copy for Ticket
without Discard for Ticket

fn redeem(t: take Ticket) -> Nat

fn redeem_all(ts: take List[Ticket]) -> Nat {
  mut total: Nat = 0
  loop t in take ts {
    total = wrapping_add(total, redeem(take t))
  }
  total
}
```

`ts` is given away by the loop, so using `ts` after it is refused as any use after a give-away is. `take` needs a `List` the function owns: over a lent list, a field of a lent value, or a `Slice`, it is refused.

In each round `t` is owned by the block, as a parameter marked [`take`](take.md) is. Where its type has no [`Discard`](resources.md), every path through the round must take it, and leaving the loop early with `break` or `return` is refused because the elements not yet given would be dropped.

```
fn stop_early(ts: take List[Ticket]) {
  loop t in take ts {
    _ = redeem(take t)
    break
  }
}
```

This is refused at `break`: "the elements of `ts` after this one would be dropped, and a `Ticket` cannot be dropped, as it has no `Discard`". Where the element type has `Discard`, `break` and `return` drop the remaining elements once each.

## Going backward

A range goes up, and `loop i in 5..0` is refused: "cannot prove that `5 <= 0`, which the range `5..0` needs". Going backward is written with a reversed range.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  loop i in reversed(0..3) { print("{i}") }
}
```

This prints `2`, `1`, and `0`.

## The forms

| Written | Is |
| --- | --- |
| `loop i in a..b { e }` | The block with `i` as each number from `a` up to but not including `b`, in order |
| `loop i in a..b` with `a == b` | No rounds |
| `loop i in a..b` where `a <= b` is not proven | Refused |
| `loop i in reversed(a..b) { e }` | The same numbers, from the last to the first |
| `loop v in x { e }` | The block with `v` as each element of the array `x`, in order |
| `loop x in take xs { e }` | Takes the list `xs` and runs the block with `x` owning each element, in order |
| `loop i in a..b invariant e { e2 }` | The same, with `e` proven before the first pass and at the end of each pass, and known in the block and after the loop |
| `break` | Ends the nearest `loop` |

Next: [The open-ended loop](open-loop.md)
