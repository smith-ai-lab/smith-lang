---
type: specification
title: Structure
description: The compiler's pipeline stages, keeping nothing of an older Smith, errors and warnings, and the commands that report.
status: partial
built:
  - "`hole(name)` in place of an expression or a proof (a parameter, a result, or a field), which `smith check` and `smith hole` report in source order with its type, the effects its function declares, and its `ensures` or proof goal, while checking the code after it and reporting every other error, exempting its function from unused-effect warnings, and refusing `smith build` and `smith run` naming the hole"
  - "`smith build <file.wasm> [-o <out>] [--target <t>]` and `smith run <file.wasm>` auto-detect core WebAssembly modules (`\\0asm\\x01\\x00\\x00\\x00`) and WebAssembly Component Model binaries (`\\0asm\\x0d\\x00\\x01\\x00`), directly decoding, lowering (with Canonical ABI adapters for components), optimizing, and AOT-compiling them to native executables"
  - "`smith build <file.smith | file.wasm> --emit staticlib [-o <out>] [--target <t>] [--symbol-prefix <name>] [--emit-abi-json]` AOT-compiles a Smith source file (directly through WebAssembly in memory, auto-selecting core module or Component Model) or a pre-built core WebAssembly module / Component Model binary into an embeddable C-ABI static library (`lib<name>.a`), companion C header (`<name>.h`), and optional deterministic JSON ABI manifest (`<name>.abi.json`, `schema_version: 1`) with isolated per-instance lifecycle (`<prefix>_new`, `<prefix>_new_with_hosts`, `<prefix>_new_with_config`, `<prefix>_free`, `<prefix>_last_error`, `<prefix>_set_user_ctx`, `<prefix>_get_user_ctx`, `<prefix>_memory_data`, `<prefix>_memory_len`, `<prefix>_set_fuel`, `<prefix>_clear_fuel`, `<prefix>_remaining_fuel`, `<prefix>_set_max_memory_pages`, `<prefix>_call_<export>`), typed host-import C callback vtables (`<prefix>_hosts`) with per-call `void* user_ctx`, configurable max-memory page caps and deterministic fuel metering (`SMITH_AOT_ERR_OOM`, `SMITH_AOT_ERR_OUT_OF_FUEL`), and non-fatal in-process trap return for `linux_x64`, `linux_arm64`, `macos_arm64`, and `macos_x64`"
---

# Structure

The compiler is a pure function from a set of roots and the source text to results: diagnostics, types, and optionally a binary. Nothing is kept between runs, so every run starts clean and no result can be stale.

It works in three steps, each a pure function of its inputs with no shared mutable state.

1. **Parse** a file. This depends on that file's text alone.
2. **Collect signatures** from the parsed files.
3. **Check a body** against the signatures. A signature states everything a caller needs, so checking one body never depends on another body, and bodies check in parallel.

The compiler is lazy. It starts from the roots and does only the work they reach. A module is a file named by its path, imports are explicit lists, and a trait implementation lives with the trait or the type, so the compiler finds a name's file without scanning the project. Files that nothing reaches are never read.

| Command | Roots |
| --- | --- |
| `smith build`, `smith run` | `main` (or a `.wasm` binary AOT-compiled directly to native code) |
| `smith test --name x` | That test |
| `smith test` | Every test |
| `smith check` | `main`, every test, and a library's public items |

