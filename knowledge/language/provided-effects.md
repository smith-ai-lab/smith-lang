---
type: specification
title: The effects Smith provides
description: The seven effects the standard library declares, the five the compiler gives, and where an effect that nothing handles ends.
status: partial
built:
  - "`Entropy` in a signature, required by `fill`, which the system answers on every target, and a handler answers on any"
  - "`Fs` in a signature, required by the operations of `std.fs`, which the system answers on Linux, on x86-64 and arm64, and a handler answers on any target, though a program that carries `Fs` is refused for macOS, Windows, and WebAssembly with one message that names the target"
  - "`Net` and `Time` in a signature, required by the operations of `std.net` and `std.time`, which the system answers on Linux and macOS, on x86-64 and arm64, with a call that waits blocking, which a handler answers on any target with no system call, though a handler of `Net` cannot give a `Listener`, a `Connection`, or a `Socket`, and which a program that carries them is refused for Windows and WebAssembly with one message that names the target"
  - "`Tasks` in a signature, required by `spawn` and `join` of `std.task`, which `with tasks()` handles and which the system answers for a program that reaches `main` with no group, by running the child to its end"
  - "`Console`, `Alloc`, and `Diverge` in a signature, `Console` required by `print`, `Alloc` by a string that holds an expression, and `Diverge` by an open-ended `loop` with no `decreases`"
  - "an operation that the target answers, `print` of `Console` and `fill` of `Entropy`, is called as any operation of an effect is, and is answered by a handler where one is in force and by the target where none is"
---

# The effects Smith provides

Smith provides twelve effects, which a signature lists by name like any other. Seven are declared by the standard library, and a program can handle them. Five are given by the compiler.

```
use std.console (Console, print)

fn main() <Console> {
  print("hello")
}
```

## Declared by the standard library

The standard library declares seven effects. Each has operations, and a program can handle it. Each is imported by name, as any effect is: none is in [the prelude](prelude.md).

| Effect | Allows |
| --- | --- |
| [`Console`](../library/console.md) | Standard input, output, and error |
| [`Fs`](../library/fs.md) | Files |
| `Net` | The network |
| [`Time`](../library/time.md) | The clock, and waiting for a time |
| [`Entropy`](../library/entropy.md) | Bytes nobody can predict |
| `Ui` | Windows and events |
| [`Tasks`](../library/task.md) | Starting a task, and waiting for it, which a [task group](tasks.md) and the schedulers of the library answer |

`Console` is needed by `print`, and a program imports both with `use std.console (Console, print)`. A function that calls it lists `Console`, as `main` does above.

## Built in

Five more are built in, because the compiler itself gives them their meaning. They have no operations to replace.

| Effect | Allows | Ends at |
| --- | --- | --- |
| `Alloc` | Memory whose size is known only at run time | An [arena](arenas.md) |
| `Gpu` | Opening a [device](devices.md) to run on a GPU | Nothing |
| `Diverge` | Not terminating | Nothing |
| `Foreign` | Calling a [foreign function](foreign.md) | Nothing |
| `Exec` | Running another program | Nothing |

A string that holds an expression needs `Alloc`, so the function that writes it lists it.

```
fn greet(name: str) -> str <Alloc> { "hello {name}" }
```

An open-ended `loop` with no `decreases` may not end, so the function that has it lists `Diverge`, and so does every caller.

```
fn spin() <Diverge> {
  loop { }
}

fn main() { spin() }
```

This gives "`spin` needs the `Diverge` effect, which `main` does not declare", with the fix "write `fn main() <Diverge>`". With `loop decreases n`, as [the open-ended `loop`](open-loop.md#a-loop-that-is-proven-to-end) describes, the loop is proven to end and the function lists nothing.

## What a signature says about time

A function that lists no effect ends, asks the system for no memory, and waits for nothing, because not ending is `Diverge`, memory of a size known only at run time is `Alloc`, and every wait for the world outside, a file, the network, a lock, or a time, is an effect of the library. So the signature alone says that a function is fit to be called where time is short, as the function that fills the next buffer of sound is.

```
fn fill(out: take Buffer, state: take Synth) -> (Buffer, Synth)
```

`fill` cannot loop without end, cannot ask for memory, and cannot wait for a file, the network, a lock, or a time, and neither can anything it calls, since a caller lists the effects of what it calls. Nothing is written to say so, and nothing is checked beyond what is checked of every function.

This says that the time is bounded and not what the bound is. A bound in steps, stated in a contract and proven, is not in the language, and a bound in seconds depends on the processor and is outside it.

## Where an effect ends

An effect that nothing handles is carried by every caller up to [`main`](first-program.md), where a program starts. The effects `main` lists are provided by the operating system.

```
use std.console (Console, print)

fn greet(name: str) <Console, Alloc> {
  print("hello {name}")
}

fn main() <Console, Alloc> {
  greet("Ana")
}
```

`greet` carries `Console` and `Alloc` for what it does, and `main` lists them because no handler sits between them. A handler between them takes the effect off the signature of what lies under it, as [Handlers](handlers.md) shows.

Next: [Strings that hold expressions](interpolation.md)
