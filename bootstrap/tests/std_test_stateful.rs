//! Stateful model-based command-sequence testing and trace shrinking
//! (`StateMachine`, `draw_weighted`, `stateful`) in `std.test`.

use smith::{lower, scalar};

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "stateful_weighted_state_conditioned_generation_and_preconditions",
        stateful_weighted_state_conditioned_generation_and_preconditions,
    ),
    (
        "stateful_checks_initial_step_and_post_step_invariants",
        stateful_checks_initial_step_and_post_step_invariants,
    ),
    (
        "stateful_shrinks_20_plus_step_sequence_to_minimal_3_step_reproducer",
        stateful_shrinks_20_plus_step_sequence_to_minimal_3_step_reproducer,
    ),
    (
        "stateful_shrinks_2_step_reproducer_and_text_arguments",
        stateful_shrinks_2_step_reproducer_and_text_arguments,
    ),
    (
        "stateful_deterministic_replay_by_seed",
        stateful_deterministic_replay_by_seed,
    ),
];

pub const MACHINE: &[Test] = &[(
    "smith_test_runs_stateful_command_sequences",
    smith_test_runs_stateful_command_sequences,
)];

fn run_smith(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(
        out.status,
        0,
        "program exited with {}:\nstdout:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stateful_weighted_state_conditioned_generation_and_preconditions() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)
use std.test (
  ChoiceTape,
  Failed,
  Gen,
  StateMachine,
  choice_tape,
  draw_weighted,
  expect,
  int_range,
  stateful,
)

struct StackMachine {}

struct StackState {
  items: List[Int]
  model_len: Nat
}

enum StackCmd {
  push_val: Int
  pop_val
  clear
}

impl StateMachine[StackMachine, StackState, StackCmd] {
  fn init(m: StackMachine) -> StackState <Alloc> {
    StackState(items: [], model_len: 0)
  }

  fn next_command(m: StackMachine, state: StackState, tape: mut ChoiceTape) -> Option[StackCmd] <Alloc> {
    w_push: Nat = 4
    w_pop: Nat = if state.items.size > 0 { 5 } else { 0 }
    w_clear: Nat = if state.items.size > 0 { 1 } else { 0 }
    which = try draw_weighted(mut tape, [w_push, w_pop, w_clear])
    if which == 0 {
      v = try Gen.generate(int_range(-20, 20), mut tape)
      .some(.push_val(v))
    } else if which == 1 {
      .some(.pop_val)
    } else {
      .some(.clear)
    }
  }

  fn precondition(m: StackMachine, state: StackState, cmd: StackCmd) -> bool {
    match cmd {
      .push_val(_) { true }
      .pop_val { state.items.size > 0 }
      .clear { state.items.size > 0 }
    }
  }

  fn step(m: StackMachine, state: mut StackState, cmd: StackCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .push_val(v) {
        push(mut state.items, v)
        state.model_len = wrapping_add(state.model_len, 1)
      }
      .pop_val {
        len = state.items.size
        try expect { len > 0 }
        mut next_items: List[Int] = []
        loop i in 0..state.items.size - 1 {
          push(mut next_items, state.items[i])
        }
        state.items = next_items
        if state.model_len > 0 {
          state.model_len = state.model_len - 1
        }
      }
      .clear {
        state.items = []
        state.model_len = 0
      }
    }
    .ok(())
  }

  fn check_invariant(m: StackMachine, state: StackState) -> Result[(), Failed] <Alloc> {
    expect { state.items.size == state.model_len }
  }
}

fn main() <Console, Alloc> {
  // Direct draw_weighted checks.
  mut tape = choice_tape(123)
  empty_w: List[Nat] = []
  empty_res = draw_weighted(mut tape, empty_w)
  r_empty = match empty_res {
    .none { true }
    .some(_) { false }
  }
  print("empty:{r_empty}")

  zeros_w: List[Nat] = [0, 0, 0]
  zeros_res = draw_weighted(mut tape, zeros_w)
  r_zeros = match zeros_res {
    .none { true }
    .some(_) { false }
  }
  print("zeros:{r_zeros}")

  mut count1: Nat = 0
  mut count3: Nat = 0
  mut bad_zero = false
  loop _ in 0..100 {
    picked = draw_weighted(mut tape, [0, 10, 0, 1])
    match picked {
      .some(idx) {
        if idx == 1 {
          count1 = wrapping_add(count1, 1)
        } else if idx == 3 {
          count3 = wrapping_add(count3, 1)
        } else {
          bad_zero = true
        }
      }
      .none { bad_zero = true }
    }
  }
  print("no_zero_picked:{not bad_zero}")
  print("heavy_dominates:{count1 > count3 and count1 > 60}")

  // Valid stateful model passes all trials.
  r_stack = stateful(StackMachine(), trials: 25, max_steps: 20, seed: 17)
  match r_stack {
    .ok(_) { print("stack:ok") }
    .err(f) { print("stack:err:{f.check}") }
  }
}
"#;
    let out = run_smith(source);
    for expected in [
        "empty:true",
        "zeros:true",
        "no_zero_picked:true",
        "heavy_dominates:true",
        "stack:ok",
    ] {
        assert!(
            out.lines().any(|l| l == expected),
            "missing `{expected}` in:\n{out}"
        );
    }
}

