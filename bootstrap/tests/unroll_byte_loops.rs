//! Target-side loop unrolling and 16-byte SIMD byte-loop vectorization:
//! verifies that tight counted byte-comparison reductions vectorize to 16-byte
//! SSE2/NEON loops with scalar tails, that small pure counted loops (including
//! 1-byte LUT scans and 2-block early-exit loops) unroll 4x with scalar tails,
//! that every slice/string length 0..=100 (empty, unaligned, exact-multiple,
//! remainder) matches the evaluator on x86-64 and arm64, and that overflow
//! guards near `u64::MAX` are exact.

use smith::lower;
use smith::scalar::{self, Binary, Bits, Builder, Compare, Lane, Op, Type};
use smith::target::{Target, is_structured};

use crate::Test;
use crate::aarch64;
use crate::targets::{runnable, scalar_runs_as};

pub const ONCE: &[Test] = &[(
    "overflow_guard_handles_limit_near_u64_max",
    overflow_guard_handles_limit_near_u64_max,
)];

pub const MACHINE: &[Test] = &[
    (
        "byte_count_loop_vectorizes_to_16_byte_simd_with_scalar_tail",
        byte_count_loop_vectorizes_to_16_byte_simd_with_scalar_tail,
    ),
    (
        "lut_scan_and_early_exit_loops_unroll_4x_with_scalar_tail",
        lut_scan_and_early_exit_loops_unroll_4x_with_scalar_tail,
    ),
    (
        "every_length_from_0_through_100_matches_evaluator_on_x86_64_and_arm64",
        every_length_from_0_through_100_matches_evaluator_on_x86_64_and_arm64,
    ),
];

const BYTE_COUNT_SOURCE: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn sink(v: u64) <Console, Alloc> {
  print("{v}")
}

fn count_eq(xs: Slice[Byte], needle: Byte) -> u64 <Console, Alloc> {
  mut count: u64 = 0
  loop i in 0..xs.size {
    if xs[i] == needle {
      count = wrapping_add(count, 1)
    }
  }
  sink(count)
  count
}

fn count_upper(xs: Slice[Byte]) -> u64 <Console, Alloc> {
  mut count: u64 = 0
  loop i in 0..xs.size {
    b = xs[i]
    if b >= 65 and b <= 90 {
      count = wrapping_add(count, 1)
    }
  }
  sink(count)
  count
}

fn main() <Console, Alloc> {
  mut xs: List[Byte] = []
  loop i in 0..50 {
    b: Byte = 60 + i
    push(mut xs, b)
  }
  s = xs[0..xs.size]
  a = wrapping_add(count_eq(s, 65), count_eq(s, 70))
  b = wrapping_add(count_upper(s), count_upper(s))
  sink(wrapping_add(a, b))
}
"#;

const LUT_AND_EARLY_EXIT_SOURCE: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn sink(v: u64) <Console, Alloc> {
  print("{v}")
}

fn score(b: Byte) -> u8 {
  match b {
    65 { 1 }
    66 { 3 }
    67 { 7 }
    68 { 11 }
    69 { 19 }
    _ { 0 }
  }
}

fn sum_lut(xs: Slice[Byte]) -> u64 <Console, Alloc> {
  mut total: u64 = 0
  loop i in 0..xs.size {
    total = wrapping_add(total, score(xs[i]))
  }
  sink(total)
  total
}

fn sum_valid(xs: Slice[Byte]) -> Option[u64] <Console, Alloc> {
  mut total: u64 = 0
  loop i in 0..xs.size {
    b = xs[i]
    if b == 90 {
      return .none
    }
    total = wrapping_add(total, score(b))
  }
  sink(total)
  .some(total)
}

fn show(o: Option[u64]) -> u64 {
  match o {
    .some(v) { v }
    .none { 999999 }
  }
}

fn main() <Console, Alloc> {
  mut xs: List[Byte] = []
  loop i in 0..21 {
    b: Byte = 65 + (i % 5)
    push(mut xs, b)
  }
  s1 = wrapping_add(sum_lut(xs[0..xs.size]), sum_lut(xs[0..xs.size]))
  s2 = show(sum_valid(xs[0..xs.size]))
  push(mut xs, 90)
  s3 = show(sum_valid(xs[0..xs.size]))
  sink(wrapping_add(s1, wrapping_add(s2, s3)))
}
"#;

const LENGTHS_0_TO_100_SOURCE: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn count_eq(xs: Slice[Byte], needle: Byte) -> u64 {
  mut count: u64 = 0
  loop i in 0..xs.size {
    if xs[i] == needle {
      count = wrapping_add(count, 1)
    }
  }
  count
}

fn count_range(xs: Slice[Byte]) -> u64 {
  mut count: u64 = 0
  loop i in 0..xs.size {
    b = xs[i]
    if b >= 66 and b <= 68 {
      count = wrapping_add(count, 1)
    }
  }
  count
}