- `smith run prog.smith one two` gives the program the words after the file's name, `one` and `two`, as the words it was started with, whatever they look like, so a flag among them is the program's and not the compiler's. A flag before the file's name is `smith`'s or the command's, as [Where a flag goes](../language/command-line.md#where-a-flag-goes) says. `smith build` takes no words and accepts `-o <out>` to write the executable to an explicit path. The words are given as the system gives them, whatever bytes they hold, so a word that is not valid UTF-8 ends the program as it ends the executable, with the same output and status. An argument of the compiler's own, such as the file's name, that is not valid UTF-8 is an error in the usual form, and `smith` never ends in a panic over its arguments.
- Checking a body needs only the signatures of what it calls. Running it needs those bodies too, all the way down.
- Code that no root reaches is not compiled, so it can hold an error while a single test runs. That lets a new design be tried with one test before every caller is updated. The error surfaces when a command whose roots reach it is run.
- `grad(f)` needs the body of `f` and of everything it calls. Its type depends only on the signature of `f`, so checking stays local, and whether `f` can be differentiated is decided when the code is built.

## Keeping nothing of an older Smith

Smith has no users but its authors, so a change to it removes the old form everywhere in the same pull request: from the parser, the checker, the lowering, the backends, the library, the tests, `compiler/`, `measure/`, the skills, and `knowledge/`. No code, error, fix, test, or page knows what was there before.

- No error or fix recognises a spelling, keyword, name, or command that was once Smith and no page of `knowledge/` has now, to say what replaced it. A mistake that a reader of `knowledge/` could make, such as a missing `take`, is still refused and explained.
- No alias, second name, or second spelling is kept so that older code builds, and no function of `std/` is kept for that.
- No branch, function, field, or case of an enum is kept that no program the grammar allows reaches.
- No test checks a behaviour that `knowledge/` does not have.

A form is old when it was once Smith and no page of `knowledge/` has it now. What a page of `knowledge/` has and the compiler does not build yet is not old.

## Errors and warnings

An error stops every command. A warning is reported only by `smith check`, which fails if there are any, so it is the lint step and a continuous integration run needs no extra flag.

What the compiler prints is written to be read by a model, and there is one form of it, for an error and for a warning alike. An error gives its place, what is wrong, the line of source with a mark under the place, and what to write when the compiler knows.

```
hello.smith:1:13: `print` needs the `Console` effect, which `main` does not declare
  1 | fn main() { print("hi") }
    |             ^
  fix: write `fn main() <Console>`
```

- The first line is `file:line:column: message`. Lines and columns count from 1, and a column counts characters.
- The line of source is shown as written, except that a tab is shown as a space and any other control character as `�`. The mark is placed for a terminal, where a wide character takes two places. Advice is only ever on the `fix:` line, and an error with none has no such line. An error whose message is the author's own words, as the comment above a `requires` is, shows what was to be proven on a `goal:` line under the message, and every other error has no such line.
- Every error in a file is reported, each once, in the order of their places, so one round of changes can fix them all.
- A file is read in stages: its text, which must be UTF-8 with no carriage return, then its tokens, its syntax, and the check. Only the errors of the earliest stage that finds any are reported, because each later stage reads what the earlier ones produced.
- What is not built yet is no mistake of the file, so it does not stop the stages. The syntax stage reads past an expression, a statement, or a type that is not built, such as a float, an array type, `+=`, or a function type with effects, and keeps its place with a value of no type. The check reports it with the file's other errors, each once at its place, and says nothing of what that value gives: a binding of it, a call that takes it, and an operation on it are not checked, and a name that a statement not built would have bound is still bound. A definition that is not built, such as `effect`, `derive`, or a contract in a trait, is not read past, as the names it defines are not known, and it is reported with the errors of the syntax.
- An error that another error explains is not reported. A mistake in the syntax hides the rest of its statement, or of its signature, and a listed effect with no such name hides a missing effect, which it may be a misspelling of. A listed effect that the file does not import is the one error of the missing import, and no error says the effect is undeclared. A function that lacks an effect is told so once, at the first call that needs it, and nothing is reported about what a call of a function that does not exist gives.

- Dead code, meaning a definition no root reaches, whether a function, a struct, a trait, or an implementation, is a warning at its name.
- A binding whose name is never read is a warning at the name, and so is an unused import. A parameter is not a binding.
- A warning is printed in the form above, with a `fix:` line when the compiler knows what to write. Warnings are reported only when there is no error, every one of them, in the order of their places.
- An unused value whose type cannot be discarded is an error, as [Ownership](../language/ownership.md) requires.

## Commands that report

The command line is the compiler's interface for people and for agents, and its output is plain text in the one form above.

| Command | Reports |
| --- | --- |
| `smith check` | Errors with a counterexample, the remaining proof goal, and candidate fixes, plus warnings |
| `smith hole` | The type, effects, and proof goal a `hole(name)` needs |
| `smith new` | Scaffolds `project.smith`, `main.smith`, and `main_test.smith` in a new or empty directory, with optional `--web`, `--mcp`, `--native`, `--cli`, `--ml`, or `--os` templates |
| `smith fmt` | Formats `.smith` files in place to canonical form, or with `--check` lists unformatted files without modifying them and exits non-zero |
| `smith find` | Definitions matching a type signature, so existing code gets reused |
| `smith deps` | What a definition uses, and what uses it |
| `smith cost` | Allocation and operation counts as formulas over the sizes, and which arrays were stored |
