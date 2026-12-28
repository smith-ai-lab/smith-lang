---
type: specification
title: Telemetry
description: std.telemetry, with the Log and Trace effects for structured logging and scoped spans, in-memory capture for tests, OTel-compatible native JSON output, and WebAssembly host imports.
status: built
---

# Telemetry

The module `std.telemetry` declares the `Log` and `Trace` [effects](../language/effect-declarations.md) for structured logging and scoped tracing, so application code stays pure and testable while deployments choose how telemetry is emitted.

```
use std.telemetry (Log, Trace)
use std.telemetry

fn handle_item(id: str) <Log, Trace, Alloc> {
  telemetry.span("handle_item", [telemetry.attr("item.id", id)]) {
    telemetry.info("processing item", [telemetry.attr("item.id", id)])
  }
}
```

## Types and attributes

```
enum Level {
  debug
  info
  warn
  error
}

enum AttrValue {
  text: str
  integer: Int
  float: f64
  boolean: bool
}

struct Attr {
  key: str
  value: AttrValue
}
```

Attributes are constructed with `attr` (string), `attr_int` (`Int`), `attr_float` (`f64`), and `attr_bool` (`bool`).

## Effects and helpers

```
effect Log {
  fn emit(level: Level, message: str, attrs: List[Attr])
}

effect Trace {
  fn enter(name: str, attrs: List[Attr]) -> Nat
  fn exit(span_id: Nat)
  fn current_span() -> Option[Nat]
}
```

| Function | Does |
| --- | --- |
| `telemetry.log(level, message, attrs)` | Emits a structured log event at `level` (`<Log>`) |
| `telemetry.debug(message, attrs)` | Emits a `.debug` log event (`<Log>`) |
| `telemetry.info(message, attrs)` | Emits an `.info` log event (`<Log>`) |
| `telemetry.warn(message, attrs)` | Emits a `.warn` log event (`<Log>`) |
| `telemetry.error(message, attrs)` | Emits an `.error` log event (`<Log>`) |
| `telemetry.span(name, attrs) { ... }` | Calls `enter(name, attrs)`, runs the block, calls `exit(id)`, and returns the block's value (`<Trace>`) |

`span` is a plain function over `Trace`: the block's own effects (such as `Log` or `Alloc`) are checked at the call site and `span` itself carries only `Trace`.

## Handlers

`std.telemetry` provides three handlers that answer both `Log` and `Trace`:

- **`telemetry.capture { ... }`** — In-memory handler for pure unit tests. Returns `Captured[T]` holding the block's `value`, `events: List[LogEvent]` (each with `level`, `message`, `attrs`, and `span_id: Option[Nat]` naming the active span when emitted), and `spans: List[SpanRecord]` (each with `id`, `parent_id: Option[Nat]`, `name`, `attrs`, and `closed: bool`).
- **`telemetry.json { ... }`** (optional `; to: Stream = .stderr`) — Native handler over `<Console, Alloc>` that writes one OpenTelemetry / Google Cloud Logging–compatible compact JSON line per log event (`type: "log"`, `severity`, `severityNumber`, `message`, optional `spanId`, `attributes`), span start (`type: "span_start"`, `spanId`, optional `parentSpanId`, `name`, `attributes`), and span end (`type: "span_end"`, `spanId`) to `to` (standard error by default).
- **`telemetry.host { ... }`** — WebAssembly host-import handler over `<Alloc>` that forwards JSON-encoded log events through `telemetry.emit(address, length)` and spans through `telemetry.span_enter(address, length) -> i32` and `telemetry.span_exit(span_id)`, allowing hosts such as `smith-wasm` to bridge guest logs and spans directly into their OpenTelemetry / `tracing` pipeline with no OTel SDK inside the guest.

```
use std.telemetry (Log, Trace)
use std.telemetry

fn test_handle_item() -> Result[(), Failed] <Alloc> {
  got = telemetry.capture {
    handle_item("42")
  }
  expect { got.spans.size == 1 }
  expect { got.spans[0].name == "handle_item" }
  expect { got.spans[0].closed }
  expect { got.events.size == 1 }
  expect { got.events[0].span_id == .some(got.spans[0].id) }
}
```