fn stateful_checks_initial_step_and_post_step_invariants() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.test (
  ChoiceTape,
  Failed,
  Gen,
  StateMachine,
  expect,
  int_range,
  stateful,
)

// 1. Fails on initial invariant (0 steps).
struct BadInitMachine {}
struct BadInitState { count: Int }
enum BadInitCmd { noop }

impl StateMachine[BadInitMachine, BadInitState, BadInitCmd] {
  fn init(m: BadInitMachine) -> BadInitState <Alloc> { BadInitState(count: 0) }
  fn next_command(m: BadInitMachine, state: BadInitState, tape: mut ChoiceTape) -> Option[BadInitCmd] <Alloc> { .some(.noop) }
  fn precondition(m: BadInitMachine, state: BadInitState, cmd: BadInitCmd) -> bool { true }
  fn step(m: BadInitMachine, state: mut BadInitState, cmd: BadInitCmd) -> Result[(), Failed] <Alloc> { .ok(()) }
  fn check_invariant(m: BadInitMachine, state: BadInitState) -> Result[(), Failed] <Alloc> {
    expect { state.count == 1 }
  }
}

// 2. Fails inside step postcondition.
struct StepFailMachine {}
struct StepFailState { dummy: Int }
enum StepFailCmd { add: Int }

impl StateMachine[StepFailMachine, StepFailState, StepFailCmd] {
  fn init(m: StepFailMachine) -> StepFailState <Alloc> { StepFailState(dummy: 0) }
  fn next_command(m: StepFailMachine, state: StepFailState, tape: mut ChoiceTape) -> Option[StepFailCmd] <Alloc> {
    n = try Gen.generate(int_range(0, 50), mut tape)
    .some(.add(n))
  }
  fn precondition(m: StepFailMachine, state: StepFailState, cmd: StepFailCmd) -> bool { true }
  fn step(m: StepFailMachine, state: mut StepFailState, cmd: StepFailCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .add(n) { expect { n < 5 } }
    }
  }
  fn check_invariant(m: StepFailMachine, state: StepFailState) -> Result[(), Failed] <Alloc> { .ok(()) }
}

// 3. Fails inside post-step invariant.
struct PostInvMachine {}
struct PostInvState { total: Int }
enum PostInvCmd { add: Int }

