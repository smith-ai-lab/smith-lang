---
type: specification
title: Project
description: std.project, whose Package says what a project is called and its optional default build target.
status: partial
built:
  - "`std.project` with `Package`, a struct of `name: str` and `target: str = \"\"`, which `project.smith` writes as `package: Package = Package(name: \"calc\")` or `Package(name: \"os\", target: \"aarch64-none\")`"
  - "not `build`, `Built`, or `BuildError`, which wait on a task that calls the compiler"
---

# Project

`std.project` holds what `project.smith` is written with, as [Projects](../language/projects.md) and [Project tasks](../language/project-tasks.md) describe.

```
use std.project (Package)

package: Package = Package(name: "calc")
```

`Package` has the `name` of the package and an optional `target` (defaulting to `""`, the host target). The executable of a [task](../language/project-tasks.md) is named after `name`, as [Projects](../language/projects.md#the-names-a-project-gives) says. When `target` is non-empty, `smith build` (and `smith run`) use it as the default target unless `--target` is passed on the command line. An unknown target name fails with an error listing the valid targets.
