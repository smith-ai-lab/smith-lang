---
type: specification
title: Compiler boundaries
description: The four compiler crates, the thin CLI driver, and the binary codec schemas at each stage boundary.
---

# Compiler boundaries

The bootstrap compiler is split into four zero-dependency workspace crates under `bootstrap/crates/`, orchestrated by a thin CLI driver in `bootstrap/src/`. Each stage boundary has a deterministic, bounds-checked binary codec so any stage can be replaced one for one by a Smith-compiled implementation without altering downstream output.

## Crate graph

```
smith-syntax  ──▶  smith-scalar  ──▶  smith-target
      │                 ▲                  ▲
      └──▶ smith-check ─┘                  │
                 ▲                         │
                 └────── bootstrap ────────┘
```

| Crate | Path | Dependencies | Responsibility |
| --- | --- | --- | --- |
| `smith-syntax` | `bootstrap/crates/smith-syntax/` | none | Lexer, parser, AST nodes and traversals, comment extraction, diagnostic positions and rendering, shared binary codec primitives (`codec`), and binary AST codec (`ast_codec`) |
| `smith-scalar` | `bootstrap/crates/smith-scalar/` | `smith-syntax` | Typed SSA [scalar form](scalar-form.md), [optimization passes](scalar-passes.md), evaluator, structured-control-flow analysis, work counters, fast hasher, SHA-256, and binary scalar IR codec (`scalar_codec`) |
| `smith-check` | `bootstrap/crates/smith-check/` | `smith-syntax`, `smith-scalar` | Module loading and caching, name resolution, type checking, `arith` and proof kernel, ownership analysis, compile-time value expansion, GPU/component metadata extraction, and lowering to `scalar::Program` |
| `smith-target` | `bootstrap/crates/smith-target/` | `smith-scalar` | Native x86-64 and AArch64 code generation, WebAssembly and Component Model emission, freestanding AArch64, SPIR-V and MSL GPU shaders, ELF/Mach-O/PE/static-archive writers, C header emission, windowing and GPU runtimes, and executable maps |
| `smith` (CLI driver) | `bootstrap/src/` | all four crates | CLI commands (`build`, `run`, `check`, `hole`, `test`, `fmt`, `new`, `--watch`), project discovery, test runner, formatter, Wasm AOT frontend, `TargetHooks` registration bridging `smith-check` to `smith-target`, and the four binary boundary pipeline entrypoints |

`smith-check` never depends on `smith-target`. Instead, `bootstrap/src/target_hooks.rs` registers a `TargetHooks` implementation with `smith-check` at entry so GPU shader validation/encoding and WebAssembly import queries cross the boundary without inverting the dependency graph.

## Binary codec primitives

Both stage codecs share `Encoder` and `Decoder` in `bootstrap/crates/smith-syntax/src/codec.rs`:

- **Integers:** `u8` (1 byte), `bool` (`0` or `1`), unsigned LEB128 varints for `u32`, `u64`, and `usize`, and fixed-width little-endian `u64_fixed` (8 bytes), `u128` (16 bytes), and `i128` (16 bytes).
- **Bytes and strings:** varint length followed by raw bytes (`str` validated as UTF-8 on decode).
- **Containers:** `Option` as a `0` / `1` tag followed by the inner value when `1`; slices, vectors, `Arc` vectors, and sets as varint length followed by elements.
- **Source positions (`Pos`):** `line` and `col` as varint `usize`. `Encoder::with_line_subtract` subtracts a module slot offset on encode and `Decoder::with_line_add` adds the current build's slot offset on decode so cached modules remain independent of import order.
- **Diagnostics (`diag::Error`):** `pos`, `message`, optional `fix`, optional `goal`, optional `module`, and `unbuilt` flag.

Every decode method returns `Option<T>`, checks slice bounds and varint shift limits, rejects trailing bytes via `Decoder::is_finished`, and never panics on truncated or corrupted input.

## Boundary between `smith-syntax` and `smith-check`

`smith_syntax::ast_codec` serializes parsed syntax trees (`parser::File`) and cached module artifacts:

| Entrypoint | Payload |
| --- | --- |
| `encode_file_bytes` / `decode_file_bytes` | A standalone `parser::File`: `functions`, `structs`, `enums`, `traits`, `effects`, `units`, `impls`, `withouts`, `derives`, `uses`, `exports`, sorted `written` set (deterministic across runs), `idents`, `floats` flag, `qualified` references, `unbuilt` errors, `args`, and `abouts` |
| `encode_impl_bytes` / `decode_impl_bytes` | A single `parser::Impl` item for lazy prelude loading |
| `encode_file_normalized` + `encode_user_module_from_encoded` / `decode_user_module` | A slot-normalized `parser::File` followed by `(Pos, Pos)` spans of already-verified function and `impl` bodies |
| `encode_std_disk` / `decode_std_disk` | A `std/` module outline (`pieces`, `aliases`, `traits`, `base_uses_template`, and lazily decoded per-piece `File` payloads) |
| `encode_prelude_disk` / `decode_prelude_disk` | Pre-encoded `std/prelude.smith` declarations, numeric traits, and `impl` items |

In `bootstrap/src/lib.rs`, `parse_ast_bytes` runs `smith-syntax` and encodes `parser::File`, and `check_ast_bytes` decodes it into `smith-check`.

## Boundary between `smith-check`, `smith-scalar`, and `smith-target`

`smith_scalar::scalar_codec` serializes `scalar::Program` and diagnostics across both the `smith-check` to `smith-scalar` boundary and the `smith-scalar` to `smith-target` boundary:

| Entrypoint | Payload |
| --- | --- |
| `encode_program_bytes` / `decode_program_bytes` | A complete `scalar::Program` (see layout below) |
| `encode_errors` / `decode_errors` | A `Vec<diag::Error>` diagnostic list |

A `scalar::Program` is encoded in four sections:

1. **String table:** deduplicated `Place` file and function names (slot `0` is implicitly `""`). On decode, every string is re-interned into `scalar::names`, preserving exact `smith --map` output across processes.
2. **Data:** length-prefixed `Datum` entries, each holding raw bytes and `(offset, target_datum)` address fixups.
3. **Functions:** length-prefixed `Function` entries, each holding `types`, `results`, `blocks`, `cold` flag, and `name`. Each `Block` holds `params`, `instructions` (result `Value` IDs, tagged `Op`, and optional `Place` referencing string table slots plus `line` and `col`), and tagged terminator (`0` = `End::Jump`, `1` = `End::Switch`, `2` = `End::Return`).
4. **Entrypoint:** varint `main` function index.

In `bootstrap/src/lib.rs`, `optimize_scalar_bytes` decodes a `scalar::Program`, runs `scalar::passes`, and re-encodes it; `emit_scalar_bytes` decodes it and invokes `Target::emit`. `compile_component_via_boundaries` exercises both codecs for WebAssembly Components.

## Parity gate

`bootstrap/tests/boundary_parity.rs` verifies that:

- Round-tripping ASTs through `ast_codec` between `smith-syntax` and `smith-check` produces byte-for-byte identical output across every target in `Target::ALL`.
- Round-tripping `scalar::Program` through `scalar_codec` both before and after `scalar::passes` produces well-formed, evaluator-equivalent IR and byte-for-byte identical output across every target in `Target::ALL`.
- Chaining all four binary boundary stages (`parse_ast_bytes`, `check_ast_bytes`, `optimize_scalar_bytes`, `emit_scalar_bytes`) and `compile_component_via_boundaries` matches the direct in-memory pipeline byte for byte.
- Empty, truncated, trailing-byte, and corrupted boundary payloads are rejected cleanly without panicking.
