//! `hole(name)` stands in for code or a proof not yet written. `smith check`
//! and `smith hole` report what each hole needs, a function with a hole is not
//! warned for unneeded effects, other errors and the code after the hole are
//! still checked, and `smith build` and `smith run` refuse any program that
//! holds a hole.

use std::path::Path;
use std::process::{Command, Output};

use smith::target::Target;
use smith::{check, compile, holes};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "clamp_reports_type_effects_and_goal_and_refuses_build_and_run",
        clamp_reports_type_effects_and_goal_and_refuses_build_and_run,
    ),
    (
        "proof_holes_are_accepted_for_parameters_results_and_fields",
        proof_holes_are_accepted_for_parameters_results_and_fields,
    ),
    (
        "code_after_a_hole_keeps_its_type_and_facts_and_reports_other_errors",
        code_after_a_hole_keeps_its_type_and_facts_and_reports_other_errors,
    ),
    (
        "smith_hole_lists_every_hole_in_source_order",
        smith_hole_lists_every_hole_in_source_order,
    ),
    (
        "a_function_with_a_hole_is_not_warned_for_unneeded_effects",
        a_function_with_a_hole_is_not_warned_for_unneeded_effects,
    ),
    (
        "unsettled_holes_in_trait_dispatch_do_not_panic",
        unsettled_holes_in_trait_dispatch_do_not_panic,
    ),
    (
        "return_branches_with_ensures_report_goal_on_tail_holes",
        return_branches_with_ensures_report_goal_on_tail_holes,
    ),
];

fn smith_cli(dir: &Path, args: &[&str]) -> Output {
    crate::clock::output_within(
        Command::new(env!("CARGO_BIN_EXE_smith"))
            .args(args)
            .current_dir(dir),
        true,
    )
    .expect("smith runs")
}

fn clamp_reports_type_effects_and_goal_and_refuses_build_and_run() {
    let source = "\
fn clamp(x: Byte, lo: Byte, hi: Byte) -> r: Byte
  requires lo <= hi
  ensures lo <= r and r <= hi
{
  hole(body)
}

fn main() {
  _ = clamp(5, 0, 10)
}
";
    let reports = check(source.as_bytes()).expect("check accepts a program with a hole");
    assert_eq!(reports.len(), 1, "{reports:?}");
    let report = &reports[0];
    assert!(report.message.contains("body"), "{report:?}");
    assert!(report.message.contains("Byte"), "{report:?}");
    assert!(report.message.contains("no effects"), "{report:?}");
    assert_eq!(
        report.goal.as_deref(),
        Some("`lo <= r and r <= hi`"),
        "{report:?}"
    );

    let hole_reports = holes(source.as_bytes()).expect("holes accepts clamp");
    assert_eq!(hole_reports, reports);

    let err = compile(source.as_bytes(), any()).expect_err("compile refuses a hole");
    assert!(
        err.iter().any(|e| e.message.contains("body")),
        "build refusal must name the hole: {err:?}"
    );

    // Check a function that declares effects reports them on the hole.
    let with_effects = "\
use std.console (Console)

fn work() -> Byte <Console, Alloc> {
  hole(step)
}

fn main() <Console, Alloc> {
  _ = work()
}
";
    let eff_reports = check(with_effects.as_bytes()).expect("check accepts hole with effects");
    assert_eq!(eff_reports.len(), 1, "{eff_reports:?}");
    assert!(eff_reports[0].message.contains("step"), "{eff_reports:?}");
    assert!(eff_reports[0].message.contains("Byte"), "{eff_reports:?}");
    assert!(
        eff_reports[0].message.contains("<Console, Alloc>"),
        "{eff_reports:?}"
    );

    // CLI: smith check, smith hole, smith build, and smith run.
    let dir = crate::cli::folder("hole_clamp");
    std::fs::write(dir.join("clamp.smith"), source).unwrap();

    let checked = smith_cli(&dir, &["check", "clamp.smith"]);
    let check_stderr = String::from_utf8(checked.stderr).unwrap();
    assert!(check_stderr.contains("body"), "{check_stderr}");
    assert!(check_stderr.contains("Byte"), "{check_stderr}");
    assert!(
        check_stderr.contains("lo <= r and r <= hi"),
        "{check_stderr}"
    );

    let holed = smith_cli(&dir, &["hole", "clamp.smith"]);
    assert!(
        holed.status.success(),
        "smith hole failed: {}",
        String::from_utf8_lossy(&holed.stderr)
    );
    let hole_stdout = String::from_utf8(holed.stdout).unwrap();
    assert_eq!(hole_stdout, check_stderr);

    let built = smith_cli(&dir, &["build", "--target", any().name(), "clamp.smith"]);
    assert!(!built.status.success(), "smith build must refuse a hole");
    let build_stderr = String::from_utf8(built.stderr).unwrap();
    assert!(build_stderr.contains("body"), "{build_stderr}");
    assert!(!dir.join("clamp").exists());

    if Target::host().is_some() {
        let ran = smith_cli(&dir, &["run", "clamp.smith"]);
        assert!(!ran.status.success(), "smith run must refuse a hole");
        let run_stderr = String::from_utf8(ran.stderr).unwrap();
        assert!(run_stderr.contains("body"), "{run_stderr}");
    }
}

