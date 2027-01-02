//! Binary boundary round-trip parity gate for the four compiler crates:
//! `smith-syntax -> smith-check -> smith-scalar -> smith-target`.
//!
//! Proves that serializing and deserializing the AST (`ast_codec`) and the
//! scalar IR (`scalar_codec`) across every stage boundary produces
//! byte-for-byte identical output across `Target::ALL`, and that malformed or
//! truncated boundary payloads are rejected cleanly without panicking.

use smith::target::Target;
use smith::{
    ast_codec, check_ast_bytes, compile, compile_component, compile_component_via_boundaries,
    emit_scalar_bytes, lower, optimize_scalar_bytes, parse_ast_bytes, scalar, scalar_codec,
};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "boundary_parity_ast_round_trip_matches_direct_across_all_targets",
        ast_boundary_round_trip_matches_direct_across_all_targets,
    ),
    (
        "boundary_parity_scalar_round_trip_matches_direct_across_all_targets",
        scalar_boundary_round_trip_matches_direct_across_all_targets,
    ),
    (
        "boundary_parity_full_four_stage_pipeline_matches_direct_across_all_targets",
        full_four_stage_boundary_pipeline_matches_direct_across_all_targets,
    ),
    (
        "boundary_parity_component_round_trip_matches_direct",
        component_boundary_round_trip_matches_direct,
    ),
    (
        "boundary_parity_malformed_and_truncated_bytes_rejected_cleanly",
        malformed_and_truncated_boundary_bytes_rejected_cleanly,
    ),
];

const CORPUS: &[(&str, &str)] = &[
    (
        "contracts_ranges_and_loops",
        r#"use std.console (Console, print)

fn sum_to(n: 0..50) -> u64 {
    mut acc: u64 = 0
    loop i in 0..n {
        if acc < 1000000 {
            acc = acc + i
        }
    }
    acc
}

fn add_bounded(a: u32, b: u32) -> u32
    requires a < 1000
    requires b < 1000
{
    a + b
}

fn main() <Console, Alloc> {
    print("{sum_to(10)} {add_bounded(17, 25)}")
}
"#,
    ),
    (
        "structs_enums_and_generics",
        r#"use std.console (Console, print)

struct Pair[T] {
    left: T
    right: T
}

enum Shape {
    point
    rect: (u32, u32)
}

fn area(s: Shape) -> u32 {
    match s {
        .point { 1 }
        .rect((w, h)) {
            if w < 1000 and h < 1000 { w * h } else { 0 }
        }
    }
}

fn swap[T: Copy](p: Pair[T]) -> (T, T) {
    (p.right, p.left)
}

fn main() <Console, Alloc> {
    p: Pair[u32] = Pair(left: 3, right: 7)
    (a, b) = swap(p)
    print("{a} {b} {area(.rect((4, 5)))}")
}
"#,
    ),
    (
        "lists_and_strings",
        r#"use std.console (Console, print)
use std.list (push, freeze)

fn main() <Alloc, Console> {
    mut xs: List[u32] = [1, 2, 3]
    push(mut xs, 4)
    s = freeze(take xs)
    mut total: u64 = 0
    loop v in s {
        if total < 100000 {
            total = total + v
        }
    }
    print("sum={total} len={s.size}")
}
"#,
    ),
    (
        "effects_and_handlers",
        r#"use std.console (Console, print)

effect counter {
    fn bump(n: u32) -> u32
}

fn counting[T](body: fn() -> T <counter>) -> T {
    mut total: u32 = 0
    counter(
        bump: fn(n) {
            cur = total
            if cur < 1000 and n < 1000 {
                total = cur + n
            }
            total
        },
        body: body,
    )
}

fn work() -> u32 <counter> {
    a = bump(2)
    b = bump(3)
    if a < 100 and b < 100 { a + b } else { 0 }
}

fn run() -> u32 {
    with counting()
    work()
}

fn main() <Console, Alloc> {
    print("{run()}")
}
"#,
    ),
    (
        "floats_and_closures",
        r#"use std.console (Console, print)

fn apply_twice(x: f64, f: fn(f64) -> f64) -> f64 {
    f(f(x))
}

fn main() <Console, Alloc> {
    scale: f64 = 2.5
    res = apply_twice(1.5) { v -> v * scale + 1.0 }
    print("{res}")
}
"#,
    ),
];

const COMPONENT_SOURCE: &str = r#"effect logger {
    fn log(code: u32) -> u32
}

pub fn double_and_log(x: u32) -> u32 <logger> {
    logged = log(x)
    if logged < 1000000 { logged + logged } else { logged }
}

pub fn add_pair(a: u32, b: u32) -> u32 {
    if a < 1000000 and b < 1000000 { a + b } else { 0 }
}
"#;

