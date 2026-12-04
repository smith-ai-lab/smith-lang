---
type: specification
title: CBOR
description: std.cbor, which reads CBOR data items (RFC 8949) without floats or semantic tags into typed values or an error with the byte offset.
status: built
built:
  - "`Value`, `CborError`, `value`, and `read`, which decode unsigned and negative integers, byte strings, UTF-8 text strings, arrays, maps, booleans, null, undefined, and simple values"
  - "refusal with a byte offset for truncated inputs, trailing bytes in `read`, invalid UTF-8, indefinite lengths, nesting deeper than 16, lengths past the input, floats, and tags"
---

# CBOR

The module `std.cbor` reads CBOR (Concise Binary Object Representation, RFC 8949) into typed values, without floats or semantic tags.

Nothing in this module holds a [`Secret`](secret.md): CBOR data items are public structured data.

```
enum Value {
  unsigned: Nat
  negative: -18446744073709551616..0
  bytes: Slice[Byte]
  text: str
  array: List[Value]
  map: List[(Value, Value)]
  boolean: bool
  null
  undefined
  simple: Byte
}

struct CborError {
  pub offset: Nat
  pub message: str
}

fn value(bytes: Slice[Byte]) -> Result[(Value, Slice[Byte]), CborError] <Alloc>
fn read(bytes: Slice[Byte]) -> Result[Value, CborError] <Alloc>
```

```
use std.cbor (read)

fn demo() -> Result[Nat, str] <Alloc> {
  input: Slice[Byte] = [0x18, 0x64]
  match read(input) {
    .ok(.unsigned(n)) { .ok(n) }
    .ok(_) { .err("expected unsigned integer") }
    .err(e) { .err("{e}") }
  }
}
```

`demo()` is `.ok(100)`.

- `value` reads one CBOR item from the front of `bytes` and returns it together with the remaining slice. `read` reads a single item that fills all of `bytes` and returns `.err` with the offset of any trailing bytes.
- Major type 0 gives `.unsigned(n)` for `0..2^64`. Major type 1 gives `.negative(-1 - n)` in `-18446744073709551616..0`.
- Major type 2 gives `.bytes(s)` as a zero-copy `Slice[Byte]` of the input. Major type 3 validates UTF-8 and gives `.text(t)`.
- Major types 4 and 5 give `.array(items)` and `.map(entries)`. Nesting deeper than 16 levels is refused.
- Major type 7 gives `.boolean(false)` (20), `.boolean(true)` (21), `.null` (22), `.undefined` (23), and `.simple(v)` for other unassigned simple values (`0..20` and `32..256`).
- Floats (major type 7 with additional information 25, 26, or 27), semantic tags (major type 6), indefinite lengths (additional information 31), reserved additional information (28..31), lengths past the end of the input, and truncated inputs all return `.err(CborError)` with the byte offset where reading failed. It never reads past the end of the input.

## The forms

| Written | Gives |
| --- | --- |
| `value(bytes)` | `.ok` of the first CBOR `Value` and the bytes after it, or `.err(CborError)` with the byte offset |
| `read(bytes)` | `.ok` of the single CBOR `Value` filling `bytes`, or `.err(CborError)` with the byte offset |
