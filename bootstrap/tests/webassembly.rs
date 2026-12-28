//! The targets that write a module for a host, and not an executable for a
//! chip. A module is run by `node`, with the file of JavaScript the compiler
//! writes beside it, and a test is skipped, saying so, where `node` is not
//! installed. `ci` has it installed.
//!
//! The targets are the cases of `Target::ALL` that say what is written beside
//! their executable, so no test names one.

use std::path::{Path, PathBuf};
use std::process::Command;

use smith::lower;
use smith::scalar::{
    self, Binary, Bits, Builder, Compare, Op, Outcome, Program, Stream, System, Type, Value,
};
use smith::target::{Target, is_structured};

use crate::Test;
use crate::cli::{folder, smith, stderr};
use crate::generate::{self, Gen};
use crate::targets::{case_files, updating};
use crate::float_form::{self as ff, canonical_program};
use crate::{
    choices, enums, lambdas, numbers, programs, repeat, text, top_level_values, tuples, valid_modules,
};

pub const ONCE: &[Test] = &[
    (
        "functions_that_call_one_another_are_written_as_loops_and_branches_and_print_what_they_printed",
        functions_that_call_one_another_are_written_as_loops_and_branches_and_print_what_they_printed,
    ),
    (
        "every_case_prints_under_node_what_its_out_file_says",
        every_case_prints_under_node_what_its_out_file_says,
    ),
    (
        "a_program_that_prints_asks_its_host_for_the_console_and_no_other_does",
        a_program_that_prints_asks_its_host_for_the_console_and_no_other_does,
    ),
    (
        "a_program_with_an_effect_that_is_not_built_is_one_error_that_names_it",
        a_program_with_an_effect_that_is_not_built_is_one_error_that_names_it,
    ),
    (
        "a_module_of_generated_programs_prints_what_the_evaluator_prints",
        a_module_of_generated_programs_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_generated_programs_with_text_prints_what_the_evaluator_prints",
        a_module_of_generated_programs_with_text_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_generated_programs_with_numbers_prints_what_the_evaluator_prints",
        a_module_of_generated_programs_with_numbers_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_generated_programs_with_choices_prints_what_the_evaluator_prints",
        a_module_of_generated_programs_with_choices_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_generated_programs_with_lambdas_prints_what_the_evaluator_prints",
        a_module_of_generated_programs_with_lambdas_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_generated_programs_with_enums_and_tuples_prints_what_the_evaluator_prints",
        a_module_of_generated_programs_with_enums_and_tuples_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_lists_at_the_top_level_of_texts_or_of_lists_prints_what_the_evaluator_prints",
        a_module_of_lists_at_the_top_level_of_texts_or_of_lists_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_a_jump_that_gives_its_parameters_as_if_all_were_copied_at_once_prints_what_the_evaluator_prints",
        a_module_of_a_jump_that_gives_its_parameters_as_if_all_were_copied_at_once_prints_what_the_evaluator_prints,
    ),
    (
        "a_module_of_a_call_that_gives_its_arguments_and_takes_its_results_as_if_all_were_copied_at_once_prints_what_the_evaluator_prints",
        a_module_of_a_call_that_gives_its_arguments_and_takes_its_results_as_if_all_were_copied_at_once_prints_what_the_evaluator_prints,
    ),
    (
        "a_function_of_sixty_thousand_values_loads_and_ends_as_the_evaluator_says",
        a_function_of_sixty_thousand_values_loads_and_ends_as_the_evaluator_says,
    ),
    (
        "a_function_with_fewer_live_values_than_an_engine_takes_locals_loads_and_one_with_more_is_refused",
        a_function_with_fewer_live_values_than_an_engine_takes_locals_loads_and_one_with_more_is_refused,
    ),
    (
        "a_module_of_wrong_types_is_refused_by_the_check_every_module_passes_and_a_valid_one_is_not",
        a_module_of_wrong_types_is_refused_by_the_check_every_module_passes_and_a_valid_one_is_not,
    ),
    (
        "a_module_of_an_array_of_literals_given_to_a_function_of_the_type_of_its_elements_loads",
        a_module_of_an_array_of_literals_given_to_a_function_of_the_type_of_its_elements_loads,
    ),
    (
        "a_module_of_generated_programs_with_whole_numbers_of_every_width_prints_what_the_evaluator_prints",
        a_module_of_generated_programs_with_whole_numbers_of_every_width_prints_what_the_evaluator_prints,
    ),
    (
        "every_module_gives_what_the_evaluator_gives_for_each_instruction_of_floats",
        every_module_gives_what_the_evaluator_gives_for_each_instruction_of_floats,
    ),
    (
        "every_module_of_a_function_of_floats_and_whole_numbers_does_what_the_evaluator_says",
        every_module_of_a_function_of_floats_and_whole_numbers_does_what_the_evaluator_says,
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_1_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(0),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_2_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(1),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_3_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(2),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_4_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(3),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_5_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(4),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_6_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(5),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_7_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(6),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_8_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(7),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_9_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(8),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_10_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(9),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_11_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(10),
    ),
    (
        "every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does_part_12_of_12",
        || every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(11),
    ),
    (
        "every_module_of_a_fused_product_gives_what_the_evaluator_gives",
        every_module_of_a_fused_product_gives_what_the_evaluator_gives,
    ),
    (
        "every_integer_operation_gives_what_the_evaluator_gives",
        every_integer_operation_gives_what_the_evaluator_gives,
    ),
    (
        "every_function_of_a_generated_program_is_written_as_loops_and_branches_part_1_of_2",
        || every_function_of_a_generated_program_is_written_as_loops_and_branches(0),
    ),
    (
        "every_function_of_a_generated_program_is_written_as_loops_and_branches_part_2_of_2",
        || every_function_of_a_generated_program_is_written_as_loops_and_branches(1),
    ),
    (
        "loops_and_choices_of_many_jumps_that_join_run_as_the_evaluator_says",
        loops_and_choices_of_many_jumps_that_join_run_as_the_evaluator_says,
    ),
    (
        "a_function_with_a_loop_that_has_two_ways_in_runs_as_the_evaluator_says",
        a_function_with_a_loop_that_has_two_ways_in_runs_as_the_evaluator_says,
    ),
    (
        "a_program_that_ends_with_a_status_ends_with_it",
        a_program_that_ends_with_a_status_ends_with_it,
    ),
    (
        "memory_is_grown_and_a_request_that_cannot_be_met_ends_the_program",
        memory_is_grown_and_a_request_that_cannot_be_met_ends_the_program,
    ),
    (
        "a_program_that_reads_standard_input_imports_console_read_and_runs_under_node_and_custom_hosts",
        a_program_that_reads_standard_input_imports_console_read_and_runs_under_node_and_custom_hosts,
    ),
    (
        "a_module_with_console_input_and_entropy_calls_both_imports_cleanly",
        a_module_with_console_input_and_entropy_calls_both_imports_cleanly,
    ),
    (
        "a_module_imports_sql_send_and_take_if_and_only_if_sql_host_is_installed",
        a_module_imports_sql_send_and_take_if_and_only_if_sql_host_is_installed,
    ),
    (
        "std_sql_host_runs_queries_values_transactions_and_errors_under_a_node_host",
        std_sql_host_runs_queries_values_transactions_and_errors_under_a_node_host,
    ),
    (
        "a_module_with_console_input_and_sql_host_imports_all_four_cleanly",
        a_module_with_console_input_and_sql_host_imports_all_four_cleanly,
    ),
    (
        "a_module_imports_telemetry_if_and_only_if_telemetry_host_is_installed",
        a_module_imports_telemetry_if_and_only_if_telemetry_host_is_installed,
    ),
    (
        "std_telemetry_host_bridges_logs_and_nested_spans_to_node_host",
        std_telemetry_host_bridges_logs_and_nested_spans_to_node_host,
    ),
];

/// The targets that write a module for a host.
fn modules() -> Vec<Target> {
    Target::ALL
        .iter()
        .copied()
        .filter(|t| !t.is_machine_code() && !t.is_component())
        .collect()
}

/// Whether `node` is installed. A test that needs it says so and is skipped
/// where it is not.
pub fn node() -> bool {
    static FOUND: crate::shared::Once<bool> = crate::shared::Once::new();
    let found = *FOUND.get(|| {
        crate::clock::output_within(Command::new("node").arg("--version"), false)
            .is_ok_and(|o| o.status.success())
    });
    if !found {
        eprintln!("skipped: node is not installed");
    }
    found
}

