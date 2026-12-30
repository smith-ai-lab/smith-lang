---
type: specification
title: Process
description: The Process effect in std.process for running external programs with inherited stdio and PATH lookup, plus rss_bytes() for querying live process resident memory.
status: built
built:
  - "`std.process` declares `pub enum ProcessError` (`not_found: str`, `spawn_failed: str`, `invalid_arg: str`, with `Fmt` and `Convert[ProcessError, str]`), `pub effect Process` with `pub fn run(program: str, args: Slice[str]) -> Result[i32, ProcessError]`, and `pub fn rss_bytes() -> Nat`"
  - "Native OS targets implement `Process.run` directly over OS syscalls and system libraries with zero external dependencies (`fork`/`clone` + `execve` + `wait4` with `O_CLOEXEC` error pipe and `PATH` lookup on Linux, `posix_spawnp` + `waitpid` via `libSystem.B.dylib` on macOS, `CreateProcessW` + `WaitForSingleObject` + `GetExitCodeProcess` + `CloseHandle` via `KERNEL32.dll` with Win32 command-line quoting on Windows)"
  - "`rss_bytes()` queries live resident set size in bytes with zero external dependencies (`/proc/self/statm` resident pages * 4096 on Linux, `task_info(task_self_trap(), MACH_TASK_BASIC_INFO, ...)` `resident_size` on macOS, `K32GetProcessMemoryInfo(GetCurrentProcess(), ...)` `WorkingSetSize` on Windows, `memory.size * 65536` on WebAssembly, tracked memory bytes in the evaluator, and `0` on freestanding targets)"
  - "Embedded NUL bytes in `program` or any element of `args` return `.err(.invalid_arg(...))`; custom `with Process(...)` handlers work in tests, the evaluator, WebAssembly, and freestanding targets; WebAssembly and `aarch64-none` refuse unhandled `Process` operations"
---

# Process

The module `std.process` declares the `Process` [effect](../language/effect-declarations.md) for running external programs and `rss_bytes()` for querying the current process's resident memory.

```
pub enum ProcessError {
  not_found: str
  spawn_failed: str
  invalid_arg: str
}

pub effect Process {
  pub fn run(program: str, args: Slice[str]) -> Result[i32, ProcessError]
}

pub fn rss_bytes() -> Nat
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

## Resident memory

`rss_bytes()` returns the current resident set size (RSS) of the running process in bytes as a `Nat`, requiring no effect or heap allocation.

- On Linux, it reads `/proc/self/statm` directly over raw syscalls and multiplies resident pages by 4096.
- On macOS, it queries `task_info(task_self_trap(), MACH_TASK_BASIC_INFO, ...)` and returns `resident_size`.
- On Windows, it queries `K32GetProcessMemoryInfo(GetCurrentProcess(), ...)` and returns `WorkingSetSize`.
- On WebAssembly, it returns linear memory size (`memory.size * 65536`).
- In the evaluator, it returns tracked memory bytes. On freestanding targets, it returns `0`.

## Testing with a handler

Because `Process` is an ordinary effect, tasks and functions that carry `<Process>` can be tested without spawning real processes by installing a `with Process(...)` handler. Targets without a host operating system (`wasm32` and `aarch64-none`) refuse programs with unhandled `Process` operations.
