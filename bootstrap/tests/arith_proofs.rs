//! Every fact `arith` decides produces a refutation proof that the kernel
//! checks, and changing any single step in a proof causes the kernel to refuse
//! it.

use std::collections::BTreeMap;

use smith::arith_proofs;
use smith::kernel::arith::{self, End, Formula, Lin, Refutation, Step};

use crate::Test;
use crate::arith::{Condition, condition, linear};
use crate::generate::{self, Gen};
use crate::numbers::{INTS, Int, with_header};

pub const ONCE: &[Test] = &[
    (
        "every_proof_arith_gives_on_generated_programs_is_checked_and_rejects_any_changed_step",
        every_proof_arith_gives_on_generated_programs_is_checked_and_rejects_any_changed_step,
    ),
    (
        "every_kernel_arith_rule_is_exercised_and_rejects_any_changed_step",
        every_kernel_arith_rule_is_exercised_and_rejects_any_changed_step,
    ),
    (
        "every_proof_arith_gives_on_the_lexer_is_checked_and_rejects_any_changed_step",
        every_proof_arith_gives_on_the_lexer_is_checked_and_rejects_any_changed_step,
    ),
    (
        "the_kernel_refuses_fresh_variable_id_overflow_in_define_and_split",
        the_kernel_refuses_fresh_variable_id_overflow_in_define_and_split,
    ),
    (
        "arith_split_proof_elides_unused_split_and_rejects_any_changed_step",
        arith_split_proof_elides_unused_split_and_rejects_any_changed_step,
    ),
];

/// Verifies that `proof` is accepted by the kernel for `facts => goal` and
/// that every single-step mutation of `proof` is refused by the kernel.
fn check_and_tamper(facts: &[Formula], goal: &Formula, proof: &Refutation) {
    arith::check(facts, goal, proof)
        .unwrap_or_else(|e| panic!("kernel refused valid proof: {e}\nproof: {proof:?}"));
    for (desc, mutated) in single_step_mutations(proof) {
        assert!(
            arith::check(facts, goal, &mutated).is_err(),
            "kernel accepted tampered proof ({desc}):\noriginal: {proof:?}\ntampered: {mutated:?}"
        );
    }
}

