//! Whole-struct `std.safetensors` checkpointing (`save`, `load`,
//! `SafetensorsError`) and `std.iter` combinators (`chunks`, `shuffle`).

use smith::lower;
use smith::scalar;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "std_safetensors_round_trip_nested_model",
        std_safetensors_round_trip_nested_model,
    ),
    (
        "std_safetensors_binary_format_spec",
        std_safetensors_binary_format_spec,
    ),
    (
        "std_safetensors_error_handling_no_panics",
        std_safetensors_error_handling_no_panics,
    ),
    ("std_iter_chunks_pipeline", std_iter_chunks_pipeline),
    ("std_iter_shuffle_pipeline", std_iter_shuffle_pipeline),
];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let ran = scalar::run(&program);
    assert_eq!(ran.status, 0, "non-zero exit for:\n{source}");
    String::from_utf8(ran.stdout).expect("utf-8 stdout")
}

/// Bit-for-bit round-trip of a nested multi-layer model struct
/// (`Linear[3, 4]`, `Norm[4]`, `Linear[4, 2]`) with negative, zero, and
/// fractional `f32` values.
fn std_safetensors_round_trip_nested_model() {
    let source = r#"use std.console (Console, print)
use std.fs (memory)
use std.nn.linear (Linear)
use std.nn.norm (LayerNorm)
use std.safetensors

struct Model {
  enc: Linear[3, 4]
  norm: LayerNorm[4]
  head: Linear[4, 2]
}

fn make_model() -> Model {
  Model(
    enc: Linear(
      weight: for r, c {
        if r == 0 and c == 0 {
          -1.25
        } else if r == 1 and c == 1 {
          0.0
        } else if r == 2 and c == 2 {
          3.1415927
        } else {
          float(r * 3 + c) * 0.375 - 2.125
        }
      },
      bias: [-0.5, 0.0, 0.25, 1.875],
    ),
    norm: LayerNorm(
      gain: [1.0, 0.75, 1.25, -0.5],
      bias: [0.0, -0.125, 0.0625, 0.5],
    ),
    head: Linear(
      weight: for r, c {
        if r == 0 { float(c) * 0.5 - 0.75 } else { -float(c) * 0.25 + 1.125 }
      },
      bias: [-0.0001220703125, 42.625],
    ),
  )
}

fn same_model(a: Model, b: Model) -> bool {
  loop r in 0..4 {
    loop c in 0..3 {
      if a.enc.weight[r, c] != b.enc.weight[r, c] { return false }
    }
    if a.enc.bias[r] != b.enc.bias[r] { return false }
    if a.norm.gain[r] != b.norm.gain[r] { return false }
    if a.norm.bias[r] != b.norm.bias[r] { return false }
  }
  loop r in 0..2 {
    loop c in 0..4 {
      if a.head.weight[r, c] != b.head.weight[r, c] { return false }
    }
    if a.head.bias[r] != b.head.bias[r] { return false }
  }
  true
}

fn forward(m: Model, x: [3]f32) -> [2]f32 {
  h = m.enc(x)
  n = m.norm(h)
  m.head(n)
}

fn main() <Console, Alloc> {
  m = make_model()
  ok = memory([]) {
    match safetensors.save("ckpt.safetensors", m) {
      .ok(_) {
        match safetensors.load[Model]("ckpt.safetensors") {
          .ok(loaded) {
            x: [3]f32 = [0.5, -1.5, 2.25]
            y1 = forward(m, x)
            y2 = forward(loaded, x)
            same_model(m, loaded) and y1[0] == y2[0] and y1[1] == y2[1]
          }
          .err(_) { false }
        }
      }
      .err(_) { false }
    }
  }
  print("{ok}")
}
"#;
    assert_eq!(eval_stdout(source), "true\n");
}