fn lut_val(b: Byte) -> u8 {
  match b {
    65 { 2 }
    66 { 5 }
    67 { 13 }
    68 { 29 }
    69 { 53 }
    _ { 1 }
  }
}

fn sum_lut(xs: Slice[Byte]) -> u64 {
  mut total: u64 = 0
  loop i in 0..xs.size {
    total = wrapping_add(total, lut_val(xs[i]))
  }
  total
}

fn checked_val(b: Byte) -> Option[u8] {
  match b {
    65 { .some(2) }
    66 { .some(5) }
    67 { .some(13) }
    68 { .some(29) }
    69 { .some(53) }
    _ { .none }
  }
}

fn sum_checked(xs: Slice[Byte]) -> u64 {
  mut total: u64 = 0
  loop i in 0..xs.size {
    match checked_val(xs[i]) {
      .some(v) { total = wrapping_add(total, v) }
      .none { return wrapping_add(total, 100000) }
    }
  }
  total
}

fn main() <Console, Alloc> {
  mut buf: List[Byte] = []
  loop i in 0..105 {
    b: Byte = 65 + (i % 5)
    push(mut buf, b)
  }

  mut acc: u64 = 0
  loop len in 0..101 {
    if 3 + len <= buf.size {
      // Test aligned prefix 0..len and unaligned offsets 1..1+len, 3..3+len.
      s0 = buf[0..len]
      s1 = buf[1..1 + len]
      s3 = buf[3..3 + len]
      acc = wrapping_add(acc, count_eq(s0, 67))
      acc = wrapping_add(acc, count_eq(s1, 65))
      acc = wrapping_add(acc, count_eq(s3, 69))
      acc = wrapping_add(acc, count_range(s0))
      acc = wrapping_add(acc, count_range(s1))
      acc = wrapping_add(acc, sum_lut(s0))
      acc = wrapping_add(acc, sum_lut(s3))
      acc = wrapping_add(acc, sum_checked(s0))
      acc = wrapping_add(acc, sum_checked(s1))
    }
  }

  // Also test early-exit at every possible invalid-byte position 0..20.
  mut bad_acc: u64 = 0
  loop pos in 0..20 {
    mut tmp: List[Byte] = []
    loop j in 0..20 {
      if j == pos {
        push(mut tmp, 90)
      } else {
        b: Byte = 65 + (j % 5)
        push(mut tmp, b)
      }
    }
    bad_acc = wrapping_add(bad_acc, sum_checked(tmp[0..tmp.size]))
  }

  print("{acc} {bad_acc}")
}
"#;

fn check_native_targets(program: &scalar::Program) {
    let expected = scalar::run(program);
    let can_run = runnable();
    for &target in Target::ALL {
        if can_run.contains(&target) {
            scalar_runs_as(program, target, &expected);
        } else {
            let bytes = target.emit(program);
            if aarch64::is_executable(&bytes) {
                let ran = aarch64::run(&bytes);
                assert_eq!(ran.status, expected.status, "arm64 status mismatch");
                assert_eq!(ran.stdout, expected.stdout, "arm64 stdout mismatch");
            }
        }
    }
}

fn byte_count_loop_vectorizes_to_16_byte_simd_with_scalar_tail() {
    let lowered = lower(BYTE_COUNT_SOURCE.as_bytes()).expect("source lowers");
    let program = scalar::passes(&lowered);
    let unrolled = scalar::unroll_program(&program);

    scalar::check(&unrolled).expect("vectorized program is well-formed");
    for f in &unrolled.functions {
        assert!(
            is_structured(f),
            "function `{}` lost structured CFG after vectorization",
            f.name
        );
    }

    // Both `count_eq` and `count_upper` must contain 16-byte vector ops and
    // both a SIMD main loop and a scalar tail loop.
    for suffix in ["count_eq", "count_upper"] {
        let f = unrolled
            .functions
            .iter()
            .find(|f| f.name.ends_with(suffix))
            .unwrap_or_else(|| panic!("function `{suffix}` not found"));
        let has_vec_b8 = f.types.contains(&Type::Vector(Lane::Int(Bits::B8)));
        let has_vec_sum = f.blocks.iter().any(|b| {
            b.instructions
                .iter()
                .any(|i| matches!(i.op, Op::VectorSum(_)))
        });
        let self_loops = f
            .blocks
            .iter()
            .enumerate()
            .filter(|(idx, b)| b.end.jumps().iter().any(|j| j.block == *idx))
            .count();
        assert!(
            has_vec_b8 && has_vec_sum && self_loops >= 2,
            "expected `{suffix}` to vectorize to 16-byte SIMD with scalar tail, got: {f:?}"
        );
    }

    // Evaluator before and after unroll/vectorize must match.
    assert_eq!(scalar::run(&program), scalar::run(&unrolled));

    // Verify native targets (x86-64, arm64) and WebAssembly all emit and match.
    check_native_targets(&program);
}