impl StateMachine[PostInvMachine, PostInvState, PostInvCmd] {
  fn init(m: PostInvMachine) -> PostInvState <Alloc> { PostInvState(total: 0) }
  fn next_command(m: PostInvMachine, state: PostInvState, tape: mut ChoiceTape) -> Option[PostInvCmd] <Alloc> {
    n = try Gen.generate(int_range(0, 50), mut tape)
    .some(.add(n))
  }
  fn precondition(m: PostInvMachine, state: PostInvState, cmd: PostInvCmd) -> bool { true }
  fn step(m: PostInvMachine, state: mut PostInvState, cmd: PostInvCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .add(n) { state.total = wrapping_add(state.total, n) }
    }
    .ok(())
  }
  fn check_invariant(m: PostInvMachine, state: PostInvState) -> Result[(), Failed] <Alloc> {
    expect { state.total < 10 }
  }
}

fn report(tag: str, r: Result[(), Failed]) <Console, Alloc> {
  match r {
    .ok(_) { print("{tag}:OK") }
    .err(f) {
      print("{tag}:{f.check}")
      match f.sides {
        .some(s) { print("{tag}_sides:{s.left}|{s.right}") }
        .none { print("{tag}_sides:none") }
      }
    }
  }
}

fn main() <Console, Alloc> {
  report("init", stateful(BadInitMachine(), trials: 5, max_steps: 10, seed: 1))
  report("step", stateful(StepFailMachine(), trials: 20, max_steps: 10, seed: 2))
  report("inv", stateful(PostInvMachine(), trials: 20, max_steps: 10, seed: 3))
}
"#;
    let out = run_smith(source);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines.iter().any(|l| l.starts_with("init:")
            && l.contains("state.count == 1")
            && l.contains("steps: 0")
            && l.contains("trace: []")),
        "{out}"
    );
    assert!(out.contains("init_sides:0|1\n"), "{out}");

    assert!(
        lines.iter().any(|l| l.starts_with("step:")
            && l.contains("n < 5")
            && l.contains("steps: 1")
            && l.contains("trace: [.add(5)]")),
        "{out}"
    );
    assert!(out.contains("step_sides:5|5\n"), "{out}");

    assert!(
        lines.iter().any(|l| l.starts_with("inv:")
            && l.contains("state.total < 10")
            && l.contains("steps: 1")
            && l.contains("trace: [.add(10)]")),
        "{out}"
    );
    assert!(out.contains("inv_sides:10|10\n"), "{out}");
}

fn stateful_shrinks_20_plus_step_sequence_to_minimal_3_step_reproducer() {
    // Models a ledger where `ping` dominates command selection so failing runs
    // naturally take 20+ steps before hitting `deposit(>=25)` + `lock` +
    // `withdraw(>=25)` (with precondition `amt <= state.balance`).
    // Shrinking must remove all redundant steps while keeping preconditions
    // valid AND minimize both amounts down to 25, yielding a 3-step reproducer.
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add, wrapping_sub)
use std.test (
  ChoiceTape,
  Failed,
  Gen,
  StateMachine,
  draw_weighted,
  expect,
  int_range,
  stateful,
)

struct LedgerMachine {}

struct LedgerState {
  balance: Int
  locked: bool
  corrupted: bool
}

enum LedgerCmd {
  ping
  deposit: Int
  lock
  withdraw: Int
}

impl StateMachine[LedgerMachine, LedgerState, LedgerCmd] {
  fn init(m: LedgerMachine) -> LedgerState <Alloc> {
    LedgerState(balance: 0, locked: false, corrupted: false)
  }

  fn next_command(m: LedgerMachine, state: LedgerState, tape: mut ChoiceTape) -> Option[LedgerCmd] <Alloc> {
    w_ping: Nat = 30
    w_deposit: Nat = 3
    w_lock: Nat = if not state.locked { 2 } else { 0 }
    w_withdraw: Nat = if state.balance > 0 { 3 } else { 0 }
    which = try draw_weighted(mut tape, [w_ping, w_deposit, w_lock, w_withdraw])
    if which == 0 {
      .some(.ping)
    } else if which == 1 {
      amt = try Gen.generate(int_range(1, 200), mut tape)
      .some(.deposit(amt))
    } else if which == 2 {
      .some(.lock)
    } else {
      amt = try Gen.generate(int_range(1, 200), mut tape)
      .some(.withdraw(amt))
    }
  }

