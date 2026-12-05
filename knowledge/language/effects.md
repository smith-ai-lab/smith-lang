---
type: specification
title: Effects
description: An effect as something a function does outside itself, how a signature lists the effects a function may perform, and what a caller must have.
status: partial
built:
  - "`Console`, `Alloc`, and `Diverge` in a signature, each listed once and required of every caller that needs it, and checked where a lambda is written"
  - "not an effect on a function type"
  - "a function with effects passed by its name, whose effects are required of the function its name is written in"
  - "an effect the program declares, in a signature, and required of every caller of its operations, as `Console` is"
  - "a warning at an effect a function lists and nothing in it needs, with the signature without it as the fix, not given for a function of an `impl`, one passed by its name as a value, or one whose body holds a `hole`"
  - "a group, `effects NAME = <e1, e2>`, which `pub` exports and `use` imports as any name, which may name other groups, which stands wherever effects are listed, and which is refused when it names itself; the warning at a group nothing in it uses; the fix that writes a group's name"
  - "evaluating an expression whose inputs are all known at compile time, whose only effect is `Alloc`, and whose result is immutable at compile time, placing its value in static read-only data and discharging `Alloc` at that site"
  - "a `pub` effect or effect group of an imported module written with its module qualifier, as in `<console.Console>`, `fn() -> T <console.Console>`, or `with console.Console(...)`, identical to importing the effect directly"
---

# Effects

An effect is something a function does outside itself, and a signature lists each one the function may do, after its return type in angle brackets.

```
use std.console (Console, print)

fn main() <Console> {
  print("hello")
}
```

`<Console>` says that `main` may use the console, and `print` does. This prints `hello`. An effect exported by an imported module may also be written with its module qualifier, as `<console.Console>`, as [Importing a module](qualified-names.md#an-effect-of-a-module) describes.

## A function with no effect

A function that lists no effects is pure. It does nothing outside itself, so it can be called anywhere.

```
fn first(a: i32, b: i32) -> i32 { a }
```

## Effects as permissions

A function without an effect cannot perform it, so an effect works as a permission. A pure function that prints is refused.

```
use std.console (Console, print)

fn greet(name: str) {
  print("hello")
}

fn main() <Console> {
  greet("Ana")
}
```

This gives "`print` needs the `Console` effect, which `greet` does not declare", with the fix "write `fn greet(name: str) <Console>`".

## Listing more than one

Effects are listed after the return type, separated by commas, in any order.

```
use std.console (Console, print)

fn shout(name: str) -> str <Console, Alloc> {
  print("hey")
  "hello {name}"
}
```

`<Alloc, Console>` means the same. An effect is named once in a list, so naming it again is refused.

```
use std.console (Console, print)

fn main() <Console, Console> {
  print("hi")
}
```

This gives "the `Console` effect is already listed", with the fix "write `<Console>`". The list is a set, so its order means nothing, and two signatures that differ only in the order of their effects have the same type. `<>` is refused, with the fix "write no effects, and leave out `<>`".

## What a caller needs

A caller must have every effect its callees use. `main` below calls `shout`, which needs `Console` and `Alloc`.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  print(shout("Ana"))
}
```

This prints `hey` and then `hello Ana`. A caller that lacks one of them is refused.

```
use std.console (Console, print)

fn main() <Console> {
  print(shout("Ana"))
}
```

This gives "`shout` needs the `Alloc` effect, which `main` does not declare", with the fix "write `fn main() <Console, Alloc>`".

A call states no effect. `shout("Ana")` is written as it would be for a pure function, because an effect is a parameter that the compiler passes for you, and it costs nothing at run time. So a signature says everything a function may do, while the code that calls it stays plain.

## Compile-time evaluation of `Alloc`

An expression whose inputs are all known at compile time, whose only effect is `Alloc`, and whose result has an immutable type is evaluated at compile time, placed in static read-only data, and discharges `Alloc` at that site.

```
fn greet(name: str) -> str <Alloc> {
  "Hello {name}"
}

fn banner() -> str {
  greet("Joe")
}
```

`banner` declares no effects and performs no heap allocation at run time: `"Hello Joe"` is baked into the program's static read-only data. The same holds for an `Alloc`-only helper that builds a lookup table and returns a `Slice[u8]`, or a string interpolation whose expressions are all known at compile time.

An expression qualifies when all three hold:

- Every input is known at compile time: literals, top-level values, immutable local bindings initialized from compile-time-known expressions, and pure or compile-time-evaluated expressions over them.
- Its only effect is `Alloc`. A function that also carries `Diverge`, `Console`, or any other effect is never evaluated at compile time and still requires its effects.
- Its result type is immutable: `str`, `Slice[T]`, numbers, `bool`, arrays, or non-recursive structs, enums, and tuples thereof. Mutable `List[T]` results are not evaluated at compile time.

Compile-time evaluation runs in functions that do not declare `Alloc`, under a fixed step and memory budget. If an expression exceeds the budget, the compiler refuses the call naming `Alloc` with the fix to declare `Alloc` so that it runs at run time.

## Who writes the list

The stored signature always states the effect list. The compiler proposes it while the function is being written, as the fix beside each refusal above does. A [lambda](lambdas.md) has no signature, and its effects are inferred.

## A lambda's effects

A lambda's effects are checked where it is written: whatever its body does must be allowed by the function it sits in, and the function receiving it says nothing about them. `do` below runs a lambda and states no effect.

```
use std.console (Console, print)