fn hole_name(g: &mut Gen, prefix: &str) -> String {
    let n = g.below(100);
    format!("{prefix}_{n}")
}

fn proof_holes_are_accepted_for_parameters_results_and_fields() {
    generate::check(
        17,
        12,
        |g| {
            let bound = 1 + g.below(200);
            let param_hole = hole_name(g, "p");
            let field_hole = hole_name(g, "f");
            let result_hole = hole_name(g, "r");
            let arg_name = format!("v_{}", g.below(50));
            (bound, param_hole, field_hole, result_hole, arg_name)
        },
        |(bound, param_hole, field_hole, result_hole, arg_name)| {
            // 1. Proof parameter at a call.
            let param_src = format!(
                "\
fn first(xs: List[Byte], p: xs.size > 0) -> Byte {{
  xs[0]
}}

fn pick({arg_name}: List[Byte]) -> Byte {{
  first({arg_name}, hole({param_hole}))
}}

fn main() <Alloc> {{
  xs: List[Byte] = [1]
  _ = pick(xs)
}}
"
            );
            let reports = check(param_src.as_bytes()).expect("proof parameter hole accepted");
            assert_eq!(reports.len(), 1, "{reports:?}");
            assert!(reports[0].message.contains(param_hole), "{reports:?}");
            assert!(
                reports[0].message.contains(&format!("{arg_name}.size > 0")),
                "{reports:?}"
            );
            let err = compile(param_src.as_bytes(), any()).expect_err("refuses proof param hole");
            assert!(err.iter().any(|e| e.message.contains(param_hole)));

            // 2. Proof field in a struct construction.
            let field_src = format!(
                "\
struct Cursor[size: Nat] {{
  at: Nat
  inside: at <= size
}}

fn start[size: Nat]({arg_name}: Nat) -> Cursor[size] {{
  Cursor(at: {arg_name}, inside: hole({field_hole}))
}}

fn main() {{
  _ = start[{bound}](0)
}}
"
            );
            let reports = check(field_src.as_bytes()).expect("proof field hole accepted");
            assert_eq!(reports.len(), 1, "{reports:?}");
            assert!(reports[0].message.contains(field_hole), "{reports:?}");
            assert!(
                reports[0].message.contains(&format!("{arg_name} <= {bound}")),
                "{reports:?}"
            );
            let err = compile(field_src.as_bytes(), any()).expect_err("refuses proof field hole");
            assert!(err.iter().any(|e| e.message.contains(field_hole)));

            // 3. Proof result in a proof function (and in one branch of an if).
            let result_src = format!(
                "\
fn lemma(n: Nat) -> n + {bound} == {bound} + n {{
  if n == 0 {{
    same
  }} else {{
    hole({result_hole})
  }}
}}

fn main() {{}}
"
            );
            let reports = check(result_src.as_bytes()).expect("proof result hole accepted");
            assert_eq!(reports.len(), 1, "{reports:?}");
            assert!(reports[0].message.contains(result_hole), "{reports:?}");
            assert!(
                reports[0].message.contains(&bound.to_string()),
                "{reports:?}"
            );
            let err = compile(result_src.as_bytes(), any()).expect_err("refuses proof result hole");
            assert!(err.iter().any(|e| e.message.contains(result_hole)));
        },
    );
}