  fn precondition(m: LedgerMachine, state: LedgerState, cmd: LedgerCmd) -> bool {
    match cmd {
      .ping { true }
      .deposit(amt) { amt >= 1 }
      .lock { not state.locked }
      .withdraw(amt) { amt >= 1 and amt <= state.balance }
    }
  }

  fn step(m: LedgerMachine, state: mut LedgerState, cmd: LedgerCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .ping {}
      .deposit(amt) {
        state.balance = wrapping_add(state.balance, amt)
      }
      .lock {
        state.locked = true
      }
      .withdraw(amt) {
        state.balance = wrapping_sub(state.balance, amt)
        if state.locked and amt >= 25 {
          state.corrupted = true
        }
      }
    }
    .ok(())
  }

  fn check_invariant(m: LedgerMachine, state: LedgerState) -> Result[(), Failed] <Alloc> {
    try expect { state.balance >= 0 }
    expect { not state.corrupted }
  }
}

fn main() <Console, Alloc> {
  // First verify that with `max_steps: 20`, trial 1 does NOT fail on seed 42,
  // proving the failing trace on `max_steps: 80` is > 20 steps before shrinking!
  r_short = stateful(LedgerMachine(), trials: 1, max_steps: 20, seed: 42)
  short_ok = match r_short {
    .ok(_) { true }
    .err(_) { false }
  }
  print("short_ok:{short_ok}")

  r_long = stateful(LedgerMachine(), trials: 20, max_steps: 80, seed: 42)
  match r_long {
    .ok(_) { print("long:OK") }
    .err(f) { print("long:{f.check}") }
  }
}
"#;
    let out = run_smith(source);
    assert!(
        out.contains("short_ok:true\n"),
        "expected unshrunk failing trace to exceed 20 steps:\n{out}"
    );
    let long_line = out
        .lines()
        .find(|l| l.starts_with("long:"))
        .unwrap_or_else(|| panic!("missing `long:` line in:\n{out}"));
    assert!(long_line.contains("not state.corrupted"), "{long_line}");
    assert!(long_line.contains("seed: 42"), "{long_line}");
    assert!(long_line.contains("steps: 3"), "{long_line}");
    let expected_a = "trace: [.deposit(25), .lock, .withdraw(25)]";
    let expected_b = "trace: [.lock, .deposit(25), .withdraw(25)]";
    assert!(
        long_line.contains(expected_a) || long_line.contains(expected_b),
        "expected minimal 3-step reproducer with minimized args in:\n{long_line}"
    );
}

fn stateful_shrinks_2_step_reproducer_and_text_arguments() {
    let source = r#"use std.console (Console, print)
use std.test (
  ChoiceTape,
  Failed,
  Gen,
  StateMachine,
  ascii_text,
  draw_weighted,
  expect,
  stateful,
)

struct LabelMachine {}

struct LabelState {
  label: str
  committed: bool
}

enum LabelCmd {
  noop
  set_label: str
  commit
}

impl StateMachine[LabelMachine, LabelState, LabelCmd] {
  fn init(m: LabelMachine) -> LabelState <Alloc> {
    LabelState(label: "", committed: false)
  }

  fn next_command(m: LabelMachine, state: LabelState, tape: mut ChoiceTape) -> Option[LabelCmd] <Alloc> {
    w_noop: Nat = 10
    w_set: Nat = 3
    w_commit: Nat = if state.label.size > 0 { 3 } else { 0 }
    which = try draw_weighted(mut tape, [w_noop, w_set, w_commit])
    if which == 0 {
      .some(.noop)
    } else if which == 1 {
      s = try Gen.generate(ascii_text(10), mut tape)
      .some(.set_label(s))
    } else {
      .some(.commit)
    }
  }

  fn precondition(m: LabelMachine, state: LabelState, cmd: LabelCmd) -> bool {
    match cmd {
      .noop { true }
      .set_label(_) { true }
      .commit { state.label.size > 0 }
    }
  }

  fn step(m: LabelMachine, state: mut LabelState, cmd: LabelCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .noop {}
      .set_label(s) { state.label = s }
      .commit { state.committed = true }
    }
    .ok(())
  }

  fn check_invariant(m: LabelMachine, state: LabelState) -> Result[(), Failed] <Alloc> {
    if state.committed {
      expect { state.label.size < 3 }
    } else {
      .ok(())
    }
  }
}