/// Produces single-step mutations of `proof`, changing one field of one step
/// or closing rule at a time.
fn single_step_mutations(proof: &Refutation) -> Vec<(&'static str, Refutation)> {
    let mut out = Vec::new();
    for (i, step) in proof.steps.iter().enumerate() {
        let mut with_step = |desc: &'static str, s: Step| {
            let mut copy = proof.clone();
            copy.steps[i] = s;
            out.push((desc, copy));
        };
        match step {
            Step::Combine { a, wa, b, wb } => {
                with_step(
                    "combine zero weight a",
                    Step::Combine {
                        a: *a,
                        wa: 0,
                        b: *b,
                        wb: *wb,
                    },
                );
                with_step(
                    "combine negative weight b",
                    Step::Combine {
                        a: *a,
                        wa: *wa,
                        b: *b,
                        wb: -*wb,
                    },
                );
                if let Some(wa1) = wa.checked_add(1) {
                    with_step(
                        "combine weight a + 1",
                        Step::Combine {
                            a: *a,
                            wa: wa1,
                            b: *b,
                            wb: *wb,
                        },
                    );
                }
                if let Some(wb1) = wb.checked_add(1) {
                    with_step(
                        "combine weight b + 1",
                        Step::Combine {
                            a: *a,
                            wa: *wa,
                            b: *b,
                            wb: wb1,
                        },
                    );
                }
                with_step(
                    "combine out-of-range index a",
                    Step::Combine {
                        a: usize::MAX,
                        wa: *wa,
                        b: *b,
                        wb: *wb,
                    },
                );
            }
            Step::Divide { from, by } => {
                with_step("divide by 1", Step::Divide { from: *from, by: 1 });
                with_step("divide by negative", Step::Divide { from: *from, by: -*by });
                if let Some(by1) = by.checked_add(1) {
                    with_step(
                        "divide by + 1",
                        Step::Divide {
                            from: *from,
                            by: by1,
                        },
                    );
                }
                with_step(
                    "divide out-of-range index",
                    Step::Divide {
                        from: usize::MAX,
                        by: *by,
                    },
                );
            }
            Step::Define { var, expr } => {
                with_step(
                    "define non-fresh var 0",
                    Step::Define {
                        var: 0,
                        expr: expr.clone(),
                    },
                );
                let mut self_ref = expr.clone();
                self_ref.terms.insert(*var, 1);
                with_step(
                    "define self-referential expr",
                    Step::Define {
                        var: *var,
                        expr: self_ref,
                    },
                );
            }
        }
    }
    match &proof.end {
        End::False(id) => {
            let mut copy = proof.clone();
            copy.end = End::False(id.saturating_add(1));
            out.push(("false index + 1", copy));
        }
        End::Or { index, branches } => {
            let mut bad_idx = proof.clone();
            bad_idx.end = End::Or {
                index: usize::MAX,
                branches: branches.clone(),
            };
            out.push(("or out-of-range index", bad_idx));
            if !branches.is_empty() {
                let mut dropped = proof.clone();
                dropped.end = End::Or {
                    index: *index,
                    branches: branches[..branches.len() - 1].to_vec(),
                };
                out.push(("or dropped branch", dropped));
            }
            for (bi, branch) in branches.iter().enumerate() {
                for (desc, mutated_branch) in single_step_mutations(branch) {
                    let mut copy = proof.clone();
                    if let End::Or { branches, .. } = &mut copy.end {
                        branches[bi] = mutated_branch;
                    }
                    out.push((desc, copy));
                }
            }
        }
        End::Split { lin, pos, neg } => {
            // Shifting `lin.constant` by +1 can still yield a mathematically
            // valid excluded-middle proof whenever `pos` has slack or `Divide`
            // absorbs the +1. Changing a variable coefficient or swapping the
            // branches breaks variable cancellation in the kernel.
            let mut bad_lin = lin.clone();
            if let Some((&v, &k)) = bad_lin.terms.iter().next()
                && let Some(k1) = k.checked_add(1)
            {
                if k1 == 0 {
                    bad_lin.terms.remove(&v);
                } else {
                    bad_lin.terms.insert(v, k1);
                }
                let mut copy = proof.clone();
                copy.end = End::Split {
                    lin: bad_lin,
                    pos: pos.clone(),
                    neg: neg.clone(),
                };
                out.push(("split coeff + 1", copy));
            }
            let mut swapped = proof.clone();
            swapped.end = End::Split {
                lin: lin.clone(),
                pos: neg.clone(),
                neg: pos.clone(),
            };
            out.push(("split swapped branches", swapped));
            for (desc, mutated_pos) in single_step_mutations(pos) {
                let mut copy = proof.clone();
                if let End::Split { pos, .. } = &mut copy.end {
                    **pos = mutated_pos;
                }
                out.push((desc, copy));
            }
            for (desc, mutated_neg) in single_step_mutations(neg) {
                let mut copy = proof.clone();
                if let End::Split { neg, .. } = &mut copy.end {
                    **neg = mutated_neg;
                }
                out.push((desc, copy));
            }
        }
    }
    out
}

/// Counts how many times each proof rule appears in `r`.
#[derive(Default)]
struct Rules {
    combine: usize,
    divide: usize,
    define: usize,
    or_elim: usize,
    split: usize,
    false_end: usize,
}

fn count_rules(r: &Refutation, rules: &mut Rules) {
    for step in &r.steps {
        match step {
            Step::Combine { .. } => rules.combine += 1,
            Step::Divide { .. } => rules.divide += 1,
            Step::Define { .. } => rules.define += 1,
        }
    }
    match &r.end {
        End::False(_) => rules.false_end += 1,
        End::Or { branches, .. } => {
            rules.or_elim += 1;
            for b in branches {
                count_rules(b, rules);
            }
        }
        End::Split { pos, neg, .. } => {
            rules.split += 1;
            count_rules(pos, rules);
            count_rules(neg, rules);
        }
    }
}

