---
type: specification
title: The alloc effect and arenas
description: Data whose size is known only at run time, such as a growing list or a map, allocates through the alloc effect, and with arena() gives the rest of a block a fresh arena that is freed whole when the block ends.
status: partial
built:
  - "the `Alloc` effect, carried by every function that builds a text at run time"
  - "a function's temporaries released when it returns, and its result built in its caller's memory and never copied"
  - "`with arena()`, imported from `std.alloc`, which handles `Alloc` for the rest of its block: a function whose every allocation is under it carries no `Alloc`, and neither does its caller; what the block allocates and does not hand out is released when it ends, in no instruction that depends on how much that was; a value that is the value of the block, or is assigned to a `mut` outside it, is built in the memory outside, and a `return` in the block ends the block"
  - "a loop's iteration-local temporaries released at the end of every round and when the loop exits, and overwritten loop-carried `mut` storage (strings, lists, and large arrays) reclaimed across iterations without manual `with arena()`"
  - "a compile-time warning in `smith check` on an unbounded `loop` whose per-iteration arena allocations cannot be reclaimed, pointing at the `loop` header and naming the escaping binding or call"
---

# The alloc effect and arenas

Data whose size is known only at run time, such as a growing list or a map, allocates through the `Alloc` effect, and an arena is the memory it allocates from.

```
use std.console (Console, print)

fn greet(name: str) -> str <Alloc> { "hello {name}" }

fn main() <Console, Alloc> {
  print(greet("world"))
}
```

This prints `hello world`. `greet` builds a text whose length depends on `name`, so it carries `Alloc`, and `main` lists it because it calls `greet`.

## What carries alloc

A function that builds a text with an expression in it, or grows a `List`, carries `Alloc`.

```
use std.console (Console, print)
use std.int (wrapping_mul)
use std.list (push)

fn squares(n: u64) -> List[u64] <Alloc> {
  mut acc: List[u64] = []
  loop i in 0..n { push(mut acc, wrapping_mul(i, i)) }
  acc
}

fn main() <Console, Alloc> {
  print("{squares(5).size}")
}
```

This prints `5`. Leaving `Alloc` out of `squares` is refused: "`push` needs the `Alloc` effect, which `squares` does not declare", with the fix "write `fn squares(n: u64) -> List[u64] <Alloc>`". A caller that lacks it is refused in the same way, at the call: for `fn count() -> u64 { squares(5).size }` it is "`squares` needs the `Alloc` effect, which `count` does not declare", with the fix "write `fn count() -> u64 <Alloc>`".

## What a function leaves behind

A function's temporaries are released when it returns, and its result is built directly in its caller's memory, so nothing is copied on return.

```
use std.int (wrapping_add)

fn sum_of_squares(n: u64) -> u64 <Alloc> {
  xs = squares(n)
  mut total = 0
  loop i in 0..xs.size { total = wrapping_add(total, xs[i]) }
  total
}
```

`xs` is a temporary of `sum_of_squares`, and is gone when it returns the `u64`. The list `squares` returns is built where `sum_of_squares` keeps `xs`.

A `mut` that is replaced is updated in place when its old value is provably unused, as `acc` is in `squares`: each `push` adds to the buffer it already has.

## What a loop leaves behind

Temporaries built in a round of a `loop` that do not escape the round — not kept in a loop-carried `mut`, stored into an outer collection, or returned — are released at the end of every round and when the loop exits, without writing `with arena()`.

When a loop-carried `mut` holding a `List`, a `str`, or a large array is overwritten on later rounds, its dead previous storage is reclaimed or reused across iterations so long-running loops stay in bounded memory, while any value that stays live across conditional branches, is pushed into an outer `List`, or escapes after `break` remains intact.

When an unbounded `loop` allocates on the arena in a way that cannot be reclaimed per iteration — such as chaining allocations across iterations, carrying a shift chain deeper than two iterations, or letting a per-iteration allocation escape through a call or outer binding — `smith check` warns at the `loop` header and names the escaping binding or call. Wrapping per-iteration work in `with arena()`, avoiding aliasing per-iteration allocations with outer bindings, or keeping at most two iterations of history resolves the warning. Bounded loops (`loop i in a..b`, `loop x in xs`, `loop decreases e`) and loops that accumulate into an outer `List` do not warn.

## with arena

`with arena()` handles `Alloc` for the rest of a block with a fresh arena, which is freed whole when the block ends.

```
use std.alloc (arena)

fn handle(req: Request) -> Response {
  with arena()
  respond(req, sum_of_squares(req.n))
}
```

`arena` is a function of [`std.alloc`](../library/alloc.md) that handles `Alloc`. `handle` carries no `Alloc`, though `sum_of_squares` does, as the arena handles it, and without the `with` line `handle` is refused: "`sum_of_squares` needs the `Alloc` effect, which `handle` does not declare". Everything `respond` and the functions below it allocate is freed when `handle` returns, and the `Response` is built in the caller's memory.

## Whose memory a value is in

- **Every dynamic value owns its storage.** There are no references, so no pointer can cross from one arena into another.
- **Every value's arena is known at compile time.** Nothing stores an arena pointer.

In `handle`, the list `sum_of_squares` builds belongs to the arena of the `with`, and the `Response`, which `handle` returns, is in the caller's.

## The forms

| Written | Is |
| --- | --- |
| `fn f() <Alloc>` | `f` allocates, and its caller must have `Alloc` or handle it |
| `use std.alloc (arena)` | Brings in `arena`, which `with` needs |
| `with arena()` | The rest of the block allocates in a fresh arena, freed when the block ends |

Next: [Recursion](recursion.md)
