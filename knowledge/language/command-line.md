---
type: specification
title: The command line
description: The smith commands, how build, run, and check take a file and a target, and what each prints when it fails.
status: partial
built:
  - "`smith build`, `smith run`, and `smith check` on `main.smith` or a named file"
  - "`smith test`, `smith test <file>`, `smith test --name <text>`, and `smith test --seed <n>`, as [Running tests](running-tests.md) says"
  - "`smith build --target wasm`, which writes a module and the file of JavaScript that loads it"
  - "`smith build --map`, which writes `<name>.map` beside the executable with a `fn` line for each function of its code, and after it an `at` line for each run of its instructions that was built from one place in the source"
  - "`smith check` warning of an effect a function lists and nothing in it needs"
  - "`smith --timings` before `build`, `run`, `check`, `test`, and a task, a flag of `smith` written after the command refused with the place it goes, and `--target` before the command refused with the commands it belongs to"
  - "`smith --watch` before `build`, `run`, `check`, and a task, on Linux and macOS, which builds again each time a file the build read changes, prints the errors of a build that fails and goes on with the run before, lets a run end before the next starts, and ends the run when it is interrupted; a flag of `smith` given twice is refused"
  - "not `--watch` on Windows"
  - "`smith fmt [--check] [<path>...]` to format `.smith` files in place or check canonical formatting for CI"
---

# The command line

`smith` takes a command, and the command takes a file, or the entry of the project when none is named. `smith run` builds a program and runs it.

```
use std.console (Console, print)

fn main() <Console> {
  print("hello world")
}
```

With this in `hello.smith`, `smith run hello.smith` prints `hello world`.

## Build

`smith build` compiles a program and writes its executable to the folder the command ran in, and replaces a file already there. It prints nothing when it succeeds.

```
smith build hello.smith
```

This writes `hello` beside the command, as [Projects](projects.md) names it. `smith build` with no file compiles `main.smith`. It writes no executable when the program has an error.

```
use std.console (Console, print)

fn main() <Console> {
  print(1 +)
}
```

Built from `broken.smith`, this prints "broken.smith:2:12: expected an expression, found `)`", the line with a caret under the `)`, and exits with a failure status.

## Run

`smith run` builds the program as `smith build` does, then runs it. A word after the file is passed to the program, as [main](main.md) describes.

```
smith run hello.smith
```

## Check