fn code_after_a_hole_keeps_its_type_and_facts_and_reports_other_errors() {
    generate::check(
        29,
        12,
        |g| {
            let limit = 2 + g.below(100);
            let h1 = hole_name(g, "val");
            let h2 = hole_name(g, "pf");
            (limit, h1, h2)
        },
        |(limit, h1, h2)| {
            // Code after a typed range hole and a proof-field hole uses both
            // the type and the facts, with no spurious errors.
            let ok_src = format!(
                "\
struct Cursor[size: Nat] {{
  at: Nat
  inside: at <= size
}}

fn need_below(x: Nat) -> Nat
  requires x < {limit}
{{
  x
}}

fn need_at(n: Nat) -> Nat
  requires n <= {limit}
{{
  n
}}

fn use_cursor(raw: Nat) -> Nat {{
  c: Cursor[{limit}] = Cursor(at: raw, inside: hole({h2}))
  need_at(c.at)
}}

fn main() {{
  x: 0..{limit} = hole({h1})
  _ = need_below(x)
  _ = use_cursor(0)
}}
"
            );
            let reports = check(ok_src.as_bytes()).expect("code after holes checks cleanly");
            assert_eq!(reports.len(), 2, "{reports:?}");
            assert!(reports[0].message.contains(h2), "{reports:?}");
            assert!(reports[1].message.contains(h1), "{reports:?}");

            // A real error after the hole is still reported.
            let err_src = format!(
                "\
fn takes_text(s: str) {{}}

fn main() {{
  x: 0..{limit} = hole({h1})
  takes_text(x)
}}
"
            );
            let errs = check(err_src.as_bytes()).expect_err("type error after hole is reported");
            assert!(!errs.is_empty());

            // A bad branch beside a hole in a proof function is still reported.
            let bad_proof = format!(
                "\
fn bad(n: Nat) -> n == n + 1 {{
  if n == 0 {{
    same
  }} else {{
    hole({h2})
  }}
}}

fn main() {{}}
"
            );
            let errs = check(bad_proof.as_bytes())
                .expect_err("bad proof branch beside hole is still reported");
            assert!(!errs.is_empty());
        },
    );
}

fn smith_hole_lists_every_hole_in_source_order() {
    generate::check(
        53,
        12,
        |g| {
            let count = 2 + g.below(4);
            let names: Vec<String> = (0..count).map(|i| hole_name(g, &format!("h{i}"))).collect();
            names
        },
        |names| {
            let mut body = String::new();
            for (i, name) in names.iter().enumerate() {
                body.push_str(&format!("  x{i}: Byte = hole({name})\n"));
                body.push_str(&format!("  _ = x{i}\n"));
            }
            let src = format!("fn main() {{\n{body}}}\n");
            let found = holes(src.as_bytes()).expect("holes succeeds");
            assert_eq!(found.len(), names.len(), "{found:?}");
            for (i, (report, name)) in found.iter().zip(names).enumerate() {
                assert!(report.message.contains(name), "{report:?}");
                if i > 0 {
                    assert!(
                        found[i - 1].pos < report.pos,
                        "holes must be in source order: {found:?}"
                    );
                }
            }
        },
    );
}

fn a_function_with_a_hole_is_not_warned_for_unneeded_effects() {
    const EFFECTS: [&str; 2] = ["Console", "Alloc"];
    generate::check(
        71,
        16,
        |g| {
            let c = g.below(2) == 1;
            let a = g.below(2) == 1;
            let use_group = g.below(2) == 1;
            let (c, a) = if !c && !a { (true, false) } else { (c, a) };
            let name = hole_name(g, "todo");
            (c, a, use_group, name)
        },
        |(c, a, use_group, name)| {
            let listed: Vec<&str> = [(c, EFFECTS[0]), (a, EFFECTS[1])]
                .into_iter()
                .filter(|(on, _)| **on)
                .map(|(_, e)| e)
                .collect();
            let eff_text = if *use_group {
                "<both>".to_string()
            } else {
                format!("<{}>", listed.join(", "))
            };
            let group_def = if *use_group {
                "effects both = <Console, Alloc>\n\n"
            } else {
                ""
            };
            let console_use = if *c || *use_group {
                "use std.console (Console)\n\n"
            } else {
                ""
            };
            let with_hole = format!(
                "\
{console_use}{group_def}fn work() -> Byte {eff_text} {{
  hole({name})
}}

fn main() {eff_text} {{
  _ = work()
}}
"
            );
            let reports = check(with_hole.as_bytes()).expect("check accepts hole with effects");
            assert_eq!(
                reports.len(),
                1,
                "expected only the hole report and no unused-effect warning: {reports:?}"
            );
            assert!(reports[0].message.contains(name), "{reports:?}");

            // Without the hole, the unneeded effect IS warned.
            let without_hole = format!(
                "\
{console_use}{group_def}fn work() -> Byte {eff_text} {{
  0
}}

fn main() {eff_text} {{
  _ = work()
}}
"
            );
            let warnings = check(without_hole.as_bytes()).expect("check accepts without hole");
            assert!(
                warnings
                    .iter()
                    .any(|w| w.message.contains("and nothing in it needs")),
                "without a hole, unused effects must still warn: {warnings:?}"
            );
        },
    );
}

