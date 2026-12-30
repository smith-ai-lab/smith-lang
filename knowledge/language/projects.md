---
type: specification
title: Projects
description: A folder as a project, its root and entry, the names of its modules and its executable, project.smith, and what smith new creates.
status: partial
built:
  - "the entry, `main.smith` or a named file, and the name of the executable"
  - "the nearest folder holding `project.smith` at or above the target file, folder, or working directory as the root for `smith build`, `smith run`, `smith check`, `smith hole`, `smith test`, and tasks, falling back to the working directory when there is none"
  - "`project.smith` with `package = Package(name: \"calc\")` (or `package: Package = Package(name: \"calc\")`), whose name the executable of a task takes, and whose public functions are the tasks"
  - "`smith new [--web | --mcp | --native | --cli | --ml | --os] <dir>`, creating `project.smith`, `main.smith`, and `main_test.smith` in a new or empty folder"
  - "`*_test.smith` and `project.smith` importing `pub` items from `main.smith`"
  - "`workspace = Workspace(members: [...])` in a root `project.smith`, with `smith check`, `smith build`, and `smith test` running across all members in topological dependency order"
---

# Projects

A project is a folder, and its layout says most of what a build needs to know. A folder that holds one file, `main.smith`, is a complete project.

```
hello/
  main.smith
```

```
use std.console (Console, print)

fn main() <Console> {
  print("hello world")
}
```

Run in `hello/`, `smith run` builds the project and runs it, and prints `hello world`. `smith test` runs its tests, as [Running tests](running-tests.md) describes.

## The root

The root is the nearest folder, at or above where the command ran, that holds a `project.smith`. When there is none, it is the folder the command ran in.

```
serving/
  project.smith
  model/
    gpt.smith
```

Run in `serving/model/`, a command finds `serving/project.smith` above it, so the root is `serving/`. In `hello/` above, no folder holds a `project.smith`, so the root is `hello/`.

## The entry

The entry is `main.smith` at the root, and its `main` is where the program starts. `smith build` and `smith run` can name another file instead, and that file's `main` is where the program starts.

```
use std.console (Console, print)

fn main() <Console> {
  print("hello")
}
```

With this in `hello.smith`, `smith run hello.smith` prints `hello`. In a folder with no `project.smith` and no `main.smith`, `smith run` with no file is refused: "main.smith: No such file or directory (os error 2)".

## The names a project gives

A module's name is its path from the root, as [Modules](modules.md) describes, and the standard library lives under `std`, as [The standard library](standard-library.md) describes.

The executable is named after the entry file without `.smith`, so `hello.smith` gives `hello`. When the entry is `main.smith` it takes the package's name, or the root folder's name when there is no `project.smith`. An executable for Windows ends in `.exe`, so there `hello.smith` gives `hello.exe`.

| Entry | Root | Executable |
| --- | --- | --- |
| `hello.smith` | any | `hello` |
| `hello.smith`, for Windows | any | `hello.exe` |
| `main.smith` | `hello/`, no `project.smith` | `hello` |
| `main.smith` | `serving/`, whose `project.smith` names the package `serving` | `serving` |

## project.smith

`project.smith` marks the root and describes the package. A new one has nothing to list yet.

```
use std.project (Package)

package = Package(name: "serving")
```

`Package` also accepts an optional `target: Target = .host` to set the default target for `smith build` (for example `Package(name: "os", target: .aarch64_none)`), and an optional `local: List[Local] = []` for local package dependencies, as [Dependencies](dependencies.md) describes. When `target` is omitted or `.host`, the host target is used; an explicit `--target` flag on the command line always overrides it.

A loose file or folder needs no `project.smith`, which suits a small program written to try something, like `hello.smith` above. The file is needed once the project has a dependency, a build step, or a task, as [Dependencies](dependencies.md), [Build steps](build-steps.md), and [Project tasks](project-tasks.md) describe. `smith vendor add` creates it when it is missing.

## Workspaces

A folder holding several packages can list them in a root `project.smith` with `Workspace`.

```
use std.project (Workspace)

workspace = Workspace(members: ["a2ui", "goals", "groceries"])
```

Each entry is a path to a member folder holding its own `project.smith`. Run at the workspace root, `smith check`, `smith build`, and `smith test` run across every member in topological dependency order (dependencies before dependents), failing if any member fails. Library members with no `main.smith` are checked during `smith build`.

Run inside a member folder, commands still find that member's own nearest `project.smith` and act only on that package.

## Starting a project

`smith new serving` creates a folder with three files, so that `smith run` and `smith test` work at once.

```
serving/
  project.smith
  main.smith
  main_test.smith
```

`main.smith` prints a greeting from a public function.

```
use std.console (Console, print)

pub fn greeting() -> str { "hello world" }

fn main() <Console> {
  print(greeting())
}
```

`main_test.smith` holds a test of that function, as [Tests](tests.md) describes. `main.smith` is the module `main`, named by its path as every module is, and the test file imports from it as any file would.

```
use main (greeting)
use std.test (Failed, expect)

fn test_greeting() -> Result[(), Failed] {
  expect { greeting() == "hello world" }
}
```

Only what `main.smith` marks `pub` can be listed, so `greeting` is `pub`.

`project.smith` is the one above.

A template flag chooses a starter project in place of the greeting, with the same three files (`project.smith`, `main.smith`, and `main_test.smith`):

| Flag | Scaffolds |
| --- | --- |
| `--web` | Web server with HTML, JSON, SQL, and MCP, plus `pub fn serve(port: 1..65536 = 8080)` in `project.smith` |
| `--mcp` | Standalone MCP server with documented tools and `pub fn local()` in `project.smith` |
| `--native` | Windowed GPU triangle application |
| `--cli` | Typed command-line tool using `std.cli` |
| `--ml` | Linear regression with `std.autodiff` |
| `--os` | Freestanding `aarch64-none` PL011 UART kernel (`target: .aarch64_none`), with `pub fn boot()` in `project.smith` calling `build(package)` and launching QEMU via `std.process` |

`smith new` derives the package name from the directory's name. It refuses a non-empty directory, a path that is not a directory, or more than one template flag without overwriting existing files.

## The forms

| Written | Means |
| --- | --- |
| A folder with `main.smith` | A complete project |
| The nearest `project.smith` above | The root, or the folder the command ran in when there is none |
| `smith run` | Builds and runs the `main` of `main.smith` at the root |
| `smith run hello.smith` | Builds and runs the `main` of that file |
| `project.smith` | Marks the root and describes the package, and is needed for a dependency, a build step, or a task |
| `workspace = Workspace(members: [...])` | Lists member packages so `smith check`, `smith build`, and `smith test` run across them in topological dependency order |
| `smith new serving` | Creates `project.smith`, `main.smith`, and `main_test.smith` in `serving/` |
| `smith new [--web \| --mcp \| --native \| --cli \| --ml \| --os] <dir>` | Scaffolds a starter project from a built-in template in `<dir>` |

Next: [The command line](command-line.md)