`smith check` checks a program and writes no code. It reports the errors, and when there are none it reports warnings, such as dead code, unused variables, unused imports, and [an effect a function lists and does not need](effects.md#an-effect-that-is-listed-and-not-needed), and it fails if there are any.

```
use std.console (Console, print)

fn unused(x: i32) -> i32 { 1 }

fn main() <Console> {
  y = 3
  print("hi")
}
```

`smith check` on this prints two warnings and fails.

```
w.smith:1:4: the function `unused` is dead code: `main` does not reach it
  1 | fn unused(x: i32) -> i32 { 1 }
    |    ^
  fix: delete it, or use it from code that `main` reaches
w.smith:4:3: `y` is defined in `main` and never read
  4 |   y = 3
    |   ^
  fix: delete the binding, or read `y`
```

`smith build` and `smith run` fail only on errors, so both build this program. What each command compiles, and what the reporting commands print, is described in [Structure](../compiler/structure.md).

## Where a flag goes

A flag belongs to the word before it. The flags of `smith` itself, `--timings` and `--watch`, come right after `smith`. A command's flags come after the command, and every word after the file is the program's, as [Run](#run) says.

```
smith --watch run --target linux_x64 hello.smith one two
```

Here `--watch` is `smith`'s, `--target` is `run`'s, and `one` and `two` are the program's. A flag written anywhere else is refused, with the place it goes: `smith build --timings hello.smith` prints "`--timings` is a flag of `smith`, written before the command: smith --timings build".

## The target

`--target` chooses what to build for, as in `smith build --target macos_arm64 hello.smith`. Its values are the [target names](../compiler/backends.md). Without it, the target is the machine the compiler is running on, and it is an error if that machine is not a target: "this machine, ..., is not a target; choose one with --target".

A name that is not a target is refused with the names that are.

```
smith build --target nope hello.smith
```

This prints "unknown target `nope`; the targets are linux_x64, macos_arm64, linux_arm64, macos_x64, windows_x64, windows_arm64, wasm".

`smith build --target wasm hello.smith` writes two files, `hello.wasm`, a WebAssembly module, and `hello.js`, which loads it under `node` and supplies what the module imports, so that `node hello.js` prints what `smith run hello.smith` prints and ends with the same status. [The host of a WebAssembly module](../compiler/backends.md#the-host-of-a-webassembly-module) says more.

`smith run` runs only what the machine it is on can run, so it rejects any other target, `wasm` among them.

```
smith run --target macos_arm64 hello.smith
```

On a machine that is not a `macos_arm64` machine this prints "smith run runs only programs for this machine, and macos_arm64 is not its target".

`smith check` and `smith test` take no `--target`. A program is checked the same for every target, as no type and no rule depends on the machine, so one `smith check` answers for all of them. And a test is run, which only the machine it is on can do, so a test of another target is `smith test` on that machine.

```
smith check --target macos_arm64 hello.smith
```

This prints "unknown flag `--target`" and then how the commands are used.

## Timings

`--timings` prints how long each stage of the build took, for every command that builds: `build`, `run`, `check`, and a [task](project-tasks.md).

```
smith --timings build hello.smith
```

This prints a line for each stage, `lex`, `parse`, `check`, `inline`, `trim`, `thread`, `fold`, `common`, `remove`, `emit`, and `write`, with its time, and a `total`.

## Watching

`--watch` runs the command again each time a file it read changes.

```
smith --watch run hello.smith
```

- **The files watched are those the build read:** the file named, each file a `use` reached from it, and `project.smith` for a task. Saving any other file changes nothing.
- **The program is built before the run is replaced.** While it builds, the run before goes on. A build that fails is printed as the command prints it, and the run before goes on until a build succeeds.
- **A run still going when a file changes is let end,** then run again, except a task that never ends, which [Watching a task](project-tasks.md#watching-a-task) describes.
- **`smith --watch` ends when it is interrupted,** and ends the run with it.

`smith --watch check` checks again on every save, and `smith --watch build` writes the executable again.

## The map

`--map` on `smith build` also writes a map: a text file that says which function, and which line of the source, each part of the executable was built from. A tool that measures a program, such as a profiler, reports addresses, and the map turns them into names.

```
smith build --map hello.smith
```

This writes `hello` and, beside it, `hello.map`. The executable is the same with the flag and without it, to the byte, so what is measured is the program that ships.

Each line of the map is words with one space between, and the last word is a name. A `fn` line gives a function's address, the size of its code in bytes, the size of its frame in bytes, and its name. An `at` line gives the address and the size of a run of instructions, the place in the source they were built from, and the function that place is written in. A run that no line of the source wrote, as a function's own entry or a piece of the runtime built in place, has a `-` where the place is, and the name of the piece or of the function.

```
fn 0x401000 52 0 <start>
fn 0x401034 96 32 hello.main
at 0x401034 18 hello.smith:3:1 hello.main
at 0x401046 60 hello.smith:4:3 hello.main
at 0x401082 18 hello.smith:5:1 hello.main
fn 0x401094 210 48 std.console.print
```

- **The lines are in the order of the addresses,** and the `fn` lines cover all the code of the executable with no gap and no overlap. The `at` lines after a `fn` line cover that function the same way.
- **A name is the module and the name as written.** A function made for a type has the type after it, as in `std.list.push[Nat]`. Code that no function of a program was written for has a name in angle brackets, such as `<start>`, and no `at` lines.
- **A call built in place keeps its own name.** Where the compiler builds the code of a call in the place of the call, the `at` lines for it name the function it was written in, which is then not the function of the `fn` line above, and the arguments are passed at the place of the call. So a cost can be counted for the function that holds the code or for the function that wrote it. A run never holds code of another place.
- **An address is the one the executable asks to be loaded at.** For `--target wasm` it is the place of the byte in `hello.wasm`.

`smith run` and `smith check` take no `--map`, as neither keeps an executable.

## Format

`smith fmt` formats `.smith` files in place using Smith's canonical formatting rules: 2-space indentation, canonical spacing around operators and delimiters, `\n` line endings, no trailing whitespace, and a single trailing newline, while preserving all comments and literals. Given a directory or no path, it formats every `.smith` file recursively and skips hidden directories, `target`, and `node_modules`. A file with a lex or parse error is reported and left untouched.

`smith fmt --check` checks the same files without modifying them, exiting 0 when every file is already formatted and non-zero while listing any unformatted paths otherwise.

## The other commands

The other commands each have a page of their own, or a section of one.

```
smith new serving            create a project
smith check                  check everything and report warnings, no code generated
smith build                  compile main.smith, or the file named
smith run                    build it and run it
smith test                   run the tests
smith fmt                    format every file
smith vendor add <url>       fetch, hash, and add an entry
smith vendor update <path>   re-fetch one folder and update its hash
smith hole                   what a hole needs
smith find                   definitions matching a signature
smith deps                   what a definition uses, and what uses it
smith cost                   allocation and operation counts

smith deploy --env staging   a task from project.smith
```

[Projects](projects.md) describes `smith new`, [Dependencies](dependencies.md) describes `smith vendor`, [Project tasks](project-tasks.md) describes a task from `project.smith`, and [Running tests](running-tests.md) describes `smith test`. `smith hole` is described under [hole](hole.md).

## The forms

| Written | Means |
| --- | --- |
| `smith build [file]` | Compiles `main.smith`, or the file, and writes the executable |
| `smith run [file] [word...]` | Builds, then runs, with the words passed to the program |
| `smith check [file]` | Reports errors, or else warnings, and writes no code |
| `smith fmt [--check] [path...]` | Formats `.smith` files in place, or with `--check` exits non-zero listing unformatted files |
| `--target <name>` | On `build` and `run` only: builds for that target, and `smith run` rejects one the machine cannot run |
| `smith --timings <command>` | Prints how long each stage of the build took |
| `smith --watch <command>` | Runs the command again each time a file it read changes |
| A flag of `smith` after the command, or a command's before it | An error that says where the flag goes |
| `--map` | On `build` only: also writes `<name>.map`, which names the function and the source line of each part of the executable |
| `smith new`, `smith vendor`, `smith test`, a task | Described on the pages above |

Next: [The standard library](standard-library.md)
