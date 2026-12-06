//! `Set[T]` of `std.set`: `[]`, `insert(mut s, v) -> bool`, `has(s, v) -> bool`,
//! `s.size`, `s.items`, and `Iterate[Set[T], T]`, checked against a list model
//! in the evaluator and in every executable the machine can run, plus O(1)
//! element comparisons across 10, 1,000, and 100,000 elements.

use smith::lower;
use smith::scalar::{self, Constant, Datum, Instruction, Op, Program, Stream, System, Type};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::{fingerprinting, record, run, runnable, runs_as};

pub const ONCE: &[Test] = &[
    ("set_md_example_works", set_md_example_works),
    (
        "a_set_matches_a_reference_model_for_every_sequence_of_inserts",
        a_set_matches_a_reference_model_for_every_sequence_of_inserts,
    ),
    (
        "a_set_is_a_value_and_refuses_bad_elements_and_field_writes",
        a_set_is_a_value_and_refuses_bad_elements_and_field_writes,
    ),
    (
        "set_insert_hashes_once_and_iterate_allocates_nothing",
        set_insert_hashes_once_and_iterate_allocates_nothing,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "every_executable_agrees_with_the_evaluator_on_sets",
        every_executable_agrees_with_the_evaluator_on_sets,
    ),
    (
        "set_lookup_key_comparisons_do_not_grow_with_set_size",
        set_lookup_key_comparisons_do_not_grow_with_set_size,
    ),
];

const SET_MD_EXAMPLE: &str = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.set (Set, has, insert)

fn seen_names() -> Set[str] <Alloc> {
  mut s: Set[str] = []
  _ = insert(mut s, "ada")
  _ = insert(mut s, "alan")
  _ = insert(mut s, "ada")
  s
}

fn sum_unique(s: Set[Nat]) -> Nat {
  mut total: Nat = 0
  loop v in s {
    total = saturating_add(total, v)
  }
  total
}

fn main() <Console, Alloc> {
  s = seen_names()
  mut nums: Set[Nat] = []
  _ = insert(mut nums, 10)
  _ = insert(mut nums, 20)
  _ = insert(mut nums, 10)
  print("{has(s, "ada")} {has(s, "grace")} {s.size} {s.items} {sum_unique(nums)}")
}
"#;

const SET_MD_SAID: &str = "true false 2 [\"ada\", \"alan\"] 30\n";

fn set_md_example_works() {
    let program = lower(SET_MD_EXAMPLE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), SET_MD_SAID);
}

const WORD_POOL: &[&str] = &[
    "ada", "alan", "grace", "edsger", "barbara", "donald", "leslie", "ken", "dennis", "niklaus",
    "tony", "john", "marvin", "claude", "kurt", "alonzo",
];

#[derive(Debug)]
struct SetCase {
    str_ops: Vec<usize>,
    str_asked: Vec<usize>,
    int_ops: Vec<u64>,
    int_asked: Vec<u64>,
}

fn gen_set_case(g: &mut Gen) -> SetCase {
    let str_len = g.below(16);
    let str_ops = (0..str_len).map(|_| g.below(WORD_POOL.len())).collect();
    let str_asked = (0..4 + g.below(5))
        .map(|_| g.below(WORD_POOL.len()))
        .collect();
    // Up to 16 inserts with distinct keys so growth past cap=8 runs.
    let int_len = g.below(16);
    let int_ops = (0..int_len).map(|_| g.below(14) as u64).collect();
    let int_asked = (0..4 + g.below(5)).map(|_| g.below(18) as u64).collect();
    SetCase {
        str_ops,
        str_asked,
        int_ops,
        int_asked,
    }
}