/// Written bytes conform to the standard HuggingFace `safetensors` binary
/// layout: 8-byte little-endian `u64` header length, valid UTF-8 JSON header
/// with `"dtype":"F32"`, `"shape"`, `"data_offsets"`, and exact payload size.
fn std_safetensors_binary_format_spec() {
    let source = r#"use std.bits (bit_or)
use std.console (Console, print)
use std.fs (memory, read_all)
use std.int (wrapping_shift_left)
use std.list (freeze, push)
use std.nn.linear (Linear)
use std.nn.norm (LayerNorm)
use std.safetensors
use std.text (from_utf8)

struct Model {
  enc: Linear[3, 4]
  norm: LayerNorm[4]
  head: Linear[4, 2]
}

fn byte_u64(b: Byte) -> u64 { b }

fn main() <Console, Alloc> {
  m = Model(
    enc: Linear(weight: for r, c { 1.0 }, bias: for _ { 0.0 }),
    norm: LayerNorm(gain: for _ { 1.0 }, bias: for _ { 0.0 }),
    head: Linear(weight: for r, c { -0.5 }, bias: for _ { 0.25 }),
  )
  result = memory([]) {
    _ = safetensors.save("model.safetensors", m)
    match read_all("model.safetensors") {
      .ok(bytes) {
        if bytes.size < 8 {
          "TOO_SHORT"
        } else {
          n: u64 = bit_or(
            bit_or(
              bit_or(byte_u64(bytes[0]), wrapping_shift_left(byte_u64(bytes[1]), 8)),
              bit_or(wrapping_shift_left(byte_u64(bytes[2]), 16), wrapping_shift_left(byte_u64(bytes[3]), 24)),
            ),
            bit_or(
              bit_or(wrapping_shift_left(byte_u64(bytes[4]), 32), wrapping_shift_left(byte_u64(bytes[5]), 40)),
              bit_or(wrapping_shift_left(byte_u64(bytes[6]), 48), wrapping_shift_left(byte_u64(bytes[7]), 56)),
            ),
          )
          if n > bytes.size - 8 {
            "BAD_LEN"
          } else {
            end_hdr: Nat = 8 + n
            mut hdr: List[Byte] = []
            loop i in 8..end_hdr {
              push(mut hdr, bytes[i])
            }
            header_text = match from_utf8(freeze(take hdr)) {
              .ok(s) { s }
              .err(_) { "BAD_UTF8" }
            }
            payload_len = bytes.size - end_hdr
            "{payload_len}|{header_text}"
          }
        }
      }
      .err(_) { "READ_ERR" }
    }
  }
  print("{result}")
}
"#;
    let out = eval_stdout(source);
    let trimmed = out.trim_end();
    let (payload_str, header_json) = trimmed
        .split_once('|')
        .expect("output has payload_len|header_json");
    // 4*3 + 4 + 4 + 4 + 2*4 + 2 = 34 f32s = 136 bytes.
    assert_eq!(payload_str, "136", "exact payload byte length");
    assert!(
        header_json.starts_with('{') && header_json.ends_with('}'),
        "header is a JSON object: {header_json}"
    );
    for expected in [
        "\"enc.weight\":{\"dtype\":\"F32\",\"shape\":[4,3],\"data_offsets\":[0,48]}",
        "\"enc.bias\":{\"dtype\":\"F32\",\"shape\":[4],\"data_offsets\":[48,64]}",
        "\"norm.gain\":{\"dtype\":\"F32\",\"shape\":[4],\"data_offsets\":[64,80]}",
        "\"norm.bias\":{\"dtype\":\"F32\",\"shape\":[4],\"data_offsets\":[80,96]}",
        "\"head.weight\":{\"dtype\":\"F32\",\"shape\":[2,4],\"data_offsets\":[96,128]}",
        "\"head.bias\":{\"dtype\":\"F32\",\"shape\":[2],\"data_offsets\":[128,136]}",
    ] {
        assert!(
            header_json.contains(expected),
            "header missing {expected}:\n{header_json}"
        );
    }
}

