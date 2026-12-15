---
type: specification
title: CLI
description: std.cli, a typed command-line flag parser built on Deserialize and automatic --help renderer built on Describe.
status: built
---

# CLI

`std.cli` parses command-line flags into any struct that has [`Deserialize`](deserialize.md) and renders `--help` usage text from its [`Describe`](describe.md) metadata and doc comments.

```
use std.cli
use std.console (Console, print)

// Searches files for a pattern.
struct SearchArgs {
  // Pattern to search for.
  pattern: str
  // Maximum number of matches.
  max_count: u32 = 100
  // Enable verbose output.
  verbose: bool = false
}

fn main(args: List[str]) <Console, Alloc> {
  parsed: Result[SearchArgs, cli.CliError] = cli.parse(args, program: "search")
  match parsed {
    .ok(cfg) { print("{cfg.pattern} ({cfg.max_count})") }
    .err(.help(text)) { print(text) }
    .err(e) { print("error: {e}") }
  }
}
```

`cli.parse` (and `Cli[Args].parse`) accepts either a `List[str]` (such as `args` passed to `main`) or a `Slice[str]` directly, reading the flags into `Args` and applying field defaults and `.none` for omitted `Option` fields. `cli.help[Args]("search")` (and `Cli[Args].help("search")`) renders usage text with the struct's doc comment, each flag's kebab-case name, type, optionality, and doc comment.

## The traits

```
pub trait CliArgs[A] {
  fn to_arg_slice(args: A) -> Slice[str] <Alloc>
}

pub trait Cli[T] {
  fn parse[A: CliArgs](args: A; program: str = "") -> Result[T, CliError] <Alloc>
  fn help(program: str = "") -> str <Alloc>
}
```

`CliArgs` is implemented for `List[str]` and `Slice[str]`. Any type `T` that has `Deserialize[T]`, `Describe[T]`, and `Discard[T]` gets `Cli[T]` automatically.

- `cli.parse(args)`, `parse(args)`, or `Cli[T].parse(args)` (including through `try`, as `cfg: SearchArgs = try cli.parse(args, program: "search")`) parses `args` (`List[str]` or `Slice[str]`) into `T` using the expected type. Passing `program: "tool"` sets the program name used if `--help` or `-h` is present.
- `cli.help[T](program)` or `Cli[T].help(program)` renders the usage text for `T` (with `program` defaulting to `""`) using the struct and field doc comments captured for files importing `std.cli` or `std.describe`.

## Flag forms

- **Value flags:** `--name value` and `--name=value`.
- **Name matching:** Both kebab-case (`--max-count`) and snake_case (`--max_count`) match the struct field `max_count`.
- **Boolean flags:** `--verbose` sets `true`, `--no-verbose` sets `false`, and `--verbose true`, `--verbose false`, `--verbose=true`, `--verbose=false` set the explicit value. If a struct literally has a field named `no_color`, `--no-color` targets that field directly.
- **Supported field types:** `str`, signed and unsigned integers (including ranged types), `f64`, `f32`, `bool`, `Option[T]`, unit enums (matching case names in kebab-case or snake_case), and comma-separated `List[T]`.
- **Defaults and `Option`:** Omitted fields with defaults take their default value; omitted `Option[T]` fields take `.none`; any other omitted field returns `.missing_required`.
- **Help:** Passing `--help` or `-h` at a flag position returns `.err(.help(text))` where `text` is the rendered help message.

## Errors

```
pub enum CliError {
  help: str
  unknown_flag: str
  missing_value: str
  missing_required: str
  duplicate_flag: str
  invalid_value: (str, str, str)
  unexpected_arg: str
  bad_schema: str
}
```

`CliError` implements `Fmt`, so `{e}` formats a human-readable message for every case, and `.help(text)` formats as `text`.

## The forms

| Written | Is |
| --- | --- |
| `cli.parse(args, program: "tool")` | Calls `Cli[T].parse` on a `List[str]` or `Slice[str]` with `T` inferred from the expected type (including through `try`) |
| `Cli[Args].parse(args)` | `Result[Args, CliError]` parsed from `args` (`List[str]` or `Slice[str]`) |
| `Cli[Args].parse(args, program: "tool")` | Same, with `"tool"` in `--help` output |
| `cli.help[Args]("tool")` | Usage text for `Args` from `Describe` without importing `Cli` |
| `Cli[Args].help("tool")` | Usage text for `Args` from `Describe` |
| `--flag value` / `--flag=value` | Sets field `flag` (or `flag_name` for `--flag-name`) |
| `--flag` / `--no-flag` | Sets a `bool` field to `true` or `false` |
| `--help` / `-h` | Returns `.err(.help(text))` |