fn main() <Console, Alloc> {
  r = stateful(LabelMachine(), trials: 20, max_steps: 40, seed: 19)
  match r {
    .ok(_) { print("res:OK") }
    .err(f) { print("res:{f.check}") }
  }
}
"#;
    let out = run_smith(source);
    assert!(
        out.lines().any(|l| l.starts_with("res:")
            && l.contains("steps: 2")
            && l.contains("trace: [.set_label(\"   \"), .commit]")),
        "{out}"
    );
}

fn stateful_deterministic_replay_by_seed() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add, wrapping_sub)
use std.test (
  ChoiceTape,
  Failed,
  Gen,
  StateMachine,
  draw_weighted,
  expect,
  int_range,
  stateful,
)

struct VaultMachine {}

struct VaultState {
  balance: Int
  overdrawn: bool
}

enum VaultCmd {
  noop
  deposit: Int
  withdraw: Int
}

impl StateMachine[VaultMachine, VaultState, VaultCmd] {
  fn init(m: VaultMachine) -> VaultState <Alloc> {
    VaultState(balance: 0, overdrawn: false)
  }

  fn next_command(m: VaultMachine, state: VaultState, tape: mut ChoiceTape) -> Option[VaultCmd] <Alloc> {
    w_withdraw: Nat = if state.balance > 0 { 4 } else { 0 }
    which = try draw_weighted(mut tape, [6, 4, w_withdraw])
    if which == 0 {
      .some(.noop)
    } else if which == 1 {
      amt = try Gen.generate(int_range(1, 100), mut tape)
      .some(.deposit(amt))
    } else {
      amt = try Gen.generate(int_range(1, 100), mut tape)
      .some(.withdraw(amt))
    }
  }

  fn precondition(m: VaultMachine, state: VaultState, cmd: VaultCmd) -> bool {
    match cmd {
      .noop { true }
      .deposit(amt) { amt >= 1 }
      .withdraw(amt) { amt >= 1 and amt <= state.balance }
    }
  }

  fn step(m: VaultMachine, state: mut VaultState, cmd: VaultCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .noop {}
      .deposit(amt) { state.balance = wrapping_add(state.balance, amt) }
      .withdraw(amt) {
        state.balance = wrapping_sub(state.balance, amt)
        if amt >= 15 { state.overdrawn = true }
      }
    }
    .ok(())
  }

  fn check_invariant(m: VaultMachine, state: VaultState) -> Result[(), Failed] <Alloc> {
    expect { not state.overdrawn }
  }
}

fn check_msg(r: Result[(), Failed]) -> str {
  match r {
    .ok(_) { "OK" }
    .err(f) { f.check }
  }
}

fn main() <Console, Alloc> {
  a = check_msg(stateful(VaultMachine(), trials: 20, max_steps: 40, seed: 777))
  b = check_msg(stateful(VaultMachine(), trials: 20, max_steps: 40, seed: 777))
  print("same:{a == b}")
  print("a:{a}")
}
"#;
    let out = run_smith(source);
    assert!(out.contains("same:true\n"), "{out}");
    assert!(out.contains("seed: 777"), "{out}");
    assert!(out.contains("steps: 2"), "{out}");
    assert!(
        out.contains("trace: [.deposit(15), .withdraw(15)]"),
        "{out}"
    );
}