fn set_case_program_and_expected(case: &SetCase) -> (String, String) {
    let mut src = String::from(
        "use std.console (Console, print)\n\
         use std.list (push)\n\
         use std.set (Set, has, insert)\n\n\
         fn main() <Console, Alloc> {\n  mut ss: Set[str] = []\n",
    );
    let mut str_model: Vec<usize> = Vec::new();
    let mut expected = String::new();
    for (i, &w) in case.str_ops.iter().enumerate() {
        src.push_str(&format!(
            "  sb{i} = insert(mut ss, {:?})\n  print(\"{{sb{i}}}\")\n",
            WORD_POOL[w]
        ));
        if str_model.contains(&w) {
            expected.push_str("false\n");
        } else {
            str_model.push(w);
            expected.push_str("true\n");
        }
    }
    src.push_str(
        "  mut sw: List[str] = []\n  loop x in ss { push(mut sw, x) }\n  print(\"{ss.size} {ss.items} {sw == ss.items}\")\n",
    );
    let str_items: Vec<String> = str_model
        .iter()
        .map(|&w| format!("{:?}", WORD_POOL[w]))
        .collect();
    expected.push_str(&format!("{} [{}] true\n", str_model.len(), str_items.join(", ")));
    for &w in &case.str_asked {
        src.push_str(&format!("  print(\"{{has(ss, {:?})}}\")\n", WORD_POOL[w]));
        expected.push_str(&format!("{}\n", str_model.contains(&w)));
    }

    src.push_str("  mut iset: Set[u64] = []\n");
    let mut int_model: Vec<u64> = Vec::new();
    for (i, &n) in case.int_ops.iter().enumerate() {
        src.push_str(&format!(
            "  ib{i} = insert(mut iset, {n})\n  print(\"{{ib{i}}}\")\n"
        ));
        if int_model.contains(&n) {
            expected.push_str("false\n");
        } else {
            int_model.push(n);
            expected.push_str("true\n");
        }
    }
    src.push_str(
        "  mut iw: List[u64] = []\n  loop x in iset { push(mut iw, x) }\n  print(\"{iset.size} {iset.items} {iw == iset.items}\")\n",
    );
    let int_items: Vec<String> = int_model.iter().map(|n| n.to_string()).collect();
    expected.push_str(&format!("{} [{}] true\n", int_model.len(), int_items.join(", ")));
    for &n in &case.int_asked {
        src.push_str(&format!("  print(\"{{has(iset, {n})}}\")\n"));
        expected.push_str(&format!("{}\n", int_model.contains(&n)));
    }
    src.push_str("}\n");
    (src, expected)
}

fn a_set_matches_a_reference_model_for_every_sequence_of_inserts() {
    generate::check(0x5345_5401, 5, gen_set_case, |c| {
        let (src, expected) = set_case_program_and_expected(c);
        let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        let outcome = scalar::run(&scalar::passes(&program));
        assert_eq!(outcome.status, 0, "status {}\n{src}", outcome.status);
        let got = String::from_utf8_lossy(&outcome.stdout);
        assert_eq!(got, expected, "expected:\n{expected}\ngot:\n{got}\n{src}");
    });
}

fn a_set_is_a_value_and_refuses_bad_elements_and_field_writes() {
    // 1. Element without Eq is refused on insert and has.
    let no_eq_insert = "use std.set (Set, insert)\n\nstruct Plain {\n  x: Byte\n}\nwithout Eq for Plain\n\nfn main() <Alloc> {\n  mut s: Set[Plain] = []\n  _ = insert(mut s, Plain(x: 1))\n}\n";
    let errs = smith::check(no_eq_insert.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Eq`")),
        "expected error naming Eq, got {errs:?}"
    );

    let no_eq_has = "use std.set (Set, has)\n\nstruct Plain {\n  x: Byte\n}\nwithout Eq for Plain\n\nfn f(s: Set[Plain]) -> bool {\n  has(s, Plain(x: 1))\n}\n\nfn main() {\n  _ = f([])\n}\n";
    let errs = smith::check(no_eq_has.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Eq`")),
        "expected error naming Eq, got {errs:?}"
    );

    // 2. Element without Hash is refused on insert and has.
    let no_hash_insert = "use std.set (Set, insert)\n\nstruct Tag {\n  x: Byte\n}\nwithout Hash for Tag\n\nfn main() <Alloc> {\n  mut s: Set[Tag] = []\n  _ = insert(mut s, Tag(x: 1))\n}\n";
    let errs = smith::check(no_hash_insert.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Hash`")),
        "expected error naming Hash, got {errs:?}"
    );

    let no_hash_has = "use std.set (Set, has)\n\nstruct Tag {\n  x: Byte\n}\nwithout Hash for Tag\n\nfn f(s: Set[Tag]) -> bool {\n  has(s, Tag(x: 1))\n}\n\nfn main() {\n  _ = f([])\n}\n";
    let errs = smith::check(no_hash_has.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Hash`")),
        "expected error naming Hash, got {errs:?}"
    );

    // 3. Set has no Copy; moving it and reading the old binding is refused.
    let moved = "use std.console (Console, print)\nuse std.set (Set, insert)\n\nfn main() <Console, Alloc> {\n  mut a: Set[str] = []\n  _ = insert(mut a, \"ada\")\n  mut b = a\n  _ = insert(mut b, \"alan\")\n  print(\"{a.size} {b.size}\")\n}\n";
    assert!(
        smith::check(moved.as_bytes()).is_err(),
        "Set must not be Copy"
    );

    // 4. Passing a lent (non-mut) Set to insert is refused.
    let lent = "use std.set (Set, insert)\n\nfn add(s: Set[str]) <Alloc> {\n  _ = insert(mut s, \"ada\")\n}\n\nfn main() <Alloc> {\n  add([])\n}\n";
    assert!(
        smith::check(lent.as_bytes()).is_err(),
        "insert on lent Set must be refused"
    );

    // 5. Writing pub fields of Set from outside std.set is refused.
    for bad in [
        "use std.set (Set)\n\nfn main() {\n  mut s: Set[str] = []\n  s.size = 1\n}\n",
        "use std.set (Set)\n\nfn main() {\n  mut s: Set[str] = []\n  s.items = []\n}\n",
        "use std.set (Set)\nuse std.list (push)\n\nfn main() <Alloc> {\n  mut s: Set[str] = []\n  push(mut s.items, \"ada\")\n}\n",
    ] {
        let errs = smith::check(bad.as_bytes()).unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains("std.set")),
            "expected error naming std.set, got {errs:?}"
        );
    }

    // 6. Constructing Set with mismatched ctrl/slots/cap is refused.
    let bad_table = "use std.set (Set)\n\nfn main() <Alloc> {\n  _ = Set(size: 0, items: [], ctrl: [0], slots: [], cap: 1)\n}\n";
    assert!(
        smith::check(bad_table.as_bytes()).is_err(),
        "constructing Set with mismatched ctrl/slots/cap must be refused"
    );
}

