---
type: specification
title: Project
description: std.project, whose Package, Target, Built, BuildError, and build describe a project and build it from a task.
status: partial
built:
  - "`std.project` with `Target` (`host`, `linux_x64`, `macos_arm64`, `linux_arm64`, `macos_x64`, `windows_x64`, `windows_arm64`, `wasm`, `wasm_component`, `aarch64_none`), `Local` (`path: str`, `alias: str = \"\"`), `Package` (`name: str`, `target: Target = .host`, `local: List[Local] = []`), `Workspace` (`members: List[str] = []`), `Built` (`target: Target`, `path: str`, `beside: List[str]`), `BuildError` (`errors: List[str]`, with `Fmt` and `Convert[BuildError, str]`), and `build(package: Package; target: Target = .host) -> Result[Built, BuildError] <Fs, Alloc>`"
  - "not the `start` parameter of `build`"
---

# Project

`std.project` holds what `project.smith` is written with, as [Projects](../language/projects.md), [Dependencies](../language/dependencies.md), and [Project tasks](../language/project-tasks.md) describe.

```
use std.project (Package)

package = Package(name: "calc")
```

## Targets, packages, and workspaces

`Target` names the targets `smith build` can build for:

```
pub enum Target {
  host
  linux_x64
  macos_arm64
  linux_arm64
  macos_x64
  windows_x64
  windows_arm64
  wasm
  wasm_component
  aarch64_none
}
```

`Local` names a local package dependency relative to the declaring package's root, with an optional `alias` overriding the module prefix:

```
pub struct Local {
  pub path: str
  pub alias: str = ""
}
```

`Package` holds the `name` of the package, an optional `target: Target = .host`, and an optional `local: List[Local] = []`. The executable of a [task](../language/project-tasks.md) is named after `name`, as [Projects](../language/projects.md#the-names-a-project-gives) says. When `target` is set to a target other than `.host` (for example `Package(name: "os", target: .aarch64_none)`), `smith build` uses it as the default target unless `--target` is passed on the command line.

`Workspace` lists the member package directories of a multi-package workspace:

```
pub struct Workspace {
  pub members: List[str] = []
}
```

## Building from a task

`build` builds `package` and returns either a `Built` describing what was written or a `BuildError` holding the compiler's diagnostics:

```
pub struct Built {
  pub target: Target
  pub path: str
  pub beside: List[str]
}

pub struct BuildError {
  pub errors: List[str]
}

pub fn build(package: Package; target: Target = .host) -> Result[Built, BuildError] <Fs, Alloc>
```

When `target` is `.host` (the default), `build` uses `package.target` (which resolves to the host target when it is `.host`). Passing any other `Target` case overrides `package.target`.

`BuildError` implements `Fmt` and `Convert[BuildError, str]`, so a task returning `Result[(), str]` can write `kernel = try build(package)` directly.