/// What the file of JavaScript beside a module does when `node` runs it.
fn run_host(dir: &Path, stem: &str) -> Outcome {
    let output = crate::clock::output_within(
        Command::new("node")
            .arg(dir.join(format!("{stem}.js")))
            .current_dir(dir),
        true,
    )
    .unwrap();
    assert!(
        output.status.code().is_some(),
        "{stem} ended by a signal: {}",
        stderr(&output)
    );
    Outcome {
        stdout: output.stdout,
        status: output.status.code().unwrap(),
    }
}

/// What the file of JavaScript beside a module does when `node` runs it with
/// `input` on standard input.
pub fn run_host_given(dir: &Path, stem: &str, input: &[u8]) -> Outcome {
    let output = crate::clock::output_within_given(
        Command::new("node")
            .arg(dir.join(format!("{stem}.js")))
            .current_dir(dir),
        input,
        true,
    )
    .unwrap();
    assert!(
        output.status.code().is_some(),
        "{stem} ended by a signal: {}",
        stderr(&output)
    );
    Outcome {
        stdout: output.stdout,
        status: output.status.code().unwrap(),
    }
}

/// Writes the module of a program in the scalar form, and the file beside it,
/// in a folder of their own, and runs it under `node`.
fn run_module(target: Target, program: &Program) -> Outcome {
    let dir = folder("module");
    std::fs::write(
        dir.join(target.executable_name("program")),
        target.emit(program),
    )
    .unwrap();
    for (extension, bytes) in target.beside(program) {
        std::fs::write(dir.join(format!("program.{extension}")), bytes).unwrap();
    }
    run_host(&dir, "program")
}

/// The program a source file lowers to, after the passes, which is what each
/// target is given.
fn after_the_pass(source: &[u8]) -> Program {
    scalar::passes(&lower(source).unwrap_or_else(|e| panic!("{e:?}")))
}

/// What `node` and the evaluator each say of the program in the scalar form.
pub fn agree(program: &Program) {
    let said = scalar::run(program);
    for target in modules() {
        assert_eq!(run_module(target, program), said, "{}", target.name());
    }
}

/// What the modules in `files` import, one line each, as `file imports`, and
/// whether `WebAssembly` takes them to be valid, from one run of `node`.
fn inspect(files: &[PathBuf]) -> Vec<String> {
    let script = r#"
const fs = require("fs");
for (const file of process.argv.slice(1)) {
  const bytes = fs.readFileSync(file);
  if (!WebAssembly.validate(bytes)) {
    console.log(file + " is not valid");
    continue;
  }
  const imports = WebAssembly.Module.imports(new WebAssembly.Module(bytes));
  console.log(file + " " + imports.map((i) => `${i.module}.${i.name}:${i.kind}`).join(","));
}
"#;
    let output = crate::clock::output_within(
        Command::new("node").arg("-e").arg(script).args(files),
        true,
    )
    .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Builds a file in a folder of its own, for the target, with `smith build`.
fn built(target: Target, name: &str, source: &[u8]) -> (PathBuf, std::process::Output) {
    let dir = folder(name);
    let file = format!("{name}.smith");
    std::fs::write(dir.join(&file), source).unwrap();
    let output = smith(&dir, &["build", "--target", target.name(), &file]);
    (dir, output)
}

fn every_case_prints_under_node_what_its_out_file_says() {
    if updating() || !node() {
        return;
    }
    let mut written = Vec::new();
    for target in modules() {
        for source in case_files() {
            let out = source.with_extension("out");
            if !out.exists() {
                continue;
            }
            let name = source.file_stem().unwrap().to_str().unwrap();
            let (dir, built) = built(target, name, &std::fs::read(&source).unwrap());
            assert!(built.status.success(), "{name}: {}", stderr(&built));
            let ran = run_host(&dir, name);
            let expected = std::fs::read(&out).unwrap();
            assert_eq!(
                String::from_utf8_lossy(&ran.stdout),
                String::from_utf8_lossy(&expected),
                "{name} for {}",
                target.name()
            );
            assert_eq!(ran.status, 0, "{name} for {}", target.name());
            written.push(dir.join(target.executable_name(name)));
        }
    }
    // The module is valid, and asks of its host only the console.
    assert!(!written.is_empty());
    for line in inspect(&written) {
        let (file, imports) = line.split_once(' ').unwrap();
        assert!(
            imports.is_empty() || imports == "console.print:function",
            "{file}: {imports}"
        );
    }
}

fn a_program_that_prints_asks_its_host_for_the_console_and_no_other_does() {
    if !node() {
        return;
    }
    let sources = [
        ("prints", "use std.console (Console, print)\n\nfn main() <Console> { print(\"hi\") }\n", true),
        ("is_empty", "fn main() {\n}\n", false),
        (
            "builds_text",
            "use std.list (push)\n\nfn main() <Alloc> {\n  mut xs: List[u64] = [1, 2, 3]\n  push(mut xs, 4)\n}\n",
            false,
        ),
    ];
    let mut files = Vec::new();
    for target in modules() {
        for (name, source, prints) in sources {
            let (dir, output) = built(target, name, source.as_bytes());
            assert!(output.status.success(), "{name}: {}", stderr(&output));
            let module = dir.join(target.executable_name(name));
            // The file of JavaScript is written beside it, and runs.
            assert!(dir.join(format!("{name}.js")).is_file(), "{name}");
            assert_eq!(run_host(&dir, name).status, 0, "{name}");
            files.push((module, prints));
        }
    }
    let paths: Vec<PathBuf> = files.iter().map(|(p, _)| p.clone()).collect();
    for (line, (_, prints)) in inspect(&paths).iter().zip(&files) {
        let (_, imports) = line.split_once(' ').unwrap();
        let wanted = if *prints { "console.print:function" } else { "" };
        assert_eq!(imports, wanted, "{line}");
    }
}

fn a_program_with_an_effect_that_is_not_built_is_one_error_that_names_it() {
    for target in modules() {
        let (dir, output) = built(target, "waits", b"fn main() <Ui> {\n}\n");
        assert!(!output.status.success());
        let errors = stderr(&output);
        let places = errors.lines().filter(|l| l.contains(".smith:")).count();
        assert_eq!(places, 1, "{errors}");
        assert!(errors.contains("`Ui`"), "{errors}");
        assert!(!dir.join(target.executable_name("waits")).exists());
        assert!(!dir.join("waits.js").exists());
    }
}

/// Checks, for `cases` generated programs, that each module prints under `node`
/// what the evaluator says its program prints, and ends as it does.
fn every_module_agrees<T: std::fmt::Debug>(
    seed: u64,
    cases: u64,
    generate: impl Fn(&mut Gen) -> T,
    source: impl Fn(&T) -> &[u8],
) {
    if !node() {
        return;
    }
    generate::check(seed, cases, generate, |case| {
        agree(&after_the_pass(source(case)));
    });
}

fn a_module_of_generated_programs_prints_what_the_evaluator_prints() {
    every_module_agrees(101, 12, programs::program, |case| &case.source);
}

fn a_module_of_generated_programs_with_text_prints_what_the_evaluator_prints() {
    every_module_agrees(102, 12, text::program, |case| case.source.as_bytes());
}

fn a_module_of_generated_programs_with_numbers_prints_what_the_evaluator_prints() {
    every_module_agrees(103, 12, numbers::program, |case| case.source.as_bytes());
}

fn a_module_of_generated_programs_with_choices_prints_what_the_evaluator_prints() {
    every_module_agrees(104, 12, choices::program, |case| case.source.as_bytes());
}

fn a_module_of_generated_programs_with_lambdas_prints_what_the_evaluator_prints() {
    every_module_agrees(105, 12, lambdas::program, |case| case.source.as_bytes());
}

fn a_module_of_generated_programs_with_enums_and_tuples_prints_what_the_evaluator_prints() {
    every_module_agrees(106, 8, enums::program, |case| case.source.as_bytes());
    every_module_agrees(107, 8, tuples::program, |case| case.source.as_bytes());
}

fn a_module_of_lists_at_the_top_level_of_texts_or_of_lists_prints_what_the_evaluator_prints() {
    every_module_agrees(108, 4, top_level_values::listed, |case| case.source.as_bytes());
}

/// The integers every size has that an operation is most likely to get wrong:
/// next to zero, to the greatest signed number, and to the greatest unsigned
/// one, and with every other bit set.
fn edges(bits: Bits) -> Vec<u64> {
    let n = bits.count();
    let all = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
    let mut found = vec![
        0,
        1,
        2,
        3,
        all >> 1,
        (all >> 1) + 1,
        all - 1,
        all,
        0x5555_5555_5555_5555 & all,
    ];
    if n == 64 {
        found.push(0xFFFF_FFFF);
        found.push(0x1_0000_0000);
    }
    found.sort();
    found.dedup();
    found
}

/// A program that writes what each operation gives for the integers at the
/// edges of each size: arithmetic, the high half of a product, bits, shifts by
/// counts at and beyond the size, comparison, whether an answer fitted, and
/// widening and narrowing.
fn every_integer_operation_gives_what_the_evaluator_gives() {
    if !node() {
        return;
    }
    let mut b = Builder::new();
    let mut results: Vec<(scalar::Value, Bits)> = Vec::new();
    for bits in Bits::ALL {
        let numbers = edges(bits);
        let values: Vec<_> = numbers.iter().map(|&n| b.int(bits, n)).collect();
        let values_of: std::collections::HashMap<usize, u64> =
            values.iter().map(|v| v.0).zip(numbers.iter().copied()).collect();
        for &x in &values {
            for &y in &values {
                for op in [
                    Binary::Add,
                    Binary::Sub,
                    Binary::Mul,
                    Binary::MulHighU,
                    Binary::MulHighS,
                    Binary::And,
                    Binary::Xor,
                    Binary::Or,
                ] {
                    results.push((b.binary(op, x, y), bits));
                }
                // A division is given a divisor that is not zero, and, for the
                // signed ones, not the least number divided by -1.
                let (xn, yn) = (values_of[&x.0], values_of[&y.0]);
                let all = if bits == Bits::B64 { u64::MAX } else { (1u64 << bits.count()) - 1 };
                for op in [Binary::DivU, Binary::RemU, Binary::DivS, Binary::RemS] {
                    let signed = matches!(op, Binary::DivS | Binary::RemS);
                    let least = (all >> 1) + 1;
                    if yn != 0 && !(signed && yn == all && xn == least) {
                        results.push((b.binary(op, x, y), bits));
                    }
                }
                for op in [Compare::Equal, Compare::LessU, Compare::LessS] {
                    results.push((b.compare(op, x, y), Bits::B8));
                }
                for op in [Binary::Add, Binary::Sub, Binary::Mul] {
                    for signed in [false, true] {
                        let (number, fitted) = b.overflows(op, signed, x, y);
                        results.extend([(number, bits), (fitted, Bits::B8)]);
                    }
                }
            }
            for count in [0, 1, 7, 8, 15, 16, 31, 32, 33, 63, 64, 65, 255] {
                let count = b.int(Bits::B8, count);
                for op in [
                    Binary::ShiftLeft,
                    Binary::ShiftRightU,
                    Binary::ShiftRightS,
                ] {
                    results.push((b.binary(op, x, count), bits));
                }
            }
            for to in Bits::ALL {
                if to.count() > bits.count() {
                    for signed in [false, true] {
                        results.push((b.widen(signed, x, to), to));
                    }
                } else if to.count() < bits.count() {
                    results.push((b.narrow(x, to), to));
                }
            }
            let (first, second) = (values[0], values[values.len() - 1]);
            let on = b.compare(Compare::LessU, x, second);
            results.push((b.choose(on, first, x), bits));
        }
    }
    let wide: Vec<_> = results
        .iter()
        .map(|(v, bits)| match bits {
            Bits::B64 => *v,
            _ => b.widen(false, *v, Bits::B64),
        })
        .collect();
    let size = b.int(Bits::B64, 8 * wide.len() as u64);
    let buffer = b.allocate(size);
    for (place, v) in wide.iter().enumerate() {
        let offset = b.int(Bits::B64, 8 * place as u64);
        let at = b.binary(Binary::Add, buffer, offset);
        b.store(at, *v);
    }
    let call = System::Write(Stream::Stdout);
    b.emit(
        Op::System {
            call,
            args: vec![buffer, size],
        },
        &[],
    );
    b.ret(vec![]);
    let program = Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    };
    agree(&program);
}

