//! An unimported module of `std/` costs a program nothing: `Library::standard`
//! allocates nothing, and checking `hello` against a library with N vs 2N
//! synthetic unused modules performs the exact same work (allocations and
//! steps).

use smith::work::steps;
use smith::{Library, check_with_library, library_text};

use crate::Test;
use crate::counting::allocated;

pub const ONCE: &[Test] = &[
    (
        "standard_library_construction_allocates_nothing",
        standard_library_construction_allocates_nothing,
    ),
    (
        "unimported_library_modules_cost_nothing_for_hello",
        unimported_library_modules_cost_nothing_for_hello,
    ),
    (
        "nested_and_top_level_std_modules_are_looked_up_by_name",
        nested_and_top_level_std_modules_are_looked_up_by_name,
    ),
];

const HELLO: &[u8] = include_bytes!("cases/hello.smith");

fn standard_library_construction_allocates_nothing() {
    let (_lib, alloc) = allocated(Library::standard);
    assert_eq!(
        alloc.calls, 0,
        "Library::standard() must not allocate a Vec of all std/ modules (got {} calls, {} bytes)",
        alloc.calls, alloc.bytes
    );
    assert_eq!(alloc.bytes, 0);
}

fn unimported_library_modules_cost_nothing_for_hello() {
    const N: usize = 64;
    const TWO_N: usize = 128;

    let names: Vec<String> = (0..TWO_N).map(|i| format!("unused_mod_{i}")).collect();
    let body = "pub fn unused_helper(x: Int) -> Int { x + 1 }\n";

    // Build two libraries extending `Library::standard()` with N and 2N
    // synthetic unused modules, without mutating `std/` on disk.
    let mut lib_n = Library::standard();
    for name in &names[..N] {
        lib_n.replace_module(name, body);
    }
    let mut lib_2n = Library::standard();
    for name in &names[..TWO_N] {
        lib_2n.replace_module(name, body);
    }

    // Warm up per-process caches (prelude and std.console) once.
    let warm = check_with_library(HELLO, &Library::standard()).expect("hello checks");
    assert!(warm.is_empty(), "unexpected warnings: {warm:?}");

    let measure = |lib: &Library| {
        let before_steps = steps();
        let (res, alloc) = allocated(|| check_with_library(HELLO, lib));
        let delta_steps = steps() - before_steps;
        let warnings = res.expect("hello checks");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        (alloc, delta_steps)
    };

    let (alloc_std, steps_std) = measure(&Library::standard());
    let (alloc_n, steps_n) = measure(&lib_n);
    let (alloc_2n, steps_2n) = measure(&lib_2n);

    assert_eq!(
        alloc_n, alloc_2n,
        "checking hello with {N} vs {TWO_N} unused library modules must do identical allocations"
    );
    assert_eq!(
        steps_n, steps_2n,
        "checking hello with {N} vs {TWO_N} unused library modules must take identical steps"
    );
    assert_eq!(
        alloc_std, alloc_n,
        "checking hello with extra unused modules must allocate no more than Library::standard()"
    );
    assert_eq!(
        steps_std, steps_n,
        "checking hello with extra unused modules must take no more steps than Library::standard()"
    );
}

fn nested_and_top_level_std_modules_are_looked_up_by_name() {
    assert!(!library_text("console").is_empty());
    assert!(!library_text("nn.attention").is_empty());
    assert!(!library_text("nn.conv").is_empty());
    assert!(!library_text("nn.delta").is_empty());
    assert!(!library_text("nn.evo").is_empty());
    assert!(!library_text("nn.linear").is_empty());
    assert!(!library_text("nn.norm").is_empty());
    assert!(!library_text("nn.pc").is_empty());
    assert!(!library_text("nn.ssm").is_empty());
    assert!(!library_text("nn.swiglu").is_empty());
    assert!(!library_text("nn.titans").is_empty());
    assert!(!library_text("optim.adam").is_empty());
    assert!(!library_text("optim.muon").is_empty());
    assert!(!library_text("optim.sgd").is_empty());
    assert_eq!(library_text("nn.memory"), "");
    assert_eq!(library_text("attention"), "");
    assert_eq!(library_text("pc"), "");
    assert_eq!(library_text("ssm"), "");
    assert_eq!(library_text("evo"), "");
    assert_eq!(library_text("definitely_not_a_std_module"), "");
}