fn ast_boundary_round_trip_matches_direct_across_all_targets() {
    for &(name, src) in CORPUS {
        let bytes = src.as_bytes();
        let ast_bytes = parse_ast_bytes(bytes)
            .unwrap_or_else(|e| panic!("{name}: parse_ast_bytes failed: {e:?}"));
        let decoded = ast_codec::decode_file_bytes(&ast_bytes)
            .unwrap_or_else(|| panic!("{name}: decode_file_bytes returned None"));
        let reencoded = ast_codec::encode_file_bytes(&decoded);
        assert_eq!(
            ast_bytes, reencoded,
            "{name}: AST binary encoding must be deterministic across round-trip"
        );

        let raw_scalar_bytes = check_ast_bytes(bytes, &ast_bytes)
            .unwrap_or_else(|e| panic!("{name}: check_ast_bytes failed: {e:?}"));
        let program = scalar_codec::decode_program_bytes(&raw_scalar_bytes)
            .unwrap_or_else(|| panic!("{name}: decode_program_bytes returned None"));
        let optimized = scalar::passes(&program);

        for &target in Target::ALL {
            let direct = compile(bytes, target).unwrap_or_else(|e| {
                panic!("{name} ({}): direct compile failed: {e:?}", target.name())
            });
            let via_ast = if target.is_component() {
                compile_component_via_boundaries(bytes)
                    .unwrap_or_else(|e| {
                        panic!(
                            "{name} ({}): compile_component_via_boundaries failed: {e:?}",
                            target.name()
                        )
                    })
                    .bytes
            } else {
                target.emit(&optimized)
            };
            assert_eq!(
                via_ast,
                direct,
                "{name} ({}): AST boundary round-trip output differed from direct pipeline",
                target.name()
            );
        }
    }
}

fn scalar_boundary_round_trip_matches_direct_across_all_targets() {
    for &(name, src) in CORPUS {
        let bytes = src.as_bytes();
        let direct_program =
            lower(bytes).unwrap_or_else(|e| panic!("{name}: lower failed: {e:?}"));
        let direct_eval = scalar::run(&direct_program);
        let direct_optimized = scalar::passes(&direct_program);

        // Boundary 2a: smith-check -> smith-scalar
        let pre_bytes = scalar_codec::encode_program_bytes(&direct_program);
        let pre_decoded = scalar_codec::decode_program_bytes(&pre_bytes)
            .unwrap_or_else(|| panic!("{name}: pre-pass decode_program_bytes returned None"));
        assert_eq!(
            scalar::check(&pre_decoded),
            Ok(()),
            "{name}: decoded pre-pass scalar::Program must be well-formed"
        );
        assert_eq!(
            scalar::run(&pre_decoded),
            direct_eval,
            "{name}: decoded pre-pass scalar::Program must evaluate identically"
        );

        // Boundary 2b: smith-scalar -> smith-target
        let optimized = scalar::passes(&pre_decoded);
        let post_bytes = scalar_codec::encode_program_bytes(&optimized);
        let post_decoded = scalar_codec::decode_program_bytes(&post_bytes)
            .unwrap_or_else(|| panic!("{name}: post-pass decode_program_bytes returned None"));
        assert_eq!(
            scalar::check(&post_decoded),
            Ok(()),
            "{name}: decoded post-pass scalar::Program must be well-formed"
        );
        assert_eq!(
            scalar::run(&post_decoded),
            direct_eval,
            "{name}: decoded post-pass scalar::Program must evaluate identically"
        );
        assert_eq!(
            post_bytes,
            scalar_codec::encode_program_bytes(&post_decoded),
            "{name}: scalar binary encoding must be deterministic across round-trip"
        );

        for &target in Target::ALL {
            let via_scalar = target.emit(&post_decoded);
            if target.is_component() {
                let direct_emit = target.emit(&direct_optimized);
                assert_eq!(
                    via_scalar,
                    direct_emit,
                    "{name} ({}): scalar boundary Target::emit differed from direct Target::emit",
                    target.name()
                );
            } else {
                let direct = compile(bytes, target).unwrap_or_else(|e| {
                    panic!("{name} ({}): direct compile failed: {e:?}", target.name())
                });
                assert_eq!(
                    via_scalar,
                    direct,
                    "{name} ({}): scalar boundary round-trip output differed from direct pipeline",
                    target.name()
                );
            }
        }
    }
}

