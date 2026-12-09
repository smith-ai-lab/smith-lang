---
type: specification
title: Safetensors checkpointing
description: The std.safetensors module: whole-struct binary checkpoint save and load in the standard HuggingFace safetensors format via compile-time type reflection.
status: built
---

# Safetensors checkpointing

The module `std.safetensors` reads and writes arbitrary fixed-size Smith model structs in the standard HuggingFace `safetensors` binary format using compile-time type reflection and [`std.fs`](fs.md).

```
pub enum SafetensorsError {
  io: fs.Error
  invalid_header: str
  missing_tensor: str
  shape_mismatch: str
  dtype_mismatch: str
  truncated: str
}

pub fn save[M](path: Code[str], model: Code[M]) -> Code[Result[(), SafetensorsError]]
pub fn load[M](path: Code[str]) -> Code[Result[M, SafetensorsError]]
```

Both `save` and `load` expand at compile time into code that requires `<Fs, Alloc>`.

## Binary format

A `.safetensors` file consists of three contiguous regions:

1. An 8-byte little-endian `u64` giving the byte length `N` of the JSON header.
2. An `N`-byte UTF-8 JSON object mapping each tensor name to `{"dtype":"F32","shape":[...],"data_offsets":[start,end]}` (with optional `"__metadata__"` skipped on load).
3. Raw contiguous little-endian IEEE 754 `f32` bytes for each tensor payload, indexed by `[start, end)` relative to the start of the payload region (`8 + N`).

Nested structs, tuples, and fixed-size arrays of structs are flattened into dot-separated tensor names matching standard HuggingFace checkpoint paths (for example `"enc.weight"`, `"enc.bias"`, `"norm.gain"`, `"norm.bias"`, `"head.weight"`, `"head.bias"`). A bare top-level scalar or array is stored under `"value"`.

## Saving and loading a model

```
use std.fs (Fs)
use std.nn (Linear, Norm)
use std.safetensors (SafetensorsError)

struct Model {
  enc: Linear[3, 4]
  norm: Norm[4]
  head: Linear[4, 2]
}

fn round_trip(path: str, m: Model) -> Result[Model, SafetensorsError] <Fs, Alloc> {
  try safetensors.save(path, m)
  safetensors.load[Model](path)
}
```

`save` encodes every `f32` leaf losslessly via its exact 32-bit IEEE 754 representation. `load` reads the file, validates the 8-byte header length, JSON header syntax, tensor presence, `"F32"` dtype, exact static shape against `M`, and payload bounds without panicking on corrupted or truncated files, and reconstructs `M` bit-for-bit.

## Errors

`SafetensorsError` implements [`Fmt`](errors.md) and distinguishes:

- `.io(e)`: filesystem read/write failure from [`std.fs`](fs.md).
- `.invalid_header(msg)`: zero header length, invalid UTF-8, or malformed JSON header.
- `.missing_tensor(name)`: a tensor expected by `M` is absent from the file header.
- `.shape_mismatch(msg)`: a tensor's shape in the header does not match `M`.
- `.dtype_mismatch(msg)`: a tensor's dtype in the header is not `"F32"`.
- `.truncated(msg)`: file is smaller than 8 bytes, header length exceeds file size, or a tensor's `data_offsets` exceed the payload or disagree with its shape.
