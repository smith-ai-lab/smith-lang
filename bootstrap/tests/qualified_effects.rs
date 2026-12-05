//! Module-qualified effect names in signatures, function types, effect groups,
//! and `with` handlers (`<console.Console>`, `<c.Console>`,
//! `fn(str) <console.Console>`, `with console.Console(...)`).

use smith::timings::Timings;
use smith::{Project, check, check_project_timed, compile, lower, lower_project};

use crate::Test;
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "qualified_effects_in_signatures_groups_and_traits_match_direct_imports",
        qualified_effects_in_signatures_groups_and_traits_match_direct_imports,
    ),
    (
        "qualified_effects_in_function_types_and_aliases_match_direct_imports",
        qualified_effects_in_function_types_and_aliases_match_direct_imports,
    ),
    (
        "qualified_effects_in_with_handlers_and_project_modules",
        qualified_effects_in_with_handlers_and_project_modules,
    ),
    (
        "private_missing_unimported_and_duplicate_qualified_effects_are_refused",
        private_missing_unimported_and_duplicate_qualified_effects_are_refused,
    ),
];

fn printed(program: &smith::scalar::Program) -> Vec<u8> {
    smith::scalar::run(program).stdout
}

fn check_project(
    source: &[u8],
    modules: &[(&str, &str)],
) -> Result<Vec<smith::diag::Error>, Vec<smith::diag::Error>> {
    let files = |name: &str| {
        modules
            .iter()
            .find(|(m, _)| *m == name)
            .map(|(_, s)| s.to_string())
    };
    let project = Project {
        entry: None,
        files: &files,
    };
    check_project_timed(source, &project, &mut Timings::new())
}

