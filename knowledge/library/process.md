---
type: specification
title: Process
description: The Process effect in std.process for running external programs with inherited stdio and PATH lookup, with custom handlers for testing.
status: built
built:
  - "`std.process` declares `pub enum ProcessError` (`not_found: str`, `spawn_failed: str`, `invalid_arg: str`, with `Fmt` and `Convert[ProcessError, str]`) and `pub effect Process` with `pub fn run(program: str, args: Slice[str]) -> Result[i32, ProcessError]`"
  - "Native OS targets implement `Process.run` directly over OS syscalls and system libraries with zero external dependencies (`fork`/`clone` + `execve` + `wait4` with `O_CLOEXEC` error pipe and `PATH` lookup on Linux, `posix_spawnp` + `waitpid` via `libSystem.B.dylib` on macOS, `CreateProcessW` + `WaitForSingleObject` + `GetExitCodeProcess` + `CloseHandle` via `KERNEL32.dll` with Win32 command-line quoting on Windows)"
  - "Embedded NUL bytes in `program` or any element of `args` return `.err(.invalid_arg(...))`; custom `with Process(...)` handlers work in tests, the evaluator, WebAssembly, and freestanding targets; WebAssembly and `aarch64-none` refuse unhandled `Process` operations"
---

# Process

The module `std.process` declares the `Process` [effect](../language/effect-declarations.md) for running external programs.

```
pub enum ProcessError {
  not_found: str
  spawn_failed: str
  invalid_arg: str
}

pub effect Process {
  pub fn run(program: str, args: Slice[str]) -> Result[i32, ProcessError]
}
```

## Running a program

`run(program, args)` starts `program` with `args`, inheriting the caller's standard input, standard output, and standard error, waits for it to finish, and returns its exit code as `i32` or a `ProcessError`.

- When `program` contains no path separator, the operating system's `PATH` is searched.
- When `program` or any element of `args` contains a NUL byte (`0`), `run` returns `.err(.invalid_arg(...))`.
- When `program` is empty or cannot be found, `run` returns `.err(.not_found(program))`.
- On Unix, a child terminated by a signal returns `128 + signal`.

`ProcessError` implements `Fmt` and `Convert[ProcessError, str]`, so a function returning `Result[(), str]` can write `code = try run(...)` directly.

```
use std.process (Process, run)

pub fn boot() -> Result[(), str] <Process, Alloc> {
  code = try run("qemu-system-aarch64", ["-M", "virt", "-nographic", "-kernel", "os"])
  if code == 0 { () } else { "exited with {code}" }
}
```

## Testing with a handler

Because `Process` is an ordinary effect, tasks and functions that carry `<Process>` can be tested without spawning real processes by installing a `with Process(...)` handler. Targets without a host operating system (`wasm32` and `aarch64-none`) refuse programs with unhandled `Process` operations.