/// Corrupted headers, truncated payloads, missing tensors, shape mismatches,
/// dtype mismatches, and missing files all return typed `SafetensorsError`
/// without panicking.
fn std_safetensors_error_handling_no_panics() {
    let source = r#"use std.bits (bit_and, shift_right)
use std.console (Console, print)
use std.fs (memory, write_all)
use std.list (push)
use std.nn.linear (Linear)
use std.safetensors
use std.safetensors (SafetensorsError)

struct Small {
  layer: Linear[2, 2]
}

fn make_raw(header: str, payload_bytes: Nat) -> List[Byte] <Alloc> {
  mut buf: List[Byte] = []
  n: u64 = header.size
  push(mut buf, bit_and(n, 255))
  push(mut buf, bit_and(shift_right(n, 8), 255))
  push(mut buf, bit_and(shift_right(n, 16), 255))
  push(mut buf, bit_and(shift_right(n, 24), 255))
  push(mut buf, bit_and(shift_right(n, 32), 255))
  push(mut buf, bit_and(shift_right(n, 40), 255))
  push(mut buf, bit_and(shift_right(n, 48), 255))
  push(mut buf, bit_and(shift_right(n, 56), 255))
  loop i in 0..header.size {
    push(mut buf, header[i])
  }
  loop _ in 0..payload_bytes {
    push(mut buf, 0)
  }
  buf
}

fn tag(r: Result[Small, SafetensorsError]) -> str <Alloc> {
  match r {
    .ok(_) { "ok" }
    .err(e) {
      _ = Fmt.fmt(e)
      match e {
        .io(_) { "io" }
        .invalid_header(_) { "invalid_header" }
        .missing_tensor(_) { "missing_tensor" }
        .shape_mismatch(_) { "shape_mismatch" }
        .dtype_mismatch(_) { "dtype_mismatch" }
        .truncated(_) { "truncated" }
      }
    }
  }
}

fn main() <Console, Alloc> {
  summary = memory([]) {
    // 1. Missing file -> io
    r_io = tag(safetensors.load[Small]("nope.safetensors"))

    // 2. Too small (< 8 bytes) -> truncated
    _ = write_all("tiny.st", [1, 2, 3])
    r_tiny = tag(safetensors.load[Small]("tiny.st"))

    // 3. Corrupted JSON header -> invalid_header
    _ = write_all("bad_json.st", make_raw("\{not valid json", 24))
    r_bad_json = tag(safetensors.load[Small]("bad_json.st"))

    // 4. Truncated payload -> truncated
    _ = write_all(
      "trunc.st",
      make_raw(
        "\{\"layer.weight\":\{\"dtype\":\"F32\",\"shape\":[2,2],\"data_offsets\":[0,16]\},\"layer.bias\":\{\"dtype\":\"F32\",\"shape\":[2],\"data_offsets\":[16,24]\}\}",
        10,
      ),
    )
    r_trunc = tag(safetensors.load[Small]("trunc.st"))

    // 5. Missing tensor -> missing_tensor
    _ = write_all(
      "missing.st",
      make_raw(
        "\{\"layer.weight\":\{\"dtype\":\"F32\",\"shape\":[2,2],\"data_offsets\":[0,16]\}\}",
        16,
      ),
    )
    r_missing = tag(safetensors.load[Small]("missing.st"))

    // 6. Shape mismatch -> shape_mismatch
    _ = write_all(
      "shape.st",
      make_raw(
        "\{\"layer.weight\":\{\"dtype\":\"F32\",\"shape\":[4,1],\"data_offsets\":[0,16]\},\"layer.bias\":\{\"dtype\":\"F32\",\"shape\":[2],\"data_offsets\":[16,24]\}\}",
        24,
      ),
    )
    r_shape = tag(safetensors.load[Small]("shape.st"))

    // 7. Dtype mismatch -> dtype_mismatch
    _ = write_all(
      "dtype.st",
      make_raw(
        "\{\"layer.weight\":\{\"dtype\":\"F16\",\"shape\":[2,2],\"data_offsets\":[0,8]\},\"layer.bias\":\{\"dtype\":\"F32\",\"shape\":[2],\"data_offsets\":[8,16]\}\}",
        16,
      ),
    )
    r_dtype = tag(safetensors.load[Small]("dtype.st"))

    "{r_io},{r_tiny},{r_bad_json},{r_trunc},{r_missing},{r_shape},{r_dtype}"
  }
  print("{summary}")
}
"#;
    assert_eq!(
        eval_stdout(source),
        "io,truncated,invalid_header,truncated,missing_tensor,shape_mismatch,dtype_mismatch\n"
    );
}