fn assert_same_program(qualified: &str, direct: &str, expected: &[u8]) {
    let warnings = check(qualified.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{qualified}"));
    assert!(
        warnings.is_empty(),
        "unexpected warnings for qualified effects: {warnings:?}"
    );
    let prog_q = lower(qualified.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{qualified}"));
    let prog_d = lower(direct.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{direct}"));
    assert_eq!(printed(&prog_q), expected, "qualified output mismatch");
    assert_eq!(printed(&prog_d), expected, "direct output mismatch");
    let target = any();
    let bytes_q = compile(qualified.as_bytes(), target)
        .unwrap_or_else(|e| panic!("{e:?}\n{qualified}"));
    let bytes_d =
        compile(direct.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}\n{direct}"));
    assert_eq!(
        bytes_q, bytes_d,
        "qualified effect produced different executable bytes than direct import"
    );
}

fn qualified_effects_in_signatures_groups_and_traits_match_direct_imports() {
    let qualified = "\
use std (console)

fn main() <console.Console> {
  console.print(\"hi\")
}
";
    let direct = "\
use std.console (Console, print)

fn main() <Console> {
  print(\"hi\")
}
";
    assert_same_program(qualified, direct, b"hi\n");

    // Multiple qualified effects, effect groups, traits/impls, and returning main.
    let qualified_rich = "\
use std (console, fs)

effects Io = <console.Console, Alloc>

trait Say[T] {
  fn say(x: T) <console.Console>
}

struct Msg {
  body: str
}

impl Say[Msg] {
  fn say(x: Msg) <console.Console> {
    console.print(x.body)
  }
}

fn announce(m: Msg) <Io> {
  Say.say(m)
  tag = \"done:{m.body}\"
  console.print(tag)
}

fn main() -> Result[(), fs.Error] <console.Console, fs.Fs, Alloc> {
  announce(Msg(body: \"ok\"))
  if false {
    _ = try fs.read_text(\"never\")
  }
  .ok(())
}
";
    let direct_rich = "\
use std.console (Console, print)
use std.fs (Error, Fs, read_text)

effects Io = <Console, Alloc>

trait Say[T] {
  fn say(x: T) <Console>
}

struct Msg {
  body: str
}

impl Say[Msg] {
  fn say(x: Msg) <Console> {
    print(x.body)
  }
}

fn announce(m: Msg) <Io> {
  Say.say(m)
  tag = \"done:{m.body}\"
  print(tag)
}

fn main() -> Result[(), Error] <Console, Fs, Alloc> {
  announce(Msg(body: \"ok\"))
  if false {
    _ = try read_text(\"never\")
  }
  .ok(())
}
";
    assert_same_program(qualified_rich, direct_rich, b"ok\ndone:ok\n");
}

fn qualified_effects_in_function_types_and_aliases_match_direct_imports() {
    let qualified = "\
use std.console as c

fn run_with(f: fn(str) <c.Console>, text: str) <c.Console, Alloc> {
  c.Console(
    print: fn(msg, end, to) { c.print(msg, end: end, to: to) },
    input: fn(prompt) { c.input(prompt) },
    body: { f(text) },
  )
}

fn main() <c.Console, Alloc> {
  run_with(fn(s) { c.print(s) }, \"aliased\")
}
";
    let direct = "\
use std.console (Console, input, print)

fn run_with(f: fn(str) <Console>, text: str) <Console, Alloc> {
  Console(
    print: fn(msg, end, to) { print(msg, end: end, to: to) },
    input: fn(prompt) { input(prompt) },
    body: { f(text) },
  )
}

fn main() <Console, Alloc> {
  run_with(fn(s) { print(s) }, \"aliased\")
}
";
    assert_same_program(qualified, direct, b"aliased\n");
}

fn qualified_effects_in_with_handlers_and_project_modules() {
    // `with console.Console(...)` handler matches direct `with Console(...)`.
    let qualified_with = "\
use std (console)

fn greet() <console.Console> {
  console.print(\"captured\")
}

fn main() <console.Console, Alloc> {
  with console.Console(
    print: fn(text, end, to) { console.print(text, end: \"!\") },
    input: fn(prompt) { console.input(prompt) },
  )
  greet()
}
";
    let direct_with = "\
use std.console (Console, input, print)

fn greet() <Console> {
  print(\"captured\")
}

fn main() <Console, Alloc> {
  with Console(
    print: fn(text, end, to) { print(text, end: \"!\") },
    input: fn(prompt) { input(prompt) },
  )
  greet()
}
";
    assert_same_program(qualified_with, direct_with, b"captured!");

    // Project-defined effect in another module: signature, function type,
    // `with` handler, and unused-module tracking (module used only for effect).
    let clock_mod = "\
pub effect Clock {
  pub fn tick() -> i32
}
";
    let main_qualified = "\
use std (console)
use clock

fn run_clock[T](body: fn() -> T <clock.Clock>) -> T {
  clock.Clock(tick: { 42 }, body: body)
}

fn read_tick() -> i32 <clock.Clock> {
  clock.tick()
}

fn main() <console.Console, Alloc> {
  a = run_clock { read_tick() }
  with clock.Clock(tick: { 7 })
  b = read_tick()
  console.print(\"{a},{b}\")
}
";
    let files = [("clock", clock_mod)];
    let warnings = check_project(main_qualified.as_bytes(), &files)
        .unwrap_or_else(|e| panic!("{e:?}\n{main_qualified}"));
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    let prog = lower_project(main_qualified.as_bytes(), &files)
        .unwrap_or_else(|e| panic!("{e:?}\n{main_qualified}"));
    assert_eq!(printed(&prog), b"42,7\n");

    // Module imported ONLY to name an effect in a signature counts as used.
    let effect_only = "\
use std (console)
use std.console (print)

fn main() <console.Console> {
  print(\"hi\")
}
";
    let warnings_only = check(effect_only.as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}\n{effect_only}"));
    assert!(
        warnings_only.is_empty(),
        "module used only in effect signature should not warn as unused: {warnings_only:?}"
    );
}

fn private_missing_unimported_and_duplicate_qualified_effects_are_refused() {
    // 1. Private effect in another module.
    let secret_mod = "\
effect Secret {
  fn peek() -> i32
}
pub fn ok() -> i32 { 1 }
";
    let use_private = "\
use secret

fn helper() <secret.Secret> {}

fn main() {
  _ = secret.ok()
}
";
    let errs = check_project(use_private.as_bytes(), &[("secret", secret_mod)])
        .expect_err("private qualified effect must be refused");
    assert!(
        errs.iter().any(|e| e.message.contains("Secret")),
        "expected error naming Secret, got: {errs:?}"
    );
    assert!(
        errs.iter().all(|e| !e.message.contains('@')),
        "internal @ name leaked: {errs:?}"
    );

    // 2. Missing effect in an imported module.
    let use_missing = "\
use std (console)

fn main() <console.Nope> {
  console.print(\"hi\")
}
";
    let errs = check(use_missing.as_bytes()).expect_err("missing qualified effect must be refused");
    assert!(
        errs.iter().any(|e| e.message.contains("Nope")),
        "expected error naming Nope, got: {errs:?}"
    );
    assert!(
        errs.iter().all(|e| !e.message.contains('@')),
        "internal @ name leaked: {errs:?}"
    );

    // 3. Exported non-effect item named in effect position.
    let use_non_effect = "\
use std (console)

fn main() <console.print> {
  console.print(\"hi\")
}
";
    let errs = check(use_non_effect.as_bytes())
        .expect_err("non-effect qualified item in effect list must be refused");
    assert!(
        errs.iter().any(|e| e.message.contains("console.print")),
        "expected error naming console.print, got: {errs:?}"
    );
    assert!(
        errs.iter().all(|e| !e.message.contains('@')),
        "internal @ name leaked: {errs:?}"
    );

    // 4. Unimported module qualifier.
    let use_unimported = "\
fn main() <ghost.Console> {}
";
    let errs =
        check(use_unimported.as_bytes()).expect_err("unimported module qualifier must be refused");
    assert!(
        errs.iter().any(|e| e.message.contains("ghost")),
        "expected error naming ghost, got: {errs:?}"
    );
    assert!(
        errs.iter().all(|e| !e.message.contains('@')),
        "internal @ name leaked: {errs:?}"
    );

    // 5. Duplicate qualified effects (both repeated qualified and mixed qualified/unqualified).
    let dup_qualified = "\
use std (console)

fn main() <console.Console, console.Console> {
  console.print(\"hi\")
}
";
    let errs =
        check(dup_qualified.as_bytes()).expect_err("duplicate qualified effect must be refused");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("already listed") && !e.message.contains('@')),
        "expected clean duplicate error, got: {errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.fix.as_deref() == Some("write `<console.Console>`")),
        "expected valid qualified fix, got: {errs:?}"
    );

    let dup_mixed = "\
use std (console)
use std.console (Console)

fn main() <console.Console, Console> {
  console.print(\"hi\")
}
";
    let errs = check(dup_mixed.as_bytes())
        .expect_err("mixed qualified and unqualified duplicate effect must be refused");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("already listed") && !e.message.contains('@')),
        "expected clean mixed duplicate error, got: {errs:?}"
    );

    // 6. Duplicate qualified effects inside an `effects` group.
    let dup_group_qualified = "\
use std (console)

effects Io = <console.Console, console.Console>

fn main() <Io> {
  console.print(\"hi\")
}
";
    let errs = check(dup_group_qualified.as_bytes())
        .expect_err("duplicate qualified effect in group must be refused");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("already listed") && !e.message.contains('@')),
        "expected clean group duplicate error, got: {errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.fix.as_deref() == Some("write `<console.Console>`")),
        "expected valid qualified group fix, got: {errs:?}"
    );

    let dup_group_mixed = "\
use std (console)
use std.console (Console)

effects Io = <console.Console, Console>

fn main() <Io> {
  console.print(\"hi\")
}
";
    let errs = check(dup_group_mixed.as_bytes())
        .expect_err("mixed qualified and unqualified duplicate effect in group must be refused");
    assert!(
        errs.iter()
            .any(|e| e.message.contains("already listed") && !e.message.contains('@')),
        "expected clean mixed group duplicate error, got: {errs:?}"
    );
}