/// A program that writes the byte `a` and then does `then` with the builder.
fn after_writing(then: impl FnOnce(&mut Builder)) -> Program {
    let mut b = Builder::new();
    let one = b.int(Bits::B64, 1);
    let buffer = b.allocate(one);
    let letter = b.int(Bits::B8, u64::from(b'a'));
    b.store(buffer, letter);
    let call = System::Write(Stream::Stdout);
    b.emit(
        Op::System {
            call,
            args: vec![buffer, one],
        },
        &[],
    );
    then(&mut b);
    b.ret(vec![]);
    Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    }
}

fn a_program_that_ends_with_a_status_ends_with_it() {
    if !node() {
        return;
    }
    for status in [0, 1, 7, 255] {
        let program = after_writing(|b| {
            let status = b.int(Bits::B8, status);
            b.exit(status);
        });
        let said = scalar::run(&program);
        assert_eq!(said.status, status as i32);
        agree(&program);
    }
}

/// A request that is more than the memory has grows it, and the bytes at the
/// end of it are those that were written. A request that no memory can meet
/// ends the program with a failing status, having written what came before.
fn memory_is_grown_and_a_request_that_cannot_be_met_ends_the_program() {
    if !node() {
        return;
    }
    let program = after_writing(|b| {
        let size = b.int(Bits::B64, 3_000_000);
        let large = b.allocate(size);
        let last = b.int(Bits::B64, 2_999_999);
        let at = b.binary(Binary::Add, large, last);
        let letter = b.int(Bits::B8, u64::from(b'z'));
        b.store(at, letter);
        let one = b.int(Bits::B64, 1);
        let call = System::Write(Stream::Stdout);
        b.emit(
            Op::System {
                call,
                args: vec![at, one],
            },
            &[],
        );
        let too_much = b.int(Bits::B64, 1 << 40);
        b.allocate(too_much);
        let letter = b.int(Bits::B8, u64::from(b'q'));
        b.store(at, letter);
        b.emit(
            Op::System {
                call,
                args: vec![at, one],
            },
            &[],
        );
    });
    let said = scalar::run_with_limit(&program, 1 << 30);
    assert_eq!(said.stdout, b"az");
    assert_eq!(said.status, 1);
    for target in modules() {
        assert_eq!(run_module(target, &program), said, "{}", target.name());
    }
}

/// Whether every function of the program after the passes has only jumps back
/// to blocks that dominate them, which is when its blocks are written as
/// `loop`, `block`, `if`, and `br`, with no number of the block to run.
fn written_as_loops(program: &Program) -> bool {
    program.functions.iter().all(is_structured)
}

/// The passes never leave a function whose blocks cannot be written as
/// WebAssembly's own loops and branches, for any program the generators build.
fn every_function_of_a_generated_program_is_written_as_loops_and_branches(part: u64) {
    fn all<T: std::fmt::Debug>(
        seed: u64,
        generate: impl Fn(&mut Gen) -> T,
        source: impl Fn(&T) -> &[u8],
    ) {
        generate::check(seed, 12, generate, |case| {
            assert!(written_as_loops(&after_the_pass(source(case))));
        });
    }
    // The generators are shared by two tests, the first four and the rest, and
    // the lexer is in the second.
    if part == 0 {
        all(101, programs::program, |case| &case.source);
        all(102, text::program, |case| case.source.as_bytes());
        all(103, numbers::program, |case| case.source.as_bytes());
        all(104, choices::program, |case| case.source.as_bytes());
        return;
    }
    all(105, lambdas::program, |case| case.source.as_bytes());
    all(106, enums::program, |case| case.source.as_bytes());
    all(107, tuples::program, |case| case.source.as_bytes());
    let file = include_str!("../../compiler/lexer.smith");
    let lexer = repeat::repeated(
        repeat::lexer(file),
        1,
        "lex",
        "match lex(['f', 'n', ' ', 'm', '\\n']) {\n    .ok(tokens) { tokens.size }\n    .err(errors) { 0 }\n  }",
    );
    assert!(written_as_loops(&after_the_pass(lexer.as_bytes())));
}

/// Writes the byte `letter` to standard output from the buffer of one byte.
fn write_letter(b: &mut Builder, buffer: Value, one: Value, letter: u8) {
    let letter = b.int(Bits::B8, u64::from(letter));
    b.store(buffer, letter);
    let call = System::Write(Stream::Stdout);
    b.emit(
        Op::System {
            call,
            args: vec![buffer, one],
        },
        &[],
    );
}

fn program_of(b: Builder) -> Program {
    Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    }
}