fn generated_case(g: &mut Gen) -> String {
    let signed: Vec<Int> = INTS.iter().filter(|t| t.signed && t.bits >= 16).copied().collect();
    let ty = *g.pick(&signed);
    let scale = (ty.max() / 16).max(1);
    let (a, b) = (
        (g.below(7) as i128 - 3) * scale,
        (g.below(7) as i128 - 3) * scale,
    );
    let k = *g.pick(&[0, 1, -1, ty.max() / 2, -(ty.max() / 2)]);
    let mut conds: Vec<(Condition, bool)> = Vec::new();
    for _ in 0..1 + g.below(2) {
        conds.push((condition(g, 1, true), g.one_in(2)));
    }
    let sum = linear(a, b, k);
    let mut body = String::from("  if x >= -8 and x <= 8 and y >= -8 and y <= 8 {\n");
    for (c, then) in &conds {
        body.push_str(&format!("if {} {{\n", c.0));
        if !*then {
            body.push_str("0\n} else {\n");
        }
    }
    body.push_str(&format!("{sum}\n"));
    for (_, then) in conds.iter().rev() {
        if *then {
            body.push_str("} else {\n0\n");
        }
        body.push_str("}\n");
    }
    body.push_str("  } else {\n    0\n  }\n");
    let t = ty.name;
    with_header(format!(
        "fn f(x: {t}, y: {t}) -> {t} {{\n{body}}}\n\nfn main() <Console, Alloc> {{\n  print(\"{{f(1, 2)}}\")\n}}\n"
    ))
}

fn every_proof_arith_gives_on_generated_programs_is_checked_and_rejects_any_changed_step() {
    generate::check(564, 25, generated_case, |source| {
        if let Ok(proofs) = arith_proofs(source.as_bytes()) {
            for (facts, goal, proof) in &proofs {
                check_and_tamper(facts, goal, proof);
            }
        }
    });
}

/// Programs crafted to exercise every kernel arithmetic rule: `Combine`,
/// `Divide`, `Define` (Pugh's non-unit equation elimination), `End::Or`, and
/// `End::Split` (dark/gray shadow splinters).
fn every_kernel_arith_rule_is_exercised_and_rejects_any_changed_step() {
    let source = with_header(
        "\
fn divide_rule(x: i32) -> i32 {
  if 2 * x >= 1 and x <= 100 { x - 1 } else { 0 }
}

fn or_rule(x: i32) -> i32 {
  if (x >= 10 and x <= 20) or (x >= 30 and x <= 40) { x - 10 } else { 0 }
}

fn define_rule(x: i32, y: i32) -> i32 {
  if x >= 0 and x <= 10 and y >= 0 and y <= 10 and 2 * x + 3 * y == 1 {
    x + 2147483640
  } else {
    0
  }
}

fn pure_splinter_rule(y: i32, x: i32) -> i32 {
  if y >= 0 and y <= 10 and x >= 1 and x <= 10 and 3 * y >= 7 * x - 6 and 2 * y <= 3 * x - 2 {
    x + 2147483647
  } else {
    0
  }
}

fn main() <Console, Alloc> {
  print(\"{divide_rule(5)} {or_rule(15)} {define_rule(1, 1)} {pure_splinter_rule(1, 1)}\")
}
"
        .to_string(),
    );
    let proofs = arith_proofs(source.as_bytes()).expect("program checks");
    assert!(!proofs.is_empty(), "expected arith proofs");
    let mut rules = Rules::default();
    for (facts, goal, proof) in &proofs {
        count_rules(proof, &mut rules);
        check_and_tamper(facts, goal, proof);
    }
    assert!(rules.combine > 0, "expected Combine rule to be exercised");
    assert!(rules.divide > 0, "expected Divide rule to be exercised");
    assert!(rules.define > 0, "expected Define rule to be exercised");
    assert!(rules.or_elim > 0, "expected Or rule to be exercised");
    assert!(rules.split > 0, "expected Split rule to be exercised");
    assert!(rules.false_end > 0, "expected False end to be exercised");
}

fn every_proof_arith_gives_on_the_lexer_is_checked_and_rejects_any_changed_step() {
    let source = std::fs::read("../compiler/lexer.smith").expect("compiler/lexer.smith");
    let proofs = arith_proofs(&source).expect("compiler/lexer.smith checks");
    assert!(!proofs.is_empty(), "expected arith proofs in lexer.smith");
    for (facts, goal, proof) in &proofs {
        check_and_tamper(facts, goal, proof);
    }
}