/// `iter.chunks[b]` composes in `|>` pipelines, yields fixed-size `[b]T`
/// arrays, drops incomplete trailing chunks, and supports `iter.limit`.
fn std_iter_chunks_pipeline() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_mul)
use std.iter

fn main() <Console, Alloc> {
  xs: List[i64] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
  batches: List[[4]i64] = xs[..]
    |> iter.map { x -> wrapping_mul(x, 2) }
    |> iter.chunks[4]()
    |> iter.collect()

  short_list: List[i64] = [1, 2, 3]
  empty_batches: List[[4]i64] = short_list[..]
    |> iter.chunks[4]()
    |> iter.collect()

  singles: List[[1]i64] = short_list[..]
    |> iter.chunks[1]()
    |> iter.collect()

  limited: List[[4]i64] = xs[..]
    |> iter.chunks[4]()
    |> iter.limit(1)
    |> iter.collect()

  ok = batches.size == 2 and batches[0][0] == 2 and batches[0][3] == 8 and batches[1][0] == 10 and batches[1][3] == 16 and empty_batches.size == 0 and singles.size == 3 and singles[0][0] == 1 and singles[2][0] == 3 and limited.size == 1 and limited[0][0] == 1
  print("{ok}")
}
"#;
    assert_eq!(eval_stdout(source), "true\n");
}

/// `iter.shuffle` composes in `|>` pipelines, yields a valid permutation of
/// every element exactly once, is deterministic for a given seed, and differs
/// across different seeds.
fn std_iter_shuffle_pipeline() {
    let source = r#"use std.console (Console, print)
use std.iter
use std.random (seeded)

fn is_permutation_0_to_11(xs: List[Nat]) -> bool {
  if xs.size != 12 { return false }
  loop target in 0..12 {
    mut count: Nat = 0
    loop i in 0..xs.size {
      if xs[i] == target and count < 12 {
        count = count + 1
      }
    }
    if count != 1 { return false }
  }
  true
}

fn lists_equal(a: List[Nat], b: List[Nat]) -> bool {
  if a.size != b.size { return false }
  loop i in 0..a.size {
    if a[i] != b[i] { return false }
  }
  true
}

fn main() <Console, Alloc> {
  xs: List[Nat] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
  a = xs[..] |> iter.shuffle(4, seeded(42)) |> iter.collect()
  b = xs[..] |> iter.shuffle(4, seeded(42)) |> iter.collect()
  c = xs[..] |> iter.shuffle(4, seeded(99)) |> iter.collect()

  // Compose shuffle + chunks in a single |> pipeline.
  batches: List[[3]Nat] = xs[..]
    |> iter.shuffle(4, seeded(7))
    |> iter.chunks[3]()
    |> iter.collect()

  // Short-circuiting with limit.
  top3 = xs[..]
    |> iter.shuffle(4, seeded(42))
    |> iter.limit(3)
    |> iter.collect()

  // Empty stream.
  empty: List[Nat] = []
  empty_out = empty[..] |> iter.shuffle(4, seeded(1)) |> iter.collect()

  ok = is_permutation_0_to_11(a) and is_permutation_0_to_11(c) and lists_equal(a, b) and not lists_equal(a, c) and not lists_equal(a, xs) and batches.size == 4 and top3.size == 3 and empty_out.size == 0
  print("{ok}")
}
"#;
    assert_eq!(eval_stdout(source), "true\n");
}