fn full_four_stage_boundary_pipeline_matches_direct_across_all_targets() {
    for &(name, src) in CORPUS {
        let bytes = src.as_bytes();
        let ast_bytes =
            parse_ast_bytes(bytes).unwrap_or_else(|e| panic!("{name}: stage 1 failed: {e:?}"));
        let raw_scalar = check_ast_bytes(bytes, &ast_bytes)
            .unwrap_or_else(|e| panic!("{name}: stage 2 failed: {e:?}"));
        let opt_scalar = optimize_scalar_bytes(&raw_scalar)
            .unwrap_or_else(|| panic!("{name}: stage 3 returned None"));

        for &target in Target::ALL {
            let direct = compile(bytes, target).unwrap_or_else(|e| {
                panic!("{name} ({}): direct compile failed: {e:?}", target.name())
            });
            let via_boundaries = if target.is_component() {
                compile_component_via_boundaries(bytes)
                    .unwrap_or_else(|e| {
                        panic!(
                            "{name} ({}): compile_component_via_boundaries failed: {e:?}",
                            target.name()
                        )
                    })
                    .bytes
            } else {
                emit_scalar_bytes(&opt_scalar, target)
                    .unwrap_or_else(|| panic!("{name} ({}): stage 4 returned None", target.name()))
            };
            assert_eq!(
                via_boundaries,
                direct,
                "{name} ({}): full 4-stage binary boundary pipeline differed from direct compile",
                target.name()
            );
        }
    }
}

fn component_boundary_round_trip_matches_direct() {
    let bytes = COMPONENT_SOURCE.as_bytes();
    let direct = compile_component(bytes)
        .unwrap_or_else(|e| panic!("direct compile_component failed: {e:?}"));
    let via_boundaries = compile_component_via_boundaries(bytes)
        .unwrap_or_else(|e| panic!("compile_component_via_boundaries failed: {e:?}"));

    assert_eq!(
        via_boundaries.bytes, direct.bytes,
        "component binary bytes must match across binary stage boundaries"
    );
    assert_eq!(
        via_boundaries.wit, direct.wit,
        "component WIT text must match across binary stage boundaries"
    );
    assert_eq!(
        via_boundaries.core_bytes, direct.core_bytes,
        "embedded core module bytes must match across binary stage boundaries"
    );
}

fn malformed_and_truncated_boundary_bytes_rejected_cleanly() {
    let src = CORPUS[0].1.as_bytes();
    let ast_bytes = parse_ast_bytes(src).expect("valid AST bytes");
    let scalar_bytes = check_ast_bytes(src, &ast_bytes).expect("valid scalar bytes");

    // Empty inputs.
    assert!(ast_codec::decode_file_bytes(&[]).is_none());
    assert!(ast_codec::decode_impl_bytes(&[]).is_none());
    assert!(ast_codec::decode_user_module(&[], 0).is_none());
    assert!(ast_codec::decode_std_disk(&[]).is_none());
    assert!(ast_codec::decode_prelude_disk(&[]).is_none());
    assert!(scalar_codec::decode_program_bytes(&[]).is_none());
    assert!(scalar_codec::decode_errors(&[]).is_none());
    assert!(check_ast_bytes(src, &[]).is_err());
    assert!(optimize_scalar_bytes(&[]).is_none());
    for &target in Target::ALL {
        assert!(emit_scalar_bytes(&[], target).is_none());
    }

    // Truncated prefixes.
    for cut in [1, ast_bytes.len() / 2, ast_bytes.len() - 1] {
        assert!(
            ast_codec::decode_file_bytes(&ast_bytes[..cut]).is_none(),
            "truncated AST payload at {cut} must be rejected"
        );
        assert!(
            check_ast_bytes(src, &ast_bytes[..cut]).is_err(),
            "check_ast_bytes must reject truncated AST payload at {cut}"
        );
    }
    for cut in [1, scalar_bytes.len() / 2, scalar_bytes.len() - 1] {
        assert!(
            scalar_codec::decode_program_bytes(&scalar_bytes[..cut]).is_none(),
            "truncated scalar payload at {cut} must be rejected"
        );
        assert!(
            optimize_scalar_bytes(&scalar_bytes[..cut]).is_none(),
            "optimize_scalar_bytes must reject truncated scalar payload at {cut}"
        );
    }

    // Trailing garbage byte.
    let mut ast_extra = ast_bytes.clone();
    ast_extra.push(0x42);
    assert!(ast_codec::decode_file_bytes(&ast_extra).is_none());

    let mut scalar_extra = scalar_bytes.clone();
    scalar_extra.push(0x42);
    assert!(scalar_codec::decode_program_bytes(&scalar_extra).is_none());

    // Corrupted / invalid tag / overlong varint payloads.
    let garbage_cases: &[&[u8]] = &[
        &[0xFF; 16],
        &[0x80; 12],
        &[0x01, 0xFF, 0xFE, 0xFD],
        b"not a binary codec payload",
    ];
    for &bad in garbage_cases {
        assert!(ast_codec::decode_file_bytes(bad).is_none());
        assert!(scalar_codec::decode_program_bytes(bad).is_none());
        assert!(scalar_codec::decode_errors(bad).is_none());
        assert!(optimize_scalar_bytes(bad).is_none());
    }
}
