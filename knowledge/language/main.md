---
type: specification
title: main
description: The arguments main may take, and the Exit trait, which turns what main returns into the status a program ends with.
status: built
---

# `main`

`main` is where a program starts, as [A first program](first-program.md) shows. It may also take the arguments the program was started with, and its return type decides the status the program ends with.

## Arguments

`main` may take the words after the program's name, as a list.

```
use std.console (Console, print)

fn main(args: List[str]) <Console, Alloc> {
  print("started with {args.size} arguments")
}
```

Started with the words `one` and `two` after its name, this prints `started with 2 arguments`. The program's name is not one of them.

A `str` is always valid UTF-8, so a program that takes its words and is started with one that is not valid ends before `main` runs. It writes one line to standard error that says which word, counted from 1, is not valid, as in `argument 2 is not valid UTF-8`, and ends with status 1. No byte is replaced.

## The status

What `main` returns decides the status the program ends with. `main` may return any type that implements `Exit`, whose one function gives the status.

```
trait Exit[T] {
  fn exit(value: T) -> Byte <Console, Alloc>
}
```

- `()` gives 0, so a `main` that returns nothing ends with status 0.
- A `Result[T, E]` gives what its `T` gives when it is `.ok`. When it is `.err(e)`, it writes `e` to standard error, as [`Fmt`](interpolation.md#fmt) turns it into text, and gives 1.

```
use std.console (Console, print)

fn main() -> Result[(), str] <Console, Alloc> {
  print("started")
  .err("could not finish")
}
```

This prints `started` to standard output and `could not finish` to standard error, and the program ends with status 1. Because a failure that `main` returns ends the program, `main` can use [`try`](try.md).

- An `Option[T]` gives what its `T` gives when it is `.some`. When it is `.none`, it gives 1 and writes nothing to standard error.

```
use std.console (Console)

fn main() -> Option[()] <Console, Alloc> {
  .none
}
```

This writes nothing and ends with status 1, and lets `main` use `try` on an `Option` directly.

- A program that needs other statuses implements `Exit` for a type of its own.

```
use std.console (Console)

enum Outcome {
  done
  usage
}

impl Exit[Outcome] {
  fn exit(value: Outcome) -> Byte <Console, Alloc> {
    match value {
      .done { 0 }
      .usage { 2 }
    }
  }
}

fn main() -> Outcome <Console, Alloc> { .usage }
```

This program ends with status 2.

- Nothing else ends a program. No function stops it from inside a call, so the code after a call always runs.

## The forms

| `main` returns | Status |
| --- | --- |
| Nothing | 0 |
| `Result[T, E]` that is `.ok` | What `T` gives |
| `Result[T, E]` that is `.err(e)` | 1, after `e` is written to standard error |
| `Option[T]` that is `.some` | What `T` gives |
| `Option[T]` that is `.none` | 1 |
| A type with its own `Exit` | What its `exit` gives |

Next: [Text and bytes](text.md)