fn unsettled_holes_in_trait_dispatch_do_not_panic() {
    generate::check(
        83,
        8,
        |g| {
            let rhs = hole_name(g, "rhs");
            let lhs = hole_name(g, "lhs");
            let a = hole_name(g, "a");
            let n = 1 + g.below(10);
            (rhs, lhs, a, n)
        },
        |(rhs, lhs, a, n)| {
            let cases = [
                (
                    rhs.as_str(),
                    format!("fn main() {{\n  x: Byte = {n} + hole({rhs})\n  _ = x\n}}\n"),
                ),
                (
                    lhs.as_str(),
                    format!("fn main() {{\n  x: Byte = hole({lhs}) + {n}\n  _ = x\n}}\n"),
                ),
                (
                    a.as_str(),
                    format!("fn main() {{\n  x = hole({a})\n  y = x + {n}\n  _ = y\n}}\n"),
                ),
                (
                    a.as_str(),
                    format!("fn main() <Alloc> {{\n  x = hole({a})\n  _ = \"{{x}}\"\n}}\n"),
                ),
                (
                    a.as_str(),
                    format!("fn main() {{\n  x = hole({a})\n  _ = x[0]\n}}\n"),
                ),
                (
                    a.as_str(),
                    format!("fn main() {{\n  x = hole({a})\n  _ = x == {n}\n}}\n"),
                ),
                (
                    a.as_str(),
                    format!("fn main() {{\n  x = hole({a})\n  loop _ in x {{}}\n}}\n"),
                ),
            ];
            for (name, src) in cases {
                let reports =
                    check(src.as_bytes()).unwrap_or_else(|e| panic!("unexpected error for {src}: {e:?}"));
                assert_eq!(reports.len(), 1, "{reports:?}");
                assert!(reports[0].message.contains(name), "{reports:?}");
                let err = compile(src.as_bytes(), any()).expect_err("compile refuses unsettled hole");
                assert!(
                    err.iter().any(|e| e.message.contains(name)),
                    "build refusal must name {name}: {err:?}"
                );
            }
        },
    );
}

fn return_branches_with_ensures_report_goal_on_tail_holes() {
    generate::check(
        97,
        8,
        |g| {
            let bound = 1 + g.below(50);
            let a = hole_name(g, "a");
            let b = hole_name(g, "b");
            (bound, a, b)
        },
        |(bound, a, b)| {
            let goal = format!("`r > {bound}`");

            // `return if ... { hole(a) } else { hole(b) }`
            let if_src = format!(
                "\
fn pick(x: Nat) -> r: Nat
  ensures r > {bound}
{{
  return if x > {bound} {{
    hole({a})
  }} else {{
    hole({b})
  }}
}}

fn main() {{
  _ = pick(0)
}}
"
            );
            let reports = check(if_src.as_bytes()).expect("return if with holes checks cleanly");
            assert_eq!(reports.len(), 2, "{reports:?}");
            assert!(reports[0].message.contains(a), "{reports:?}");
            assert_eq!(reports[0].goal.as_deref(), Some(goal.as_str()), "{reports:?}");
            assert!(reports[1].message.contains(b), "{reports:?}");
            assert_eq!(reports[1].goal.as_deref(), Some(goal.as_str()), "{reports:?}");

            // Mixed branch: real value in one branch, hole in the other.
            let mixed_src = format!(
                "\
fn pick(x: Nat) -> r: Nat
  ensures r > {bound}
{{
  return if x > {bound} {{
    x
  }} else {{
    hole({b})
  }}
}}

fn main() {{
  _ = pick(0)
}}
"
            );
            let reports = check(mixed_src.as_bytes()).expect("return if with one hole checks cleanly");
            assert_eq!(reports.len(), 1, "{reports:?}");
            assert!(reports[0].message.contains(b), "{reports:?}");
            assert_eq!(reports[0].goal.as_deref(), Some(goal.as_str()), "{reports:?}");

            // `return match ... { .left { hole(a) } .right { hole(b) } }`
            let match_src = format!(
                "\
enum Choice {{
  left
  right
}}

fn choose(c: Choice) -> r: Nat
  ensures r > {bound}
{{
  return match c {{
    .left {{ hole({a}) }}
    .right {{ hole({b}) }}
  }}
}}

fn main() {{
  _ = choose(Choice.left)
}}
"
            );
            let reports = check(match_src.as_bytes()).expect("return match with holes checks cleanly");
            assert_eq!(reports.len(), 2, "{reports:?}");
            assert!(reports[0].message.contains(a), "{reports:?}");
            assert_eq!(reports[0].goal.as_deref(), Some(goal.as_str()), "{reports:?}");
            assert!(reports[1].message.contains(b), "{reports:?}");
            assert_eq!(reports[1].goal.as_deref(), Some(goal.as_str()), "{reports:?}");
        },
    );
}