/// A loop whose round chooses among four blocks that each give a number to the
/// one that joins them, which adds it and goes round again, and a block that
/// writes the sum when the loop ends.
fn loops_and_choices_of_many_jumps_that_join_run_as_the_evaluator_says() {
    if !node() {
        return;
    }
    let big = Type::Int(Bits::B64);
    let mut b = Builder::new();
    let one = b.int(Bits::B64, 1);
    let buffer = b.allocate(one);
    let zero = b.int(Bits::B64, 0);
    let rounds = b.int(Bits::B64, 8);
    let three = b.int(Bits::B64, 3);
    let (head, h) = b.block(&[big, big]);
    let (body, _) = b.block(&[]);
    let (join, j) = b.block(&[big]);
    let (finish, f) = b.block(&[big]);
    let ways: Vec<usize> = (0..4).map(|_| b.block(&[]).0).collect();
    b.jump(head, vec![zero, zero]);
    b.at(head);
    let more = b.compare(Compare::LessU, h[0], rounds);
    b.switch(more, vec![(finish, vec![h[1]]), (body, vec![])]);
    b.at(body);
    let way = b.binary(Binary::And, h[0], three);
    let way = b.narrow(way, Bits::B8);
    b.switch(way, ways.iter().map(|&w| (w, vec![])).collect());
    for (place, &way) in ways.iter().enumerate() {
        b.at(way);
        write_letter(&mut b, buffer, one, b'p' + place as u8);
        let gives = b.int(Bits::B64, 1 << place);
        b.jump(join, vec![gives]);
    }
    b.at(join);
    let sum = b.binary(Binary::Add, h[1], j[0]);
    let next = b.binary(Binary::Add, h[0], one);
    b.jump(head, vec![next, sum]);
    b.at(finish);
    let last = b.narrow(f[0], Bits::B8);
    b.store(buffer, last);
    let call = System::Write(Stream::Stdout);
    b.emit(
        Op::System {
            call,
            args: vec![buffer, one],
        },
        &[],
    );
    b.ret(vec![]);
    let program = program_of(b);
    assert!(written_as_loops(&program));
    assert!(!scalar::run(&program).stdout.is_empty());
    agree(&program);
}

/// Two blocks that each jump to the other and that the first block of the
/// function reaches both of, so that neither dominates the other. Its blocks
/// cannot be written as loops, and the module is still right.
fn a_function_with_a_loop_that_has_two_ways_in_runs_as_the_evaluator_says() {
    if !node() {
        return;
    }
    let big = Type::Int(Bits::B64);
    let mut b = Builder::new();
    let one = b.int(Bits::B64, 1);
    let buffer = b.allocate(one);
    let zero = b.int(Bits::B64, 0);
    let (first, f) = b.block(&[big]);
    let (second, s) = b.block(&[big]);
    let (exit, _) = b.block(&[]);
    let (limit_first, limit_second) = (b.int(Bits::B64, 5), b.int(Bits::B64, 7));
    let way = b.int(Bits::B8, 1);
    b.switch(way, vec![(first, vec![zero]), (second, vec![zero])]);
    for (block, p, letter, limit, other) in [
        (first, &f, b'a', limit_first, second),
        (second, &s, b'b', limit_second, first),
    ] {
        b.at(block);
        write_letter(&mut b, buffer, one, letter);
        let next = b.binary(Binary::Add, p[0], one);
        let more = b.compare(Compare::LessU, next, limit);
        b.switch(more, vec![(exit, vec![]), (other, vec![next])]);
    }
    b.at(exit);
    b.ret(vec![]);
    let program = program_of(b);
    assert!(!written_as_loops(&program));
    assert!(!scalar::run(&program).stdout.is_empty());
    agree(&program);
}

/// The form as it is made: a product that one sum uses is fused with it.
fn made(program: &Program) -> Program {
    scalar::fuse(program)
}

fn every_module_gives_what_the_evaluator_gives_for_each_instruction_of_floats() {
    if !node() {
        return;
    }
    for program in ff::instruction_programs() {
        let program = made(&program);
        agree(&program);
        agree(&scalar::passes(&program));
    }
}

fn every_module_of_a_function_of_floats_and_whole_numbers_does_what_the_evaluator_says() {
    if !node() {
        return;
    }
    generate::check(6132, 25, canonical_program, |program| {
        let program = made(program);
        agree(&program);
        agree(&scalar::passes(&program));
    });
}

/// A product and a sum of three floats at the edges, which the form fuses.
fn every_module_of_a_fused_product_gives_what_the_evaluator_gives() {
    if !node() {
        return;
    }
    use scalar::{FloatBinary, FloatBits};
    for bits in [FloatBits::F32, FloatBits::F64] {
        let ty = Type::Float(bits);
        let edges = ff::edges(bits);
        for op in [FloatBinary::Add, FloatBinary::Sub] {
            for first in [true, false] {
                for k in 0..6 {
                    let args: Vec<(Type, u64)> = (0..3)
                        .map(|i| (ty, edges[(k * 7 + i * 5) % edges.len()]))
                        .collect();
                    let b = crate::float_fused::shape(ty, op, first);
                    let program = ff::observed_canonically(vec![b.finish(&[ty])], 0, &args, true);
                    agree(&made(&program));
                }
            }
        }
    }
}

/// Every operator and comparison of floats, and the text of one, written in
/// Smith, for a module: what it prints is what the evaluator prints.
fn every_module_runs_the_programs_of_floats_written_in_smith_as_the_evaluator_does(part: usize) {
    if !node() {
        return;
    }
    let each = crate::float_source::SOURCES / 12;
    for at in part * each..(part + 1) * each {
        let source = crate::float_source::source(at);
        agree(&after_the_pass(source.as_bytes()));
    }
}