fn smith_test_runs_stateful_command_sequences() {
    let dir = folder("std_test_stateful_runner");
    std::fs::write(
        dir.join("stateful_test.smith"),
        r#"use std.int (wrapping_add)
use std.test (
  ChoiceTape,
  Failed,
  Gen,
  StateMachine,
  draw_weighted,
  expect,
  int_range,
  stateful,
)

struct CounterMachine {}

struct CounterState {
  value: Int
}

enum CounterCmd {
  add: Int
  reset
}

impl StateMachine[CounterMachine, CounterState, CounterCmd] {
  fn init(m: CounterMachine) -> CounterState <Alloc> {
    CounterState(value: 0)
  }

  fn next_command(m: CounterMachine, state: CounterState, tape: mut ChoiceTape) -> Option[CounterCmd] <Alloc> {
    w_reset: Nat = if state.value > 0 { 1 } else { 0 }
    which = try draw_weighted(mut tape, [4, w_reset])
    if which == 0 {
      delta = try Gen.generate(int_range(1, 10), mut tape)
      .some(.add(delta))
    } else {
      .some(.reset)
    }
  }

  fn precondition(m: CounterMachine, state: CounterState, cmd: CounterCmd) -> bool {
    match cmd {
      .add(d) { d >= 1 }
      .reset { state.value > 0 }
    }
  }

  fn step(m: CounterMachine, state: mut CounterState, cmd: CounterCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .add(d) { state.value = wrapping_add(state.value, d) }
      .reset { state.value = 0 }
    }
    .ok(())
  }

  fn check_invariant(m: CounterMachine, state: CounterState) -> Result[(), Failed] <Alloc> {
    expect { state.value >= 0 }
  }
}

struct BuggyCounter {}

impl StateMachine[BuggyCounter, CounterState, CounterCmd] {
  fn init(m: BuggyCounter) -> CounterState <Alloc> {
    CounterState(value: 0)
  }

  fn next_command(m: BuggyCounter, state: CounterState, tape: mut ChoiceTape) -> Option[CounterCmd] <Alloc> {
    w_reset: Nat = if state.value > 0 { 1 } else { 0 }
    which = try draw_weighted(mut tape, [4, w_reset])
    if which == 0 {
      delta = try Gen.generate(int_range(1, 30), mut tape)
      .some(.add(delta))
    } else {
      .some(.reset)
    }
  }

  fn precondition(m: BuggyCounter, state: CounterState, cmd: CounterCmd) -> bool {
    match cmd {
      .add(d) { d >= 1 }
      .reset { state.value > 0 }
    }
  }

  fn step(m: BuggyCounter, state: mut CounterState, cmd: CounterCmd) -> Result[(), Failed] <Alloc> {
    match cmd {
      .add(d) { state.value = wrapping_add(state.value, d) }
      .reset { state.value = 0 }
    }
    .ok(())
  }

  fn check_invariant(m: BuggyCounter, state: CounterState) -> Result[(), Failed] <Alloc> {
    expect { state.value < 12 }
  }
}

fn test_counter_machine() -> Result[(), Failed] {
  stateful(CounterMachine(), trials: 20, max_steps: 20, seed: 7)
}

fn test_buggy_counter_shrinks() -> Result[(), Failed] {
  stateful(BuggyCounter(), trials: 20, max_steps: 20, seed: 9)
}
"#,
    )
    .unwrap();

    let ran = smith(&dir, &["test"]);
    assert_eq!(ran.status.code(), Some(1), "{}", stderr(&ran));
    let out = String::from_utf8_lossy(&ran.stdout);
    let err = stderr(&ran);
    assert!(
        out.contains("passed stateful_test.smith test_counter_machine"),
        "{out}"
    );
    assert!(
        out.contains("failed stateful_test.smith test_buggy_counter_shrinks"),
        "{out}"
    );
    assert!(
        err.contains("seed: 9")
            && err.contains("steps: 1")
            && err.contains("trace: [.add(12)]")
            && err.contains("state.value < 12"),
        "{err}"
    );
}
