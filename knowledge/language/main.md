---
type: specification
title: main
description: The arguments and settings struct main may take, and the Exit trait, which turns what main returns into the status a program ends with.
status: partial
built:
  - "`main()` and `main(args: List[str])`, ending with status 1 and a message on standard error if an argument is not valid UTF-8"
  - "the `Exit` trait and its implementations for `()`, `Result[T, E]`, `Option[T]`, and user-defined types"
---

# `main`

`main` is where a program starts, as [A first program](first-program.md) shows. It may also take the arguments the program was started with, or a struct of its settings and secrets, and its return type decides the status the program ends with.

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

## Settings and secrets

A program that needs settings or secrets from its host declares a struct for them, and `main` (or a host's entry function, such as a Worker's handler) takes a value of that struct as its parameter. The host fills the struct before the program starts, and nothing is looked up by a string while the program runs.

```
use std.console (Console, print)
use std.secret (Secret)

struct Settings {
  plaid_client_id: str
  plaid_secret: Secret[str]
}

fn main(settings: Settings) <Console, Alloc> {
  print("client: {settings.plaid_client_id}")
}
```

Each field comes from a name made by turning the field's name into uppercase ASCII (`snake_case` becomes `SCREAMING_SNAKE_CASE`, so `plaid_client_id` is read from `PLAID_CLIENT_ID` and `plaid_secret` is read from `PLAID_SECRET`):

- On a native target, each name is read from the process's environment.
- On Cloudflare, each name is read from the Worker's variables and secrets by the same names, as [Cloudflare](../library/cloudflare.md#settings-and-secrets) says.

The struct is read with [`Deserialize`](../library/deserialize.md), so a field may be any type that implements `Deserialize`, including numbers, booleans, `Option` for an optional setting, and fields with [defaults](structs.md). A field of type [`Secret[T]`](../library/secret.md) is made a `Secret` as it is read and is never held as plain text.

If any field is missing (and is neither an `Option` nor given a default) or does not read as its type, the program does not start. It writes one error to standard error and ends with status 1. For every field that is missing or invalid, the error names the field and its environment variable name, and never shows any value it was given.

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

| `main` takes | Given |
| --- | --- |
| Nothing | No arguments |
| `args: List[str]` | The words after the program's name |
| `settings: Settings` | A struct filled from the host's environment or Worker variables and secrets via `Deserialize` |

| `main` returns | Status |
| --- | --- |
| Nothing | 0 |
| `Result[T, E]` that is `.ok` | What `T` gives |
| `Result[T, E]` that is `.err(e)` | 1, after `e` is written to standard error |
| `Option[T]` that is `.some` | What `T` gives |
| `Option[T]` that is `.none` | 1 |
| A type with its own `Exit` | What its `exit` gives |

Next: [Text and bytes](text.md)