fn instrument_function_entries(
    mut program: Program,
    predicate: impl Fn(&str) -> bool,
    marker: u8,
) -> (Program, usize) {
    let data_index = program.data.len();
    program.data.push(Datum::from(vec![marker]));
    let mut matched = 0usize;
    for f in &mut program.functions {
        if !predicate(&f.name) || f.blocks.is_empty() {
            continue;
        }
        matched += 1;
        let ptr = scalar::Value(f.types.len());
        f.types.push(Type::Address);
        let one = scalar::Value(f.types.len());
        f.types.push(Type::Int(scalar::Bits::B64));
        let at = f.blocks[0]
            .instructions
            .first()
            .map_or(scalar::Place::NONE, |i| i.at);
        let prefix = vec![
            Instruction {
                results: vec![ptr],
                op: Op::Constant(Constant::Data(data_index)),
                at,
            },
            Instruction {
                results: vec![one],
                op: Op::Constant(Constant::Int(1)),
                at,
            },
            Instruction {
                results: Vec::new(),
                op: Op::System {
                    call: System::Write(Stream::Stdout),
                    args: vec![ptr, one],
                },
                at,
            },
        ];
        f.blocks[0].instructions.splice(0..0, prefix);
    }
    (program, matched)
}

fn set_insert_hashes_once_and_iterate_allocates_nothing() {
    // 1. Single hash per insert and per has (without growth).
    let hash_once = r#"use std.console (Console, print)
use std.set (Set, has, insert)

struct Key {
  id: u64
}

impl Hash[Key] {
  fn hash(value: Key) -> u64 {
    value.id
  }
}

fn main() <Console, Alloc> {
  mut s: Set[Key] = []
  _ = insert(mut s, Key(id: 1))
  print("H")
  a = insert(mut s, Key(id: 2))
  b = insert(mut s, Key(id: 2))
  c = has(s, Key(id: 2))
  d = has(s, Key(id: 9))
  print("\nDONE {a} {b} {c} {d} {s.size}")
}
"#;
    let program = lower(hash_once.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let (instrumented, matched) = instrument_function_entries(
        program,
        |name| name.contains(".hash[") || name.ends_with(".hash") || name == "hash",
        b'h',
    );
    assert!(matched > 0, "expected Key's Hash.hash in lowered program");
    let outcome = scalar::run(&scalar::passes(&instrumented));
    assert_eq!(outcome.status, 0);
    let stdout = String::from_utf8_lossy(&outcome.stdout);
    let after_h = stdout.split_once("H\n").expect("H marker").1;
    let mut lines = after_h.lines();
    assert_eq!(
        lines.next(),
        Some("hhhh"),
        "expected exactly 4 Hash.hash calls for 2 inserts + 2 has calls\n{stdout}"
    );
    assert_eq!(lines.next(), Some("DONE true false true false 2"));

    // 2. Iterating a Set (with break, return, empty set, non-Copy elements)
    //    carries no <Alloc> and allocates 0 additional bytes.
    let build_only = r#"use std.console (Console, print)
use std.set (Set, insert)

fn main() <Console, Alloc> {
  mut s: Set[Nat] = []
  _ = insert(mut s, 10)
  _ = insert(mut s, 20)
  _ = insert(mut s, 30)
  if s.size == 3 { print("ok") } else { print("fail") }
}
"#;
    let build_and_iterate = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.set (Set, insert)

fn sum_all(s: Set[Nat]) -> Nat {
  mut total: Nat = 0
  loop v in s { total = saturating_add(total, v) }
  total
}

fn sum_until(s: Set[Nat], stop: Nat) -> Nat {
  mut total: Nat = 0
  loop v in s {
    if v == stop { break }
    total = saturating_add(total, v)
  }
  total
}

fn contains_val(s: Set[Nat], target: Nat) -> bool {
  loop v in s {
    if v == target { return true }
  }
  false
}

fn main() <Console, Alloc> {
  empty: Set[Nat] = []
  mut s: Set[Nat] = []
  _ = insert(mut s, 10)
  _ = insert(mut s, 20)
  _ = insert(mut s, 30)
  ok = s.size == 3 and sum_all(empty) == 0 and sum_all(s) == 60 and sum_until(s, 30) == 30 and contains_val(s, 20) and not contains_val(s, 99)
  if ok { print("ok") } else { print("fail") }
}
"#;
    let p_build = lower(build_only.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let p_iter = lower(build_and_iterate.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let (out_build, taken_build) = scalar::run_taking(&scalar::passes(&p_build), usize::MAX);
    let (out_iter, taken_iter) = scalar::run_taking(&scalar::passes(&p_iter), usize::MAX);
    assert_eq!(out_build.status, 0);
    assert_eq!(out_iter.status, 0);
    assert_eq!(String::from_utf8_lossy(&out_iter.stdout), "ok\n");
    assert_eq!(
        taken_iter, taken_build,
        "iterating Set allocated extra memory: build={taken_build:?}, iter={taken_iter:?}"
    );
}

fn every_executable_agrees_with_the_evaluator_on_sets() {
    let example_outcome = scalar::Outcome {
        stdout: SET_MD_SAID.as_bytes().to_vec(),
        status: 0,
    };
    for target in runnable() {
        runs_as(SET_MD_EXAMPLE.as_bytes(), target, &example_outcome);
    }
    generate::check(0x5345_5402, 1, gen_set_case, |case| {
        let (src, expected) = set_case_program_and_expected(case);
        let case_outcome = scalar::Outcome {
            stdout: expected.as_bytes().to_vec(),
            status: 0,
        };
        for target in runnable() {
            runs_as(src.as_bytes(), target, &case_outcome);
        }
    });
}

fn instrument_set_has_comparisons(mut program: Program) -> Program {
    let has_id = program
        .functions
        .iter()
        .position(|f| f.name.starts_with("std.set.has") || f.name == "has" || f.name.starts_with("has["))
        .unwrap_or_else(|| {
            let names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
            panic!("std.set.has function not found in {names:?}");
        });
    let find_slot_id = program.functions[has_id]
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .find_map(|inst| match inst.op {
            Op::Call { function, .. } => {
                if program.functions[function].name.contains("find_slot") {
                    Some(function)
                } else {
                    None
                }
            }
            _ => None,
        })
        .expect("find_slot called by std.set.has");

    let mut counted = program.functions[find_slot_id].clone();
    counted.name = format!("{}_counted", counted.name);

    let dot_index = program.data.len();
    program.data.push(Datum::from(vec![b'.']));

    let mut instrumented_calls = 0usize;
    for block in &mut counted.blocks {
        let mut new_insts = Vec::with_capacity(block.instructions.len());
        for inst in block.instructions.drain(..) {
            let is_eq_call = matches!(
                inst.op,
                Op::Call { function, .. }
                    if program.functions[function].name == "eq"
                        || program.functions[function].name.ends_with(".eq")
                        || program.functions[function].name.contains("eq")
            );
            if is_eq_call {
                instrumented_calls += 1;
                let ptr = scalar::Value(counted.types.len());
                counted.types.push(Type::Address);
                new_insts.push(Instruction {
                    results: vec![ptr],
                    op: Op::Constant(Constant::Data(dot_index)),
                    at: inst.at,
                });

                let one = scalar::Value(counted.types.len());
                counted.types.push(Type::Int(scalar::Bits::B64));
                new_insts.push(Instruction {
                    results: vec![one],
                    op: Op::Constant(Constant::Int(1)),
                    at: inst.at,
                });

                new_insts.push(Instruction {
                    results: Vec::new(),
                    op: Op::System {
                        call: System::Write(Stream::Stdout),
                        args: vec![ptr, one],
                    },
                    at: inst.at,
                });
            }
            new_insts.push(inst);
        }
        block.instructions = new_insts;
    }
    assert!(
        instrumented_calls > 0,
        "expected Set find_slot to call eq for Key"
    );

    let counted_id = program.functions.len();
    program.functions.push(counted);

    for block in &mut program.functions[has_id].blocks {
        for inst in &mut block.instructions {
            if let Op::Call { function, .. } = &mut inst.op
                && *function == find_slot_id
            {
                *function = counted_id;
            }
        }
    }
    program
}

/// For sets of 10, 1,000, and 100,000 elements, the mean number of element
/// comparisons in `has` stays below 2.0.
fn set_lookup_key_comparisons_do_not_grow_with_set_size() {
    generate::check(
        0x5345_5403,
        1,
        |g| 1 + (g.below(1_000_000) as u64),
        |&seed| {
            let src = format!(
                r#"use std.bits (bit_xor)
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.set (Set, has, insert)

struct Key {{
  a: u64
  b: u64
}}

fn next_rng(s: u64) -> u64 {{
  wrapping_add(wrapping_mul(s, 6364136223846793005), 1442695040888963407)
}}

fn key_at(seed: u64, i: u64) -> Key {{
  x = next_rng(bit_xor(seed, i))
  y = next_rng(x)
  Key(a: x, b: y)
}}

fn measure(n: u64, seed: u64) <Console, Alloc>
  requires n > 0
{{
  mut s: Set[Key] = []
  loop i in 0..n {{
    _ = insert(mut s, key_at(seed, i))
  }}
  print("START")
  mut hits: u64 = 0
  mut misses: u64 = 0
  step_prime: u64 = 7919
  loop j in 0..100 {{
    j_u64: u64 = j
    idx: u64 = wrapping_mul(j_u64, step_prime) % n
    if has(s, key_at(seed, idx)) {{ hits = wrapping_add(hits, 1) }}
    if not has(s, key_at(seed, wrapping_add(n, j_u64))) {{ misses = wrapping_add(misses, 1) }}
  }}
  print("\nEND {{s.size}} {{hits}} {{misses}}")
}}

fn main() <Console, Alloc> {{
  measure(10, {seed})
  measure(1000, {seed})
  measure(100000, {seed})
}}
"#
            );

            let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
            let instrumented = scalar::passes(&instrument_set_has_comparisons(program));
            let target = runnable()
                .into_iter()
                .next()
                .expect("at least one runnable target");
            let bytes = target.emit(&instrumented);
            record(target, &[&bytes]);
            if fingerprinting() {
                return;
            }
            let outcome = run(&bytes);
            assert_eq!(outcome.status, 0);

            let stdout = String::from_utf8_lossy(&outcome.stdout);
            let expected_sizes = [10u64, 1000, 100000];
            let mut lines = stdout.lines();
            for expected_n in expected_sizes {
                let start = lines.next().expect("START line");
                assert_eq!(start, "START", "unexpected stdout:\n{stdout}");
                let dots = lines.next().expect("dots line");
                assert!(
                    dots.bytes().all(|b| b == b'.'),
                    "expected only comparison dots, got {dots:?}"
                );
                let end = lines.next().expect("END line");
                assert_eq!(
                    end,
                    format!("END {expected_n} 100 100"),
                    "unexpected END line for n={expected_n}"
                );
                let comparisons = dots.len();
                let mean = comparisons as f64 / 200.0;
                assert!(
                    mean < 2.0,
                    "mean element comparisons for n={expected_n} was {mean:.3} ({comparisons} / 200), expected < 2.0"
                );
            }
        },
    );
}