/// Functions that call one another, each with a `decreases`, and the text each
/// program prints. A call that is made inside a loop returns into the loop, and
/// the return of a call that is made in a branch joins the branch that did not
/// make it, and neither may leave a function whose blocks are not written as
/// loops and branches.
const FUNCTIONS_THAT_CALL_ONE_ANOTHER: &[(&str, &str)] = &[
    (
        // Two functions that call each other, one of them from inside a loop.
        "use std.console (Console, print)
use std.int (wrapping_add)

fn string(n: u64, fuel: u64) -> u64 <Alloc>
  decreases fuel
{
  mut total: u64 = 0
  loop i in 0..3 {
    if fuel > 0 {
      total = wrapping_add(total, expression(n, fuel - 1))
    }
  }
  total
}

fn expression(n: u64, fuel: u64) -> u64 <Alloc>
  decreases fuel
{
  if fuel > 0 { wrapping_add(n, string(n, fuel - 1)) } else { n }
}

fn main() <Console, Alloc> {
  print(\"{string(1, 6)}\")
}
",
        "39\n",
    ),
    (
        // Three functions in a circle, each with a loop that calls the next, a
        // `break`, and a pair for a result.
        "use std.console (Console, print)
use std.int (wrapping_add)

fn token(n: u64, fuel: u64) -> u64 <Alloc>
  decreases fuel
{
  if n % 2 == 0 and fuel > 0 { string(n, fuel - 1) } else { n }
}

fn string(n: u64, fuel: u64) -> u64 <Alloc>
  decreases fuel
{
  mut total: u64 = 0
  loop i in 0..3 {
    if fuel > 0 {
      (a, closed) = expression(n, fuel - 1)
      total = wrapping_add(total, a)
      if not closed { break }
    }
  }
  total
}

fn expression(n: u64, fuel: u64) -> (u64, bool) <Alloc>
  decreases fuel
{
  mut total: u64 = 0
  mut closed = false
  loop i in 0..3 {
    if fuel > 0 {
      total = wrapping_add(total, token(wrapping_add(n, 1), fuel - 1))
      if total > 100 {
        closed = true
        break
      }
    }
  }
  (total, closed)
}

fn main() <Console, Alloc> {
  mut total: u64 = 0
  loop i in 0..5 {
    total = wrapping_add(total, token(i, 6))
  }
  print(\"{total}\")
}
",
        "31\n",
    ),
    (
        // A function that calls itself and then runs a loop.
        "use std.console (Console, print)
use std.int (wrapping_add)

fn walk(n: u64) -> u64 <Alloc>
  decreases n
{
  if n == 0 {
    0
  } else {
    inner = walk(n - 1)
    mut total: u64 = inner
    loop i in 0..4 {
      total = wrapping_add(total, i)
      if total > 1000 { break }
    }
    total
  }
}

fn main() <Console, Alloc> {
  print(\"{walk(5)}\")
}
",
        "30\n",
    ),
    (
        // Two functions that call each other with no loop, where the return of
        // the call joins the branch that made none.
        "use std.console (Console, print)

fn even(n: u64) -> bool <Alloc>
  decreases n
{
  if n == 0 { true } else { not odd(n - 1) }
}

fn odd(n: u64) -> bool <Alloc>
  decreases n
{
  if n == 0 { false } else { not even(n - 1) }
}

fn main() <Console, Alloc> {
  print(\"{even(10)}\")
}
",
        "true\n",
    ),
];

fn functions_that_call_one_another_are_written_as_loops_and_branches_and_print_what_they_printed() {
    for (source, printed) in FUNCTIONS_THAT_CALL_ONE_ANOTHER {
        let program = after_the_pass(source.as_bytes());
        assert!(written_as_loops(&program), "{source}");
        let said = scalar::run(&program);
        assert_eq!(String::from_utf8(said.stdout).unwrap(), *printed, "{source}");
    }
}

/// Every module a test builds for WebAssembly is checked by `node` before it is
/// given back, as `valid_modules` says, so this is the check that does it: a
/// module that the engine takes for invalid is refused with its reason, and one
/// that it takes is not. The tests that run each module under `node` load it too,
/// and the tests that only build one are held to this.
fn a_module_of_wrong_types_is_refused_by_the_check_every_module_passes_and_a_valid_one_is_not() {
    if !node() {
        return;
    }
    // A module with a function that takes an i32 and is called with an i64.
    let wrong: &[u8] = &[
        0, 0x61, 0x73, 0x6D, 1, 0, 0, 0, // the header
        1, 9, 2, 0x60, 1, 0x7F, 0, 0x60, 1, 0x7E, 0, // two types: (i32) and (i64)
        3, 3, 2, 0, 1, // two functions
        10, 11, 2, 2, 0, 0x0B, 6, 0, 0x20, 0, 0x10, 0, 0x0B, // the second calls the first
    ];
    let reason = valid_modules::check(wrong).expect_err("a module of wrong types is refused");
    assert!(reason.contains("expected type i32"), "{reason}");
    let empty: &[u8] = &[0, 0x61, 0x73, 0x6D, 1, 0, 0, 0];
    assert_eq!(valid_modules::check(empty), Ok(()));
}

/// The elements of `[1, 2, 3]` are of the range `1..3`, and each literal was
/// held at 64 bits where it was written, so `repr(xs[0])`, which is `repr[u8]`,
/// was given a number of 64 bits for one of 8: the form was not well formed at
/// the call, the other targets read the low bits of a register, and a module
/// did not load: `call[2] expected type i32, found local.get of type i64`.
fn a_module_of_an_array_of_literals_given_to_a_function_of_the_type_of_its_elements_loads() {
    if !node() {
        return;
    }
    for source in [
        "use std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  xs = [1, 2, 3]\n  print(\"{xs}\")\n}\n",
        "use std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  xs = [1, 2, 3]\n  print(Repr.repr(xs[0]))\n  print(Repr.repr(xs[0]))\n}\n",
    ] {
        let program = after_the_pass(source.as_bytes());
        assert!(!scalar::run(&program).stdout.is_empty(), "{source}");
        agree(&program);
    }
}

/// An array of three whole numbers of a range, whose literals have it.
const RANGES: [(i128, i128); 8] = [
    (0, 255),
    (0, 65535),
    (0, 4294967295),
    (0, 9223372036854775807),
    (-128, 127),
    (-32768, 32767),
    (-2147483648, 2147483647),
    (-9223372036854775807, 9223372036854775807),
];

#[derive(Debug)]
struct Widths {
    source: String,
}

/// A program that makes arrays of literals of ranges of every width and sign,
/// and gives their elements to generic functions, as a result and an argument,
/// and prints them as text and as their own `repr`.
fn whole_numbers_of_every_width(g: &mut Gen) -> Widths {
    let mut arrays = Vec::new();
    for _ in 0..2 + g.below(2) {
        let (low, high) = *g.pick(&RANGES);
        let options = [low, high, 0.clamp(low, high), (low + 1).min(high), (high - 1).max(low)];
        let values: Vec<i128> = (0..3).map(|_| *g.pick(&options)).collect();
        arrays.push(values);
    }
    let mut body = String::new();
    for (i, values) in arrays.iter().enumerate() {
        let list: Vec<String> = values.iter().map(|v| v.to_string()).collect();
        body += &format!("  a{i} = [{}]\n  print(\"{{a{i}}}\")\n", list.join(", "));
    }
    for i in 0..arrays.len() {
        let at = g.below(3);
        body += &format!("  print(Repr.repr(keep(a{i}[{at}])))\n");
        let j = g.below(arrays.len());
        let other = g.below(3);
        body += &format!("  print(Repr.repr(second(a{i}[{at}], a{j}[{other}])))\n");
    }
    Widths {
        source: format!(
            "use std.console (Console, print)\n\nfn keep[T](x: take T) -> T {{ x }}\n\nfn second[A, B](a: A, b: take B) -> B {{ b }}\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
        ),
    }
}

fn a_module_of_generated_programs_with_whole_numbers_of_every_width_prints_what_the_evaluator_prints() {
    every_module_agrees(106, 10, whole_numbers_of_every_width, |case| case.source.as_bytes());
}

/// A function that makes `count` numbers, each its own, and adds them up after
/// all are made, so that all are alive at once, and ends with the low byte of
/// the sum as its status.
fn many_alive(count: u64) -> Program {
    let mut b = Builder::new();
    let values: Vec<Value> = (1..=count).map(|n| b.int(Bits::B64, n)).collect();
    let mut total = values[0];
    for v in &values[1..] {
        total = b.binary(Binary::Add, total, *v);
    }
    let status = b.narrow(total, Bits::B8);
    b.exit(status);
    b.ret(vec![]);
    let mut function = b.finish(&[]);
    function.name = "sum_of_many".to_string();
    Program {
        data: Vec::new(),
        functions: vec![function],
        main: 0,
    }
}

/// An engine takes about 50,000 locals in a function, and the backend gave each
/// value its own: a function of 60,000 additions, the far choice of the tests of
/// branches, gave a module that `node` refused with `local count too large`. A
/// local is the one of a value that is dead by the time another is made.
fn a_function_of_sixty_thousand_values_loads_and_ends_as_the_evaluator_says() {
    if !node() {
        return;
    }
    let program = crate::branches::far_choice();
    assert_eq!(scalar::check(&program), Ok(()));
    agree(&program);
}

/// The locals of a function are the most values of a kind alive at once, so a
/// function with fewer than an engine takes loads however many values it makes,
/// and one that needs more is refused when it is built, with its name and the
/// limit, and no module is written that an engine would not load.
fn a_function_with_fewer_live_values_than_an_engine_takes_locals_loads_and_one_with_more_is_refused() {
    if node() {
        let program = many_alive(40_000);
        assert_eq!(scalar::check(&program), Ok(()));
        agree(&program);
    }
    let program = many_alive(60_000);
    assert_eq!(scalar::check(&program), Ok(()));
    for target in modules() {
        let said = std::panic::catch_unwind(|| target.emit(&program))
            .err()
            .map(|p| match p.downcast::<String>() {
                Ok(message) => *message,
                Err(p) => p.downcast_ref::<&str>().map(|m| m.to_string()).unwrap_or_default(),
            })
            .expect("a function with more live values than locals is refused");
        assert!(said.contains("sum_of_many"), "{said}");
        assert!(said.contains("50000"), "{said}");
    }
}

/// Values share a local when they are not alive together, so a jump that gives
/// a block its parameters, which are carried round a loop, and swaps them, as
/// `rotating` says, is where a local that was shared would be given the wrong
/// value: each module prints what the evaluator prints.
fn a_module_of_a_jump_that_gives_its_parameters_as_if_all_were_copied_at_once_prints_what_the_evaluator_prints() {
    if !node() {
        return;
    }
    generate::check(107, 12, crate::targets::a_rotation, agree);
}

/// The same for the arguments of a call and its results, and a function that
/// passes its own parameters on in another order and has one alive across the
/// call.
fn a_module_of_a_call_that_gives_its_arguments_and_takes_its_results_as_if_all_were_copied_at_once_prints_what_the_evaluator_prints() {
    if !node() {
        return;
    }
    generate::check(108, 12, crate::targets::a_pass, agree);
}

/// A program that calls `Console.input` builds for WebAssembly with the
/// `console.read` import, reads UTF-8 JSON input, transforms it with
/// `std.text` and `std.html`, handles empty input cleanly, and runs under both
/// the generated Node.js host and a custom in-memory host (such as a standalone
/// WebAssembly runtime or a browser host).
fn a_program_that_reads_standard_input_imports_console_read_and_runs_under_node_and_custom_hosts() {
    if !node() {
        return;
    }
    let source = r#"use std.console (Console, input, print)
use std.deserialize (ReadError)
use std.html (article, h1, p, render, text)
use std.json (from_json)
use std.text (trim)

struct Card {
  title: str
  body: str
}

fn main() <Console, Alloc> {
  match input() {
    .none { print("empty") }
    .some(line) {
      r: Result[Card, ReadError] = from_json(line)
      match r {
        .ok(card) {
          title = trim(card.title)
          body = trim(card.body)
          page = render() {
            article {
              h1 { text(title) }
              p { text(body) }
            }
          }
          print("{page}")
        }
        .err(_) { print("invalid") }
      }
    }
  }
}
"#;
    let json_input = "{\"title\":\"  Caf\u{e9} & <Tea>  \",\"body\":\"  \\\"quoted\\\" \u{2014} ok  \"}\n";
    let expected_html = "<article><h1>Caf\u{e9} &amp; &lt;Tea&gt;</h1><p>&quot;quoted&quot; \u{2014} ok</p></article>\n";

    let custom_host = r#"
const fs = require("fs");
const [modulePath, payload] = process.argv.slice(1);
const bytes = fs.readFileSync(modulePath);
const input = Buffer.from(payload, "utf8");
let cursor = 0;
const chunks = [];
let memory;
const instance = new WebAssembly.Instance(new WebAssembly.Module(bytes), {
  console: {
    print(_to, address, length) {
      chunks.push(Buffer.from(new Uint8Array(memory.buffer, address, length)));
    },
    read(address, length) {
      const n = Math.min(length, input.length - cursor);
      if (n > 0) {
        new Uint8Array(memory.buffer, address, n).set(input.subarray(cursor, cursor + n));
        cursor += n;
      }
      return n;
    },
  },
});
memory = instance.exports.memory;
instance.exports.main();
process.stdout.write(Buffer.concat(chunks));
"#;

    for target in modules() {
        let (dir, output) = built(target, "card_render", source.as_bytes());
        assert!(output.status.success(), "{}", stderr(&output));
        let module_path = dir.join(target.executable_name("card_render"));
        let inspected = inspect(std::slice::from_ref(&module_path));
        let (_, imports) = inspected[0].split_once(' ').unwrap();
        assert_eq!(imports, "console.print:function,console.read:function");

        // 1. Generated Node.js host: UTF-8 JSON -> std.text.trim -> std.html.render.
        let ran = run_host_given(&dir, "card_render", json_input.as_bytes());
        assert_eq!(ran.status, 0);
        assert_eq!(
            String::from_utf8(ran.stdout).unwrap(),
            expected_html,
            "{}",
            target.name()
        );

        // 2. Generated Node.js host: empty input -> EOF (.none).
        let empty = run_host_given(&dir, "card_render", b"");
        assert_eq!(empty.status, 0);
        assert_eq!(empty.stdout, b"empty\n", "{}", target.name());

        // 3. Generated Node.js host: empty line -> .some("") -> JSON parse error handled cleanly.
        let blank = run_host_given(&dir, "card_render", b"\n");
        assert_eq!(blank.status, 0);
        assert_eq!(blank.stdout, b"invalid\n", "{}", target.name());

        // 4. External in-memory host (no stdin, no generated JS loader).
        let custom = crate::clock::output_within(
            Command::new("node")
                .arg("-e")
                .arg(custom_host)
                .arg(&module_path)
                .arg(json_input),
            true,
        )
        .unwrap();
        assert!(custom.status.success(), "{}", stderr(&custom));
        assert_eq!(
            String::from_utf8(custom.stdout).unwrap(),
            expected_html,
            "custom host {}",
            target.name()
        );

        // 5. External host returning -1 on I/O error traps and exits cleanly with status 1.
        let failing_host = r#"
const fs = require("fs");
const [modulePath] = process.argv.slice(1);
const bytes = fs.readFileSync(modulePath);
const instance = new WebAssembly.Instance(new WebAssembly.Module(bytes), {
  console: {
    print() {},
    read() { return -1; },
  },
});
try {
  instance.exports.main();
  process.exitCode = 0;
} catch (error) {
  const status = instance.exports.status();
  if (status < 0) throw error;
  process.exitCode = status;
}
"#;
        let failed = crate::clock::output_within(
            Command::new("node")
                .arg("-e")
                .arg(failing_host)
                .arg(&module_path),
            true,
        )
        .unwrap();
        assert_eq!(
            failed.status.code(),
            Some(1),
            "expected status 1 on console.read -1, got {:?}: {}",
            failed.status.code(),
            stderr(&failed)
        );
    }
}

/// A program that uses both `Console.input` and `Entropy.fill` imports
/// `console.print`, `console.read`, and `entropy.fill` in order and calls all
/// three cleanly under `node`, exercising shifted import indices.
fn a_module_with_console_input_and_entropy_calls_both_imports_cleanly() {
    if !node() {
        return;
    }
    let source = r#"use std.console (Console, input, print)
use std.entropy (Entropy, fill)
use std.text (hex)

fn main() <Console, Entropy, Alloc> {
  prefix = match input() {
    .some(s) { s }
    .none { "none" }
  }
  mut bytes: List[Byte] = [0, 0, 0, 0, 0, 0, 0, 0]
  fill(mut bytes)
  mut line = "{prefix}:"
  loop b in bytes {
    line = "{line}{hex(b, width: 2, letters: .lower)}"
  }
  print(line)
}
"#;
    for target in modules() {
        let (dir, output) = built(target, "input_and_entropy", source.as_bytes());
        assert!(output.status.success(), "{}", stderr(&output));
        let module_path = dir.join(target.executable_name("input_and_entropy"));
        let inspected = inspect(std::slice::from_ref(&module_path));
        let (_, imports) = inspected[0].split_once(' ').unwrap();
        assert_eq!(
            imports,
            "console.print:function,console.read:function,entropy.fill:function"
        );
        let ran = run_host_given(&dir, "input_and_entropy", b"nonce\n");
        assert_eq!(ran.status, 0);
        let line = String::from_utf8(ran.stdout).unwrap();
        let hex_part = line
            .strip_prefix("nonce:")
            .and_then(|s| s.strip_suffix('\n'))
            .unwrap_or_else(|| panic!("unexpected output: {line:?}"));
        assert_eq!(hex_part.len(), 16, "{line:?}");
        assert!(
            hex_part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "{line:?}"
        );
    }
}

/// A WebAssembly module imports `sql.send` and `sql.take` if and only if the
/// program installs `std.sql.host()`, and the default generated JS host returns
/// `-38` which `std.sql.host()` maps to `Error.storage(...)`.
fn a_module_imports_sql_send_and_take_if_and_only_if_sql_host_is_installed() {
    if !node() {
        return;
    }
    let with_host = br#"use std.console (Console, print)
use std.sql (Error, Sql, Table, all, from, host, table)

struct Item {
  id: Int
}

fn run() -> Result[List[Item], Error] <Sql, Alloc> {
  items: Table[Item] = table("items")
  from(items) |> all()
}

fn main() <Console, Alloc> {
  res = host { run() }
  match res {
    .ok(_) { print("ok") }
    .err(.storage(msg)) { print("storage:{msg}") }
    .err(e) { print("other:{e}") }
  }
}
"#;
    let without_host = br#"use std.console (Console, print)
use std.sql (Error, Sql, Table, all, from, insert, memory, table)

struct Item {
  id: Int
}

fn run() -> Result[List[Item], Error] <Sql, Alloc> {
  items: Table[Item] = table("items")
  try insert(items, Item(id: 7))
  from(items) |> all()
}

fn main() <Console, Alloc> {
  res = memory { run() }
  match res {
    .ok(rows) { print("rows:{rows.size}") }
    .err(e) { print("err:{e}") }
  }
}
"#;
    for target in modules() {
        let (dir_with, out_with) = built(target, "sql_with_host", with_host);
        assert!(out_with.status.success(), "{}", stderr(&out_with));
        let path_with = dir_with.join(target.executable_name("sql_with_host"));

        let (dir_without, out_without) = built(target, "sql_without_host", without_host);
        assert!(out_without.status.success(), "{}", stderr(&out_without));
        let path_without = dir_without.join(target.executable_name("sql_without_host"));

        let inspected = inspect(&[path_with, path_without]);
        let (_, imports_with) = inspected[0].split_once(' ').unwrap();
        let (_, imports_without) = inspected[1].split_once(' ').unwrap();
        assert!(
            imports_with.contains("sql.send:function")
                && imports_with.contains("sql.take:function"),
            "expected sql.send and sql.take imports, got: {imports_with}"
        );
        assert!(
            !imports_without.contains("sql.send") && !imports_without.contains("sql.take"),
            "did not expect sql imports without std.sql.host(), got: {imports_without}"
        );

        let ran = run_host(&dir_with, "sql_with_host");
        assert_eq!(ran.status, 0);
        let stdout = String::from_utf8(ran.stdout).unwrap();
        assert!(
            stdout.contains("storage:this machine has no host that answers sql"),
            "expected -38 to map to Error.storage, got: {stdout}"
        );
    }
}

/// Compiles a program using `std.sql.host()` and runs it under a custom `node`
/// host exercising `execute`, `query` (with all `Value` variants), `transaction`
/// (both commit and rollback), JSON `Error` responses, and negative `sql.send`
/// return codes (`-1` -> `Error.storage`), asserting serialized `params` and
/// transaction ids (`tx`) on the wire.
fn std_sql_host_runs_queries_values_transactions_and_errors_under_a_node_host() {
    if !node() {
        return;
    }
    let source = br#"use std.console (Console, print)
use std.sql (Error, Sql, Table, all, delete, from, host, insert, table, transaction)

struct Record {
  id: Int
  count: u64
  active: bool
  name: str
  note: Option[str]
}

fn exercise() <Console, Sql, Alloc> {
  records: Table[Record] = table("records")

  // 1. execute (insert with all Value variants)
  match insert(records, Record(id: -42, count: 99, active: true, name: "ada", note: .none)) {
    .ok(_) { print("insert:ok") }
    .err(e) { print("insert:err:{e}") }
  }

  // 2. query (returns row with all Value variants)
  match from(records) |> all() {
    .ok(rows) {
      print("query:count={rows.size}")
      if rows.size == 1 {
        r = rows[0]
        note_str = match r.note {
          .some(s) { s }
          .none { "none" }
        }
        print("row:id={r.id},count={r.count},active={r.active},name={r.name},note={note_str}")
      }
    }
    .err(e) { print("query:err:{e}") }
  }

  // 3. transaction commit path
  tx_ok: Result[Int, Error] = transaction {
    try insert(records, Record(id: 2, count: 10, active: false, name: "bob", note: .some("hi")))
    .ok(2)
  }
  match tx_ok {
    .ok(v) { print("tx_commit:ok={v}") }
    .err(e) { print("tx_commit:err:{e}") }
  }

  // 4. transaction rollback path
  tx_rb: Result[Int, Error] = transaction {
    try insert(records, Record(id: 3, count: 1, active: true, name: "eve", note: .none))
    .err(.query("abort_me"))
  }
  match tx_rb {
    .ok(v) { print("tx_rollback:ok={v}") }
    .err(.query(msg)) { print("tx_rollback:err={msg}") }
    .err(e) { print("tx_rollback:other={e}") }
  }

  // 5. host returns negative error code (-1) -> Error.storage
  match from(records) |> delete() {
    .ok(n) { print("neg:ok={n}") }
    .err(.storage(msg)) { print("neg:storage={msg}") }
    .err(e) { print("neg:other={e}") }
  }

  // 6. host returns structured JSON Error (.query)
  match from(records) |> all() {
    .ok(_) { print("json_err:ok") }
    .err(.query(msg)) { print("json_err:query={msg}") }
    .err(e) { print("json_err:other={e}") }
  }
}

fn main() <Console, Alloc> {
  host { exercise() }
}
"#;

    let custom_host = r#"
"use strict";
const assert = require("assert");
const fs = require("fs");
const modulePath = process.argv[2];
const bytes = fs.readFileSync(modulePath);
let memory;
let pending = Buffer.alloc(0);
const requests = [];
let queryCall = 0;

const imports = {
  console: {
    print(to, address, length) {
      const text = new Uint8Array(memory.buffer, address, length);
      fs.writeSync(to, text, 0, length);
    },
  },
  sql: {
    send(address, length) {
      const raw = Buffer.from(new Uint8Array(memory.buffer, address, length)).toString("utf8");
      const req = JSON.parse(raw);
      requests.push(req);
      let resp;
      if (req.op === "execute" && req.sql.startsWith("DELETE")) {
        pending = Buffer.alloc(0);
        return -1;
      } else if (req.op === "execute") {
        resp = { ok: 1 };
      } else if (req.op === "query") {
        queryCall += 1;
        if (queryCall === 1) {
          resp = {
            ok: [
              {
                columns: [
                  { name: "id", value: { integer: -42 } },
                  { name: "count", value: { unsigned: 99 } },
                  { name: "active", value: { boolean: true } },
                  { name: "name", value: { text: "ada" } },
                  { name: "note", value: "null" },
                ],
              },
            ],
          };
        } else {
          resp = { err: { query: "boom" } };
        }
      } else if (req.op === "begin") {
        resp = { ok: requests.length };
      } else if (req.op === "commit" || req.op === "rollback") {
        resp = { ok: null };
      } else {
        return -38;
      }
      pending = Buffer.from(JSON.stringify(resp), "utf8");
      return pending.length;
    },
    take(address, length) {
      new Uint8Array(memory.buffer, address, length).set(pending.subarray(0, length));
      pending = Buffer.alloc(0);
    },
  },
};

const instance = new WebAssembly.Instance(new WebAssembly.Module(bytes), imports);
memory = instance.exports.memory;
instance.exports.main();

assert.deepStrictEqual(requests[0].params, [
  { integer: -42 },
  { unsigned: 99 },
  { boolean: true },
  { text: "ada" },
  "null",
]);
assert.strictEqual(requests[4].op, "commit");
assert.strictEqual(requests[4].tx, 3);
assert.strictEqual(requests[7].op, "rollback");
assert.strictEqual(requests[7].tx, 6);

const ops = requests.map((r) => r.op).join(",");
process.stdout.write("OPS:" + ops + "\n");
"#;

    for target in modules() {
        let (dir, out) = built(target, "sql_host_e2e", source);
        assert!(out.status.success(), "{}", stderr(&out));
        let module_path = dir.join(target.executable_name("sql_host_e2e"));
        let host_js = dir.join("custom_host.js");
        std::fs::write(&host_js, custom_host).unwrap();
        let output = crate::clock::output_within(
            Command::new("node")
                .arg(&host_js)
                .arg(&module_path)
                .current_dir(&dir),
            true,
        )
        .unwrap();
        assert!(
            output.status.success(),
            "custom host failed: {}",
            stderr(&output)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            lines,
            vec![
                "insert:ok",
                "query:count=1",
                "row:id=-42,count=99,active=true,name=ada,note=none",
                "tx_commit:ok=2",
                "tx_rollback:err=abort_me",
                "neg:storage=the host refused the sql request (-1)",
                "json_err:query=boom",
                "OPS:execute,query,begin,execute,commit,begin,execute,rollback,execute,query",
            ],
            "unexpected output:\n{stdout}"
        );
    }
}

/// A module using both `Console.input` and `std.sql.host()` imports
/// `console.print`, `console.read`, `sql.send`, and `sql.take` in order and
/// executes both cleanly under a custom `node` host.
fn a_module_with_console_input_and_sql_host_imports_all_four_cleanly() {
    if !node() {
        return;
    }
    let source = br#"use std.console (Console, input, print)
use std.sql (Error, Sql, Table, all, from, host, insert, table)

struct Note {
  body: str
}

fn save_and_count(text: str) -> Result[Nat, Error] <Sql, Alloc> {
  notes: Table[Note] = table("notes")
  try insert(notes, Note(body: text))
  rows = try (from(notes) |> all())
  .ok(rows.size)
}

fn main() <Console, Alloc> {
  line = match input() {
    .some(s) { s }
    .none { "" }
  }
  res = host { save_and_count(line) }
  match res {
    .ok(n) { print("saved:{line}:{n}") }
    .err(e) { print("err:{e}") }
  }
}
"#;
    let custom_host = r#"
"use strict";
const assert = require("assert");
const fs = require("fs");
const modulePath = process.argv[2];
const bytes = fs.readFileSync(modulePath);
const stdinBuf = Buffer.from("hello-sql\n", "utf8");
let cursor = 0;
let memory;
let pending = Buffer.alloc(0);
const seen = [];

const imports = {
  console: {
    print(to, address, length) {
      fs.writeSync(to, new Uint8Array(memory.buffer, address, length), 0, length);
    },
    read(address, length) {
      const n = Math.min(length, stdinBuf.length - cursor);
      if (n > 0) {
        new Uint8Array(memory.buffer, address, n).set(stdinBuf.subarray(cursor, cursor + n));
        cursor += n;
      }
      return n;
    },
  },
  sql: {
    send(address, length) {
      const req = JSON.parse(
        Buffer.from(new Uint8Array(memory.buffer, address, length)).toString("utf8")
      );
      seen.push(req);
      const resp =
        req.op === "execute"
          ? { ok: 1 }
          : { ok: [{ columns: [{ name: "body", value: { text: "hello-sql" } }] }] };
      pending = Buffer.from(JSON.stringify(resp), "utf8");
      return pending.length;
    },
    take(address, length) {
      new Uint8Array(memory.buffer, address, length).set(pending.subarray(0, length));
      pending = Buffer.alloc(0);
    },
  },
};

const instance = new WebAssembly.Instance(new WebAssembly.Module(bytes), imports);
memory = instance.exports.memory;
instance.exports.main();
assert.deepStrictEqual(seen[0].params, [{ text: "hello-sql" }]);
"#;

    for target in modules() {
        let (dir, out) = built(target, "console_and_sql_host", source);
        assert!(out.status.success(), "{}", stderr(&out));
        let module_path = dir.join(target.executable_name("console_and_sql_host"));
        let inspected = inspect(std::slice::from_ref(&module_path));
        let (_, imports) = inspected[0].split_once(' ').unwrap();
        assert_eq!(
            imports,
            "console.print:function,console.read:function,sql.send:function,sql.take:function"
        );
        let host_js = dir.join("custom_host.js");
        std::fs::write(&host_js, custom_host).unwrap();
        let output = crate::clock::output_within(
            Command::new("node")
                .arg(&host_js)
                .arg(&module_path)
                .current_dir(&dir),
            true,
        )
        .unwrap();
        assert!(
            output.status.success(),
            "custom host failed: {}",
            stderr(&output)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "saved:hello-sql:1\n"
        );
    }
}

/// A WebAssembly module imports `telemetry.emit` when logging under
/// `std.telemetry.host()`, omits `span_enter`/`span_exit` when no spans are
/// used, and imports nothing from `telemetry` without `host()`. Default
/// generated `node` stubs are no-ops.
fn a_module_imports_telemetry_if_and_only_if_telemetry_host_is_installed() {
    if !node() {
        return;
    }
    let with_host_log_only = br#"use std.console (Console, print)
use std.telemetry

fn main() <Console, Alloc> {
  telemetry.host {
    telemetry.info("only-log", [])
  }
  print("log-only")
}
"#;
    let without_host = br#"use std.console (Console, print)
use std.telemetry

fn main() <Console, Alloc> {
  got = telemetry.capture {
    telemetry.span("op", []) {
      telemetry.info("hi", [])
    }
  }
  print("cap:{got.spans.size}:{got.events.size}")
}
"#;
    for target in modules() {
        let (dir_log, out_log) = built(target, "telemetry_host_log", with_host_log_only);
        assert!(out_log.status.success(), "{}", stderr(&out_log));
        let path_log = dir_log.join(target.executable_name("telemetry_host_log"));

        let (dir_cap, out_cap) = built(target, "telemetry_capture_module", without_host);
        assert!(out_cap.status.success(), "{}", stderr(&out_cap));
        let path_cap = dir_cap.join(target.executable_name("telemetry_capture_module"));

        let inspected = inspect(&[path_log, path_cap]);
        let (_, imports_log) = inspected[0].split_once(' ').unwrap();
        let (_, imports_cap) = inspected[1].split_once(' ').unwrap();

        assert!(
            imports_log.contains("telemetry.emit:function")
                && !imports_log.contains("telemetry.span_enter")
                && !imports_log.contains("telemetry.span_exit"),
            "expected only telemetry.emit for log-only host module, got: {imports_log}"
        );
        assert!(
            !imports_cap.contains("telemetry."),
            "did not expect telemetry imports without host(), got: {imports_cap}"
        );

        let ran_log = run_host(&dir_log, "telemetry_host_log");
        assert_eq!(ran_log.status, 0);
        assert_eq!(String::from_utf8(ran_log.stdout).unwrap(), "log-only\n");
    }
}

/// Compiles a program using `std.telemetry.host()` and runs it under both the
/// default generated `node` stub and a custom `node` host that parses every
/// JSON payload from `telemetry.emit` and `telemetry.span_enter`, assigns host
/// span ids, and verifies balanced `telemetry.span_exit` calls, parent linkage,
/// and attribute encoding.
fn std_telemetry_host_bridges_logs_and_nested_spans_to_node_host() {
    if !node() {
        return;
    }
    let source = br#"use std.console (Console, print)
use std.telemetry (Log, Trace)
use std.telemetry

fn handle_item(id: str) -> Int <Log, Trace, Alloc> {
  telemetry.debug("before", [])
  telemetry.span("handle_item", [telemetry.attr("item.id", id)]) {
    telemetry.info("processing item", [
      telemetry.attr("item.id", id),
      telemetry.attr_int("attempt", 3),
      telemetry.attr_bool("retry", false),
    ])
    telemetry.span("db.query", [telemetry.attr("table", "items")]) {
      telemetry.warn("slow", [])
      telemetry.error("failed", [telemetry.attr("reason", "timeout")])
      123
    }
  }
}

fn main() <Console, Alloc> {
  v = telemetry.host { handle_item("42") }
  print("done:{v}")
}
"#;

    let custom_host = r#"
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
let memory;
let nextSpanId = 101;
const timeline = [];
const imports = {
  console: {
    print(to, address, length) {
      fs.writeSync(to, new Uint8Array(memory.buffer, address, length));
    },
  },
  telemetry: {
    emit(address, length) {
      const payload = JSON.parse(
        Buffer.from(new Uint8Array(memory.buffer, address, length)).toString("utf8")
      );
      timeline.push({ kind: "emit", payload });
    },
    span_enter(address, length) {
      const payload = JSON.parse(
        Buffer.from(new Uint8Array(memory.buffer, address, length)).toString("utf8")
      );
      const id = nextSpanId++;
      timeline.push({ kind: "enter", id, payload });
      return id;
    },
    span_exit(spanId) {
      timeline.push({ kind: "exit", id: spanId });
    },
  },
};

const instance = new WebAssembly.Instance(new WebAssembly.Module(bytes), imports);
memory = instance.exports.memory;
instance.exports.main();

assert.strictEqual(timeline.length, 8);
assert.deepStrictEqual(timeline[0], {
  kind: "emit",
  payload: {
    type: "log",
    severity: "DEBUG",
    severityNumber: 5,
    message: "before",
    attributes: {},
  },
});
assert.deepStrictEqual(timeline[1], {
  kind: "enter",
  id: 101,
  payload: {
    type: "span_start",
    name: "handle_item",
    attributes: { "item.id": "42" },
  },
});
assert.deepStrictEqual(timeline[2], {
  kind: "emit",
  payload: {
    type: "log",
    severity: "INFO",
    severityNumber: 9,
    message: "processing item",
    spanId: 101,
    attributes: { "item.id": "42", attempt: 3, retry: false },
  },
});
assert.deepStrictEqual(timeline[3], {
  kind: "enter",
  id: 102,
  payload: {
    type: "span_start",
    parentSpanId: 101,
    name: "db.query",
    attributes: { table: "items" },
  },
});
assert.deepStrictEqual(timeline[4], {
  kind: "emit",
  payload: {
    type: "log",
    severity: "WARN",
    severityNumber: 13,
    message: "slow",
    spanId: 102,
    attributes: {},
  },
});
assert.deepStrictEqual(timeline[5], {
  kind: "emit",
  payload: {
    type: "log",
    severity: "ERROR",
    severityNumber: 17,
    message: "failed",
    spanId: 102,
    attributes: { reason: "timeout" },
  },
});
assert.deepStrictEqual(timeline[6], { kind: "exit", id: 102 });
assert.deepStrictEqual(timeline[7], { kind: "exit", id: 101 });
"#;

    for target in modules() {
        let (dir, out) = built(target, "telemetry_host_e2e", source);
        assert!(out.status.success(), "{}", stderr(&out));
        let module_path = dir.join(target.executable_name("telemetry_host_e2e"));
        let inspected = inspect(std::slice::from_ref(&module_path));
        let (_, imports) = inspected[0].split_once(' ').unwrap();
        assert!(
            imports.contains("telemetry.emit:function")
                && imports.contains("telemetry.span_enter:function")
                && imports.contains("telemetry.span_exit:function"),
            "expected all three telemetry imports, got: {imports}"
        );
        let ran_default = run_host(&dir, "telemetry_host_e2e");
        assert_eq!(ran_default.status, 0);
        assert_eq!(String::from_utf8(ran_default.stdout).unwrap(), "done:123\n");

        let host_js = dir.join("custom_telemetry_host.js");
        std::fs::write(&host_js, custom_host).unwrap();
        let output = crate::clock::output_within(
            Command::new("node")
                .arg(&host_js)
                .arg(&module_path)
                .current_dir(&dir),
            true,
        )
        .unwrap();
        assert!(
            output.status.success(),
            "custom telemetry host failed: {}",
            stderr(&output)
        );
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "done:123\n");
    }
}


