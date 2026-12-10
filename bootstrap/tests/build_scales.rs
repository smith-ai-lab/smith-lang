//! Every stage of a build does work in proportion to the program. The lexer
//! of `compiler/lexer.smith` is repeated under other function names to 10 and
//! to 100 times its size, as `measure/` builds it, and the stages run over each.
//! What is compared is what each stage allocates, which is the same on every
//! machine and every run, as a time is not, and which grows with the work of a
//! stage as a pass that copies what it has already built does. A walk that
//! looks each thing up in a list it has built allocates nothing more for it, so
//! for the checker the comparisons of definitions and of copies of functions
//! that `smith::work` counts are compared too: a list is searched by comparing
//! the thing with each one in it, and a lookup by hash by comparing it with one.

use smith::scalar::{self, Program};
use smith::target::Target;
use smith::work::{Compared, compared};

use crate::Test;
use crate::counting::{Allocated, allocated};
use crate::repeat;

pub const ONCE: &[Test] = &[
    (
        "every_stage_of_a_build_does_work_in_proportion_to_the_program_as_it_grows_a_hundred_times",
        every_stage_of_a_build_does_work_in_proportion_to_the_program_as_it_grows_a_hundred_times,
    ),
    (
        "many_loops_in_one_function_scale_linearly_in_hoist_and_emit",
        many_loops_in_one_function_scale_linearly_in_hoist_and_emit,
    ),
];

/// How many copies of the lexer's functions each program is of.
const COPIES: [usize; 3] = [1, 10, 100];

/// The most that a stage may allocate for the largest program, as a multiple of
/// what it allocates for the smallest, which `knowledge/compiler/speed.md`
/// says, beside the least the time of a copy may grow to.
const MOST: u64 = 150;