fn do[T](body: fn() -> T) -> T { body() }

fn main() <Console> {
  do { print("hi") }
}
```

This prints `hi`, because `main` allows `Console`. With `fn main() {` in its place the program is refused: "`print` needs the `Console` effect, which `main` does not declare".

A function that receives a lambda never lists the effects of the lambda, and no signature can say "whatever the lambda does". There are no effect variables. This is sound because the function that receives a lambda can call it and pass it on, and cannot store or return it, so the lambda runs only inside the call it is written at. A [lambda that is kept](lambdas.md#where-a-lambda-may-go) is a function stored in a value, and states its effects as the next section says.

A function with a name that is passed is checked the same way, since passing `hi` is passing `fn() { hi() }`.

```
use std.console (Console, print)

fn hi() <Console> { print("hi") }

fn main() <Console> {
  do(hi)
}
```

This prints `hi`. The effects of `hi` are required of `main`, where its name is written, and `do` states none. With `fn main() {` it is refused with "`hi` needs the `Console` effect, which `main` does not declare", at the name, with the fix "write `fn main() <Console>`". A name inside a lambda asks the function the lambda is written in, at any depth.

## A function stored in a value

A function stored in a value states its effects in its type, after the result as in a signature, and is pure when none are written.

```
struct Button {
  label: str
  on_press: fn() <Console>
}
```

`on_press` is a function that may use the console. A field of type `fn()` would be pure. What is stored has exactly the effects its type states: `Button(label: "ok", on_press: hi)` is accepted for `hi` above, and a function that prints is refused for a field of type `fn()`, because whoever calls the field later is checked against the type alone. Only a function that is passed has its effects checked where it is written.

## An effect that is listed and not needed

An effect in a signature is a permission, and every caller must carry it. So a function that lists an effect nothing in it needs is asking its callers for more than it uses, and `smith check` says so.

```
use std.console (Console, print)

fn main() <Console, Alloc> {
  print("hello")
}
```

`smith check` warns: "`main` lists the `Alloc` effect, and nothing in it needs it", with the fix "write `fn main() <Console>`". It is a warning, as an unused import is, so `smith build` and `smith run` still build the program, and `smith check` fails.

Three functions may list an effect they do not need, and are not warned of. A function of an `impl` has the signature its trait gives, and one implementation may need less than another. A function passed where a parameter's type allows an effect need not use it. And a function whose body holds a [`hole`](hole.md) is not finished. A `pub` function is warned of as any other: an effect is not listed to keep a place for later.

## Naming a set of effects

A program that lists the same effects in many signatures names them once, as a group, at the top level of a module.

```
use std.console (Console, print)

effects Server = <Console, Alloc>

fn handle(name: str) -> str <Server> {
  print("hey")
  "hello {name}"
}

fn main() <Server> {
  print(handle("Ana"))
}
```

This prints `hey` and then `hello Ana`. A group stands wherever an effect may be written: in a signature, in the type of a function, and in an operation of an effect. A list means the union of what it names, as a set, so `<Server, Console>` is `<Console, Alloc>`, and two signatures that differ only in whether they write a group or the effects it holds have the same type. A program written with groups builds the executable of the same program with the groups written out.

A group may name other groups. A group that overlaps another, or that holds an effect the list also names, is accepted, and the effect counts once. Naming the same effect or the same group twice in one list is refused, as above. A group that names itself, directly or through other groups, is refused at its declaration, with the chain: "the group `a` names itself: a -> b -> a".

`pub effects Server = <Console, Alloc>` exports the group, and `use net (Server)` imports it, by its name or as another with `as`, as any name.

`smith check` warns of a group in a signature only when nothing in the group is used: "`handle` lists `Server`, and nothing in it needs any of its effects". A group that is partly used is not warned of. Every fix for a missing effect in one function writes the whole list the function needs, once all of them are added. Where a fix writes effects, and a group in scope holds exactly the effects it would write beyond those the signature lists, the fix writes the group's name.

## The forms

| Written | Means |
| --- | --- |
| `fn f() { ... }` | `f` is pure |
| `fn f() <Console> { ... }` | `f` may use the console |
| `fn f() -> T <Console, Alloc> { ... }` | The effects follow the return type, in any order, each once |
| `fn f() <Server> { ... }` | `f` may use every effect the group `Server` names |
| `fn(A) -> B <Console>` | A stored function that may use the console |
| `fn(A) -> B` | A stored function that is pure |

Next: [Declaring an effect](effect-declarations.md)