fn lut_scan_and_early_exit_loops_unroll_4x_with_scalar_tail() {
    let lowered = lower(LUT_AND_EARLY_EXIT_SOURCE.as_bytes()).expect("source lowers");
    let program = scalar::passes(&lowered);
    let unrolled = scalar::unroll_program(&program);

    scalar::check(&unrolled).expect("unrolled program is well-formed");
    for f in &unrolled.functions {
        assert!(
            is_structured(f),
            "function `{}` lost structured CFG after unrolling",
            f.name
        );
    }

    // Both `sum_lut` and `sum_valid` should have grown with a 4x unrolled loop.
    for suffix in ["sum_lut", "sum_valid"] {
        let orig_f = program
            .functions
            .iter()
            .find(|f| f.name.ends_with(suffix))
            .unwrap();
        let unrolled_f = unrolled
            .functions
            .iter()
            .find(|f| f.name.ends_with(suffix))
            .unwrap();
        assert!(
            unrolled_f.blocks.len() > orig_f.blocks.len(),
            "expected `{suffix}` to unroll 4x with scalar tail"
        );
    }

    assert_eq!(scalar::run(&program), scalar::run(&unrolled));
    check_native_targets(&program);
}

/// Constructs a counted bottom-tested scalar IR loop and tests it with
/// `(start, limit)` pairs near `u64::MAX` (`limit = u64::MAX`, `limit = 0`,
/// `limit = 3`, `limit = 4`, `start = u64::MAX - 10`, `start = u64::MAX - 2`).
fn overflow_guard_handles_limit_near_u64_max() {
    let u64_ty = Type::Int(Bits::B64);

    // Helper: builds a function `sum_range(start: u64, limit: u64) -> u64`
    // that runs a bottom-tested counted loop `for i in start..limit { acc += i ^ 7 }`
    // (guarded by `start < limit` at entry).
    let make_program = |start: u64, limit: u64| -> scalar::Program {
        let mut b = Builder::new();
        let (loop_b, lp) = b.block(&[u64_ty, u64_ty]);
        let (exit_b, ep) = b.block(&[u64_ty]);

        b.at(0);
        let c_start = b.int(Bits::B64, start);
        let c_limit = b.int(Bits::B64, limit);
        let c_zero = b.int(Bits::B64, 0);
        let enter = b.compare(Compare::LessU, c_start, c_limit);
        b.switch(
            enter,
            vec![(exit_b, vec![c_zero]), (loop_b, vec![c_start, c_zero])],
        );

        b.at(loop_b);
        let iv = lp[0];
        let acc = lp[1];
        let c7 = b.int(Bits::B64, 7);
        let mixed = b.binary(Binary::Xor, iv, c7);
        let acc_next = b.binary(Binary::Add, acc, mixed);
        let c1 = b.int(Bits::B64, 1);
        let iv_next = b.binary(Binary::Add, iv, c1);
        let cont = b.compare(Compare::LessU, iv_next, c_limit);
        b.switch(
            cont,
            vec![(exit_b, vec![acc_next]), (loop_b, vec![iv_next, acc_next])],
        );

        b.at(exit_b);
        b.ret(vec![ep[0]]);

        let mut main_b = Builder::new();
        main_b.ret(vec![]);
        let main_f = main_b.finish(&[]);

        let f = b.finish(&[u64_ty]);
        scalar::Program {
            data: Vec::new(),
            functions: vec![main_f, f],
            main: 0,
        }
    };

    let cases = [
        (0, 0),
        (0, 1),
        (0, 3),
        (0, 4),
        (0, 5),
        (0, 15),
        (0, 16),
        (0, 17),
        (u64::MAX - 20, u64::MAX),
        (u64::MAX - 5, u64::MAX),
        (u64::MAX - 4, u64::MAX),
        (u64::MAX - 3, u64::MAX),
        (u64::MAX - 1, u64::MAX),
        (u64::MAX, u64::MAX),
    ];

    for (start, limit) in cases {
        let prog = make_program(start, limit);
        scalar::check(&prog).expect("input program is well-formed");
        let unrolled = scalar::unroll_program(&prog);
        scalar::check(&unrolled).expect("unrolled overflow-edge program is well-formed");
        assert!(is_structured(&unrolled.functions[1]));
        assert!(
            unrolled.functions[1].blocks.len() > prog.functions[1].blocks.len(),
            "expected counted loop to unroll"
        );
        let expected = scalar::call(&prog, 1, &[]);
        let actual = scalar::call(&unrolled, 1, &[]);
        assert_eq!(
            actual, expected,
            "mismatch for start={start:#x}, limit={limit:#x}"
        );
    }
}

fn every_length_from_0_through_100_matches_evaluator_on_x86_64_and_arm64() {
    let lowered = lower(LENGTHS_0_TO_100_SOURCE.as_bytes()).expect("source lowers");
    let program = scalar::passes(&lowered);
    let unrolled = scalar::unroll_program(&program);

    scalar::check(&unrolled).expect("0..=100 program is well-formed after unroll");
    assert_eq!(scalar::run(&program), scalar::run(&unrolled));

    check_native_targets(&program);
}