/// What each stage allocates over a program, by the name of the stage, and
/// what the stages that read the source compare.
fn stages(source: &str) -> (Vec<(&'static str, Allocated)>, Compared) {
    let (tokens, lexing) = allocated(|| smith::count_tokens(source.as_bytes()));
    assert!(tokens.is_ok(), "the source lexes");
    let before = compared();
    let (program, front) = allocated(|| smith::lower(source.as_bytes()));
    let after = compared();
    let program: Program = program.expect("the source builds");
    let (program, inline) = allocated(|| scalar::inline(program));
    let (program, trim) = allocated(|| scalar::trim(program));
    let (program, fold) = allocated(|| scalar::fold(program));
    let (program, common) = allocated(|| scalar::common(program));
    let (program, hoist) = allocated(|| scalar::hoist(program));
    let (program, remove) = allocated(|| scalar::remove(program));
    let (_, emit) = allocated(|| Target::ALL[0].emit(&program));
    let comparisons = Compared {
        items: after.items - before.items,
        instances: after.instances - before.instances,
    };
    let stages = vec![
        ("lex", lexing),
        ("lex, parse, check, and lower", front),
        ("inline", inline),
        ("trim", trim),
        ("fold", fold),
        ("common", common),
        ("hoist", hoist),
        ("remove", remove),
        ("emit", emit),
    ];
    (stages, comparisons)
}

/// The functions that `bump` reaches and the lexer's types, repeated: a
/// part of the lexer small enough that three sizes of it are built well within
/// the time of a test. `measure/` builds the whole of it.
fn program(copies: usize) -> String {
    let file = include_str!("../../compiler/lexer.smith");
    repeat::repeated(
        repeat::lexer(file),
        copies,
        "bump",
        "bump(Lexer(src: ['a', '\\n'], at: 0, pos: Pos(line: 1, col: 1), tokens: [],\n               errors: [], line_has_token: false)).at",
    )
}

/// At a hundred times the size, no stage allocates more than a hundred and
/// fifty times what it allocates at one, and each copy added between ten and a
/// hundred costs a stage no more than half as much again as each copy added
/// between one and ten, so that a cost that grows with the whole program shows
/// at once and not only past the limit. The comparisons of definitions and of
/// copies that checking makes are held to the second limit alone: at one copy
/// there are too few of them for a multiple of them to say anything.
fn every_stage_of_a_build_does_work_in_proportion_to_the_program_as_it_grows_a_hundred_times() {
    let sizes: Vec<_> = COPIES.iter().map(|&n| stages(&program(n))).collect();
    for (i, (stage, _)) in sizes[0].0.iter().enumerate() {
        let [one, ten, hundred] = [0, 1, 2].map(|s| sizes[s].0[i].1);
        for (what, a, b, c) in [
            ("times", one.calls, ten.calls, hundred.calls),
            ("bytes", one.bytes, ten.bytes, hundred.bytes),
        ] {
            assert!(
                c <= MOST * a,
                "{stage} asks to allocate {what}: {a}, {b}, {c} for 1, 10, 100 copies"
            );
        }
        // The cost of a copy added, in thousandths so that it is a whole number.
        // Bytes are not compared so, as a list that doubles when it is full
        // allocates twice as much for a size just past a power of two.
        if hundred.calls > one.calls {
            let early = 1000 * ten.calls.saturating_sub(one.calls) / 9;
            let late = 1000 * hundred.calls.saturating_sub(ten.calls) / 90;
            assert!(
                2 * late <= 3 * early,
                "{stage} asks to allocate {} times for 1, {} for 10, {} for 100 copies",
                one.calls,
                ten.calls,
                hundred.calls
            );
        }
    }
    for (what, count) in [
        ("definitions", (|c: Compared| c.items) as fn(Compared) -> u64),
        ("copies of functions", |c: Compared| c.instances),
    ] {
        let [one, ten, hundred] = [0, 1, 2].map(|s| count(sizes[s].1));
        assert!(
            2 * 1000 * (hundred - ten) / 90 <= 3 * 1000 * (ten - one) / 9,
            "checking compares {what} {one} times for 1, {ten} for 10, {hundred} for 100 copies"
        );
    }
}

/// A single function containing `n` sequential counted early-exit byte loops,
/// exercising both `hoist` (including `strength_reduce`) and `emit` (including
/// `scalar::unroll`) as loop count grows inside one function.
fn many_loops_program(n: usize) -> String {
    let mut s = String::from(
        "use std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  xs: List[Byte] = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h']\n  mut last: Nat = 0\n",
    );
    for _ in 0..n {
        s.push_str("  loop i in 0..xs.size {\n    if xs[i] == 'g' {\n      last = i\n      break\n    }\n  }\n");
    }
    s.push_str("  print(\"{last}\")\n}\n");
    s
}

/// When one function grows from 1 to 10 to 100 sequential counted loops,
/// `hoist`, `remove`, and `emit` (which runs `scalar::unroll`) keep their
/// per-loop allocation cost linear rather than O(loops * |function|).
fn many_loops_in_one_function_scale_linearly_in_hoist_and_emit() {
    let sizes: Vec<_> = COPIES
        .iter()
        .map(|&n| {
            let source = many_loops_program(n);
            let program = smith::lower(source.as_bytes()).expect("many_loops builds");
            let program = scalar::inline(scalar::tail(program));
            let program = scalar::trim(program);
            let program = scalar::thread(program);
            let program = scalar::fold(program);
            let program = scalar::common(program);
            let (program, hoist) = allocated(|| scalar::hoist(program));
            let (program, remove) = allocated(|| scalar::remove(program));
            let (_, emit) = allocated(|| Target::ALL[0].emit(&program));
            [("hoist", hoist), ("remove", remove), ("emit", emit)]
        })
        .collect();
    for (i, &(stage, _)) in sizes[0].iter().enumerate() {
        let [one, ten, hundred] = [0, 1, 2].map(|s| sizes[s][i].1);
        for (what, a, b, c) in [
            ("times", one.calls, ten.calls, hundred.calls),
            ("bytes", one.bytes, ten.bytes, hundred.bytes),
        ] {
            assert!(
                c <= MOST * a,
                "many_loops {stage} asks to allocate {what}: {a}, {b}, {c} for 1, 10, 100 loops"
            );
        }
        if hundred.calls > one.calls {
            let early = 1000 * ten.calls.saturating_sub(one.calls) / 9;
            let late = 1000 * hundred.calls.saturating_sub(ten.calls) / 90;
            assert!(
                2 * late <= 3 * early,
                "many_loops {stage} asks to allocate {} times for 1, {} for 10, {} for 100 loops",
                one.calls,
                ten.calls,
                hundred.calls
            );
        }
    }
}
