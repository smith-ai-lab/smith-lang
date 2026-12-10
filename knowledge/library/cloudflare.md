---
type: specification
title: Cloudflare
description: std.cloudflare, with which a program runs as a Cloudflare Worker: durable, which answers store, and worker, which writes what Cloudflare needs beside a built module.
status: planned
---

# Cloudflare

The module `std.cloudflare` holds what a program needs to run as a Cloudflare Worker. The compiler knows nothing of Cloudflare: it builds a [WebAssembly module](../compiler/backends.md#the-host-of-a-webassembly-module) whose imports are the effects its start carries, and this module supplies the rest. A program is written with no line that names it, and only a [deployment](../language/deployments.md) does.

```
use main (main)
use std.cloudflare (durable, worker)
use std.project (Package, build)

package: Package = Package(name: "notes")

pub fn cloud() <Http, Alloc> {
  with durable()
  main()
}

pub fn deploy() -> Result[(), DeployError] <Fs, Alloc> {
  module = try build(package, start: cloud, target: .wasm)
  try worker(module, to: "dist")
}
```

After `smith deploy`, the folder `dist` holds the module, the file of JavaScript that Cloudflare starts, and the settings Cloudflare's own tool reads to publish them.

## What answers each effect

| Effect | Answered by |
| --- | --- |
| [`http`](http.md) | The Worker: each request Cloudflare hands it is a request of `Http`, and what the program gives is its response. The deployment leaves `http` to it |
| [`store`](store.md) | `durable()`, which keeps each value in the storage of a Durable Object |
| [`messages`](mcp.md) | `http`, through [`at`](http.md#a-server-of-messages-at-a-path), or the request itself for a program that is only a server of messages |

`durable` begins a group with `group` and ends the `Group` it is given in `keep` and in `drop_writes`, as [every handler of `store`](store.md#a-group-is-opened-and-ended-once) does. It keeps both promises of [`store`](store.md#what-it-promises): a read sees every write before it, and the writes of one request are kept together or none is. Cloudflare's store of keys whose reads may be behind its writes keeps neither, so nothing here answers `store` with it.

## What worker writes

```
fn worker(module: Built, to: str) -> Result[(), DeployError] <Fs, Alloc>
  requires module.target == .wasm
```

`worker(module, to: folder)` takes the [`Built`](../language/project-tasks.md#building-in-a-task) that `build` gave for `.wasm` and writes three things into the folder: the module, a file of JavaScript that receives each request, supplies the module's imports from it, and calls the module, and the file of settings that names them. A `Built` for another target is refused where `worker` is called, with the statement `module.target == .wasm` that cannot be proved for it, so a build for Linux is never written as a Worker. The target is a proof of the call and not a parameter of `Built`, as `Built` is one type for every target, and its `target` field already says which, as [Proof fields](../language/proof-fields.md) says of a fact that joins values. It is written in Smith, as the handlers are, and it writes only what the module imports: a program that keeps nothing has no Durable Object in its settings.

## Settings and secrets

When the start function takes a [settings struct](../language/main.md#settings-and-secrets), the JavaScript that `worker` writes reads each field from the Worker's variables and secrets by turning the field's name into uppercase ASCII (such as `PLAID_CLIENT_ID` and `PLAID_SECRET`), and passes the struct to the module before it runs. Building or deploying checks the names of the struct's required fields against what the Worker has set, and refuses before anything is deployed if one is missing, without reading any value, as [Deployments](../language/deployments.md#every-setting-is-present) says.

## The forms

| Written | Is |
| --- | --- |
| `with durable()` | `store` answered by the storage of a Durable Object |
| `worker(module, to: folder)` | The module, its JavaScript, and its settings, written to the folder |
