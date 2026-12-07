---
type: specification
title: Hardware
description: The Hardware effect in std.hw, providing volatile memory-mapped I/O reads and writes and CPU halt for freestanding bare-metal targets, with custom handlers for headless driver testing.
status: built
built:
  - "`std.hw` declares `pub effect Hardware` with `mmio_write_u8`, `mmio_read_u8`, `mmio_write_u32`, `mmio_read_u32`, and `halt`"
  - "On `--target aarch64-none`, unhandled `Hardware` operations lower to volatile `strb`/`ldrb`/`str`/`ldr` instructions paired with `dsb sy` memory barriers (never removed, hoisted, or deduplicated by optimizer passes), and `halt()` invokes PSCI `SYSTEM_OFF` (`0x84000008`) via `hvc #0` followed by a `wfi` loop"
  - "Custom `with Hardware(...)` handlers intercept every MMIO operation and `halt()` in the evaluator and on native OS targets for headless testing of bare-metal driver code"
---

# Hardware

The module `std.hw` declares the `Hardware` [effect](../language/effect-declarations.md) for freestanding bare-metal programming.

```
pub effect Hardware {
  pub fn mmio_write_u8(addr: u64, val: u8)
  pub fn mmio_read_u8(addr: u64) -> u8
  pub fn mmio_write_u32(addr: u64, val: u32)
  pub fn mmio_read_u32(addr: u64) -> u32
  pub fn halt()
}
```

## Volatile MMIO and bare-metal execution

When built for the freestanding `--target aarch64-none` target with no handler, each operation is lowered directly to volatile scalar system operations that are never eliminated, hoisted, or common-subexpression-eliminated:

- `mmio_write_u8(addr, val)` emits `strb` followed by `dsb sy`.
- `mmio_read_u8(addr)` emits `dsb sy`, `ldrb`, `dsb sy`.
- `mmio_write_u32(addr, val)` emits `str` followed by `dsb sy`.
- `mmio_read_u32(addr)` emits `dsb sy`, `ldr`, `dsb sy`.
- `halt()` invokes PSCI 0.2 `SYSTEM_OFF` (`0x84000008`) via `hvc #0`, followed by a `wfi` loop.

```
use std.hw (Hardware)
use std.hw

fn main() <Hardware> {
  loop b in "Hello from Smith OS!\n" {
    hw.mmio_write_u8(0x0900_0000, b)
  }
}
```

Compiled with `smith build --target aarch64-none hello_os.smith`, this produces a standalone AArch64 ELF kernel image loaded at `0x40080000` that boots directly in `qemu-system-aarch64 -M virt -cpu cortex-a53 -nographic -kernel hello_os`, writes `"Hello from Smith OS!\n"` to the PL011 UART, and powers off cleanly on return from `main`.

## Testing drivers with a handler

Because `Hardware` is an ordinary effect, driver code written against `<Hardware>` can be tested without hardware or an emulator by installing a `with Hardware(...)` handler in normal tests. Non-freestanding targets refuse programs with unhandled `Hardware` operations.