/// Regression tests for `usize::MAX` variable ID overflow in `Step::Define`
/// and `End::Split`, ensuring `next_fresh` never wraps around to `0` and
/// allows redefining an existing variable.
fn the_kernel_refuses_fresh_variable_id_overflow_in_define_and_split() {
    // Satisfiable fact: v0 - 1 >= 0 (i.e. v0 >= 1), goal: false (`Or([])`).
    let v0_ge_1 = Formula::Ge(Lin {
        terms: BTreeMap::from([(0, 1)]),
        constant: -1,
    });
    let zero = Lin::default();
    let false_goal = Formula::Or(Vec::new());

    // 1. Direct Define wraparound PoC: Define(usize::MAX, 0) then Define(0, 0)
    //    then Combine(v0 - 1 >= 0, -v0 >= 0) => -1 >= 0.
    let define_poc = Refutation {
        steps: vec![
            Step::Define {
                var: usize::MAX,
                expr: zero.clone(),
            },
            Step::Define {
                var: 0,
                expr: zero.clone(),
            },
            Step::Combine {
                a: 0,
                wa: 1,
                b: 4,
                wb: 1,
            },
        ],
        end: End::False(5),
    };
    assert!(
        arith::check(std::slice::from_ref(&v0_ge_1), &false_goal, &define_poc).is_err(),
        "kernel must refuse Define(usize::MAX) wraparound forgery"
    );

    // 2. End::Split mentioning usize::MAX followed by Step::Define (both before
    //    and after `next_fresh` is initialized).
    let split_max_lin = Lin {
        terms: BTreeMap::from([(usize::MAX, 1)]),
        constant: 0,
    };
    let branch_redefine = Box::new(Refutation {
        steps: vec![
            Step::Define {
                var: 0,
                expr: zero.clone(),
            },
            Step::Combine {
                a: 0,
                wa: 1,
                b: 3,
                wb: 1,
            },
        ],
        end: End::False(4),
    });
    let split_uninit_poc = Refutation {
        steps: Vec::new(),
        end: End::Split {
            lin: split_max_lin.clone(),
            pos: branch_redefine.clone(),
            neg: branch_redefine.clone(),
        },
    };
    assert!(
        arith::check(
            std::slice::from_ref(&v0_ge_1),
            &false_goal,
            &split_uninit_poc
        )
        .is_err(),
        "kernel must refuse Split(usize::MAX) followed by Define when next_fresh is uninitialized"
    );

    let split_init_poc = Refutation {
        steps: vec![Step::Define { var: 1, expr: zero }],
        end: End::Split {
            lin: split_max_lin,
            pos: branch_redefine.clone(),
            neg: branch_redefine,
        },
    };
    assert!(
        arith::check(std::slice::from_ref(&v0_ge_1), &false_goal, &split_init_poc).is_err(),
        "kernel must refuse Split(usize::MAX) when next_fresh is already initialized"
    );
}

/// Regression test pinning the minimized counterexample from
/// `SMITH_SEED=12558008828182573292` (issue #1504): inexact elimination with
/// two non-unit lower bounds where the first split is unused and elided, and
/// the remaining split has slack in its dark-shadow contradiction.
fn arith_split_proof_elides_unused_split_and_rejects_any_changed_step() {
    let source = with_header(
        "\
fn f(x: i32, y: i32) -> i32 {
  if x >= -8 and x <= 8 and y >= -8 and y <= 8 {
    if ((0 <= -7 * x + -13 * y) and (-7 * x + -13 * y <= 28)) and (-9 * x + -7 * y + -4 < -1 * x + 6 * y + -10) {
      402653181 * x + 1
    } else {
      0
    }
  } else {
    0
  }
}

fn main() <Console, Alloc> {
  print(\"{f(1, 2)}\")
}
"
        .to_string(),
    );
    let proofs = arith_proofs(source.as_bytes()).expect("program checks");
    assert!(!proofs.is_empty(), "expected arith proofs");
    let mut rules = Rules::default();
    for (facts, goal, proof) in &proofs {
        count_rules(proof, &mut rules);
        check_and_tamper(facts, goal, proof);
    }
    assert!(rules.split > 0, "expected Split rule to be exercised");
}
