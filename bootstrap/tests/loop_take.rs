//! Properties and checks for `loop x in take xs`: taking a list so each round
//! owns its element, dropping or refusing remaining elements on `break` and
//! `return`, scalar loop cost, and cancel exits.

use smith::scalar::{self, Op};
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::runnable;

pub const ONCE: &[Test] = &[
    (
        "loop_in_take_joins_spawned_tasks_and_prints_each_and_the_sum",
        loop_in_take_joins_spawned_tasks_and_prints_each_and_the_sum,
    ),
    (
        "loop_in_take_visits_each_element_once_in_order_including_empty",
        loop_in_take_visits_each_element_once_in_order_including_empty,
    ),
    (
        "loop_in_take_gives_away_the_list_and_refuses_slices_and_lent_values",
        loop_in_take_gives_away_the_list_and_refuses_slices_and_lent_values,
    ),
    (
        "loop_in_take_gives_each_round_ownership_of_its_element",
        loop_in_take_gives_each_round_ownership_of_its_element,
    ),
    (
        "loop_in_take_refuses_break_and_return_when_element_lacks_discard",
        loop_in_take_refuses_break_and_return_when_element_lacks_discard,
    ),
    (
        "loop_in_take_break_and_return_detach_remaining_tasks_once_each",
        loop_in_take_break_and_return_detach_remaining_tasks_once_each,
    ),
    (
        "loop_in_take_round_is_one_comparison_and_one_load_with_no_call",
        loop_in_take_round_is_one_comparison_and_one_load_with_no_call,
    ),
    (
        "loop_in_take_cancel_exit_closes_remaining_handles_once_each",
        loop_in_take_cancel_exit_closes_remaining_handles_once_each,
    ),
];

pub const MACHINE: &[Test] = &[(
    "loop_in_take_joins_spawned_tasks_on_every_target",
    loop_in_take_joins_spawned_tasks_on_every_target,
)];

const TASKS_PROGRAM: &str = r#"use std.bits (u64)
use std.console (console, print)
use std.int (wrapping_add)
use std.list (push)
use std.task (Task, join, spawn, tasks)

fn main() <console, alloc> {
  with tasks()
  mut hs: List[Task[u64]] = []
  loop i in 1..4 { push(mut hs, spawn { i }) }
  mut sum: u64 = 0
  loop h in take hs {
    v = join(take h)
    print("{v}")
    sum = wrapping_add(sum, v)
  }
  print("{sum}")
}
"#;

fn eval_outcome(source: &str) -> scalar::Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    assert_eq!(scalar::check(&program), Ok(()), "for:\n{source}");
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        outcome.status,
        0,
        "status != 0: {}\nfor:\n{source}",
        String::from_utf8_lossy(&outcome.stdout)
    );
    outcome
}

fn eval_stdout(source: &str) -> String {
    String::from_utf8(eval_outcome(source).stdout).expect("utf8")
}

/// The issue's flagship example: spawn 3 tasks into a list, take the list in a
/// loop, join each handle, print each result and the sum.
fn loop_in_take_joins_spawned_tasks_and_prints_each_and_the_sum() {
    assert_eq!(eval_stdout(TASKS_PROGRAM), "1\n2\n3\n6\n");
}

fn loop_in_take_joins_spawned_tasks_on_every_target() {
    let outcome = eval_outcome(TASKS_PROGRAM);
    for target in runnable() {
        crate::targets::runs_as(TASKS_PROGRAM.as_bytes(), target, &outcome);
    }
}

/// Property: for lists of 0..=8 elements, `loop x in take xs` visits every
/// element once in order (including non-`Copy` structs and empty lists).
fn loop_in_take_visits_each_element_once_in_order_including_empty() {
    generate::check(
        1070,
        8,
        |g: &mut Gen| -> Vec<usize> {
            let n = g.below(9);
            (0..n).map(|_| g.below(1000)).collect()
        },
        |elems: &Vec<usize>| {
            let mut pushes = String::new();
            for &v in elems {
                pushes.push_str(&format!("  push(mut xs, Item(v: {v}))\n"));
            }
            let source = format!(
                "use std.bits (u64)
use std.console (console, print)
use std.int (wrapping_add)
use std.list (push)

struct Item {{
  v: u64
}}

without Copy for Item

fn consume(it: take Item) -> u64 {{ it.v }}

fn main() <console, alloc> {{
  mut xs: List[Item] = []
{pushes}  mut count: u64 = 0
  loop it in take xs {{
    v = consume(take it)
    print(\"{{v}}\")
    count = wrapping_add(count, 1)
  }}
  print(\"n={{count}}\")
}}
"
            );
            let mut expected = String::new();
            for &v in elems {
                expected.push_str(&format!("{v}\n"));
            }
            expected.push_str(&format!("n={}\n", elems.len()));
            assert_eq!(eval_stdout(&source), expected);
        },
    );
}

/// `xs` is given away by `loop x in take xs`, and `take` refuses slices, lent
/// lists, fields of lent structs, strings, and ranges, with fixes.
fn loop_in_take_gives_away_the_list_and_refuses_slices_and_lent_values() {
    // Use after loop is refused.
    let reused = r#"use std.bits (u64)

fn f(xs: take List[u64]) -> Nat {
  loop x in take xs { }
  xs.size
}

fn main() <alloc> {
  _ = f([1, 2])
}
"#;
    let errors = check(reused.as_bytes()).expect_err("reused after loop");
    assert!(
        errors.iter().any(|e| e.message.contains("given away")),
        "expected given away error, got: {errors:?}"
    );

    // Slice is refused with a fix.
    let slice = r#"use std.bits (u64)
use std.list (freeze)

fn f(xs: Slice[u64]) {
  loop x in take xs { }
}

fn main() <alloc> {
  f(freeze([1, 2]))
}
"#;
    let errors = check(slice.as_bytes()).expect_err("slice refused");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("List") && e.fix.is_some()),
        "expected List error with fix, got: {errors:?}"
    );

    // Lent list is refused with a fix.
    let lent = r#"use std.bits (u64)

fn f(xs: List[u64]) {
  loop x in take xs { }
}

fn main() <alloc> {
  f([1, 2])
}
"#;
    let errors = check(lent.as_bytes()).expect_err("lent list refused");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("lent") && e.fix.is_some()),
        "expected lent error with fix, got: {errors:?}"
    );

    // Field of lent struct is refused with a fix.
    let lent_field = r#"use std.bits (u64)

struct Box {
  xs: List[u64]
}

fn f(b: Box) {
  loop x in take b.xs { }
}

fn main() <alloc> {
  f(Box(xs: [1, 2]))
}
"#;
    let errors = check(lent_field.as_bytes()).expect_err("lent field refused");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("lent") && e.fix.is_some()),
        "expected lent field error with fix, got: {errors:?}"
    );

    // `str` is refused with a fix.
    let text = r#"fn f(s: str) {
  loop b in take s { }
}

fn main() {
  f("hi")
}
"#;
    let errors = check(text.as_bytes()).expect_err("str refused");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("List") && e.fix.is_some()),
        "expected List error with fix for str, got: {errors:?}"
    );

    // Range is refused.
    let range = r#"fn main() {
  loop i in take 0..3 { }
}
"#;
    let errors = check(range.as_bytes()).expect_err("range refused");
    assert!(
        errors.iter().any(|e| e.message.contains("range")),
        "expected range error, got: {errors:?}"
    );
}

/// Each round owns `x`: a type without `Discard` must be taken on every path,
/// and a type without `Copy` cannot be taken twice in one round.
fn loop_in_take_gives_each_round_ownership_of_its_element() {
    // Valid: taking an undiscardable element on every path.
    let valid = r#"use std.int (wrapping_add)
use std.list (push)

struct Ticket {
  id: Nat
}

without Copy for Ticket
without Discard for Ticket

fn end[T](x: take T) <diverge> {
  loop { }
}

fn redeem_all(ts: take List[Ticket]) -> (Nat, List[Ticket]) <alloc> {
  mut total: Nat = 0
  mut done: List[Ticket] = []
  loop t in take ts {
    total = wrapping_add(total, t.id)
    push(mut done, take t)
  }
  (total, done)
}

fn main() <alloc, diverge> {
  (n, kept) = redeem_all([Ticket(id: 1)])
  _ = n
  end(take kept)
}
"#;
    assert!(
        check(valid.as_bytes()).is_ok(),
        "valid failed: {:?}",
        check(valid.as_bytes())
    );

    // Undiscardable element dropped on one branch is refused at `t`.
    let partial = r#"struct Transaction {
  id: Nat
}

without Copy for Transaction
without Discard for Transaction

fn commit(t: take Transaction) <diverge> {
  loop { }
}

fn f(ts: take List[Transaction], ok: bool) <diverge> {
  loop t in take ts {
    if ok { commit(take t) }
  }
}

fn main() <alloc, diverge> {
  f([Transaction(id: 1)], true)
}
"#;
    let errors = check(partial.as_bytes()).expect_err("dropped element");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("dropped") && e.message.contains("Discard")),
        "expected dropped/Discard error, got: {errors:?}"
    );

    // Non-Copy element used twice in a round is refused.
    let twice = r#"struct Key {
  id: Nat
}

without Copy for Key

fn spend(k: take Key) {
  _ = k.id
}

fn f(ks: take List[Key]) {
  loop k in take ks {
    spend(take k)
    spend(take k)
  }
}

fn main() <alloc> {
  f([Key(id: 1)])
}
"#;
    let errors = check(twice.as_bytes()).expect_err("used twice");
    assert!(
        errors.iter().any(|e| e.message.contains("given away")),
        "expected given away error, got: {errors:?}"
    );
}

/// `break` and `return` in `loop x in take xs` are refused when the element
/// type lacks `Discard`, while `break` in an inner loop is allowed.
fn loop_in_take_refuses_break_and_return_when_element_lacks_discard() {
    let on_break = r#"struct Transaction {
  id: Nat
}

without Copy for Transaction
without Discard for Transaction

fn commit(t: take Transaction) <diverge> {
  loop { }
}

fn f(xs: take List[Transaction]) <diverge> {
  loop t in take xs {
    commit(take t)
    break
  }
}

fn main() <alloc, diverge> {
  f([Transaction(id: 1)])
}
"#;
    let errors = check(on_break.as_bytes()).expect_err("break refused");
    assert!(
        errors.iter().any(|e| e.message
            == "the elements of `xs` after this one would be dropped, and a `Transaction` cannot be dropped, as it has no `Discard`"),
        "unexpected break error: {errors:?}"
    );

    let on_return = r#"struct Transaction {
  id: Nat
}

without Copy for Transaction
without Discard for Transaction

fn commit(t: take Transaction) <diverge> {
  loop { }
}

fn f(xs: take List[Transaction]) <diverge> {
  loop t in take xs {
    commit(take t)
    return
  }
}

fn main() <alloc, diverge> {
  f([Transaction(id: 1)])
}
"#;
    let errors = check(on_return.as_bytes()).expect_err("return refused");
    assert!(
        errors.iter().any(|e| e.message
            == "the elements of `xs` after this one would be dropped, and a `Transaction` cannot be dropped, as it has no `Discard`"),
        "unexpected return error: {errors:?}"
    );

    // `break` of an inner range loop does NOT leave the outer `take` loop.
    let inner_break = r#"struct Transaction {
  id: Nat
}

without Copy for Transaction
without Discard for Transaction

fn commit(t: take Transaction) <diverge> {
  loop { }
}

fn f(xs: take List[Transaction]) <diverge> {
  loop t in take xs {
    loop i in 0..3 {
      if i == 1 { break }
    }
    commit(take t)
  }
}

fn main() <alloc, diverge> {
  f([Transaction(id: 1)])
}
"#;
    assert!(
        check(inner_break.as_bytes()).is_ok(),
        "inner_break failed: {:?}",
        check(inner_break.as_bytes())
    );
}

/// When the element type has `Discard` (like `Task[u64]`), `break`, `return`,
/// and empty rounds detach every unjoined child once each, returning their
/// stacks and frames to the pool so memory does not grow with rounds.
fn loop_in_take_break_and_return_detach_remaining_tasks_once_each() {
    let make = |mode: &str, rounds: u64| -> String {
        let step = match mode {
            "break" => {
                r#"  loop h in take hs {
    v = join(take h)
    sum = wrapping_add(sum, wrapping_mul(v, 0))
    break
  }"#
            }
            "return" => {
                r#"  v = first_of(take hs)
  sum = wrapping_add(sum, wrapping_mul(v, 0))"#
            }
            _ => unreachable!(),
        };
        format!(
            r#"use std.bits (u64)
use std.console (console, print)
use std.int (wrapping_add, wrapping_mul)
use std.list (push)
use std.task (Task, join, spawn, task, test_scheduler)

fn build(n: u64) -> List[u64] <alloc> {{
  mut acc: List[u64] = []
  loop i in 0..n {{ push(mut acc, i) }}
  acc
}}

fn total(xs: List[u64]) -> u64 {{
  mut s: u64 = 0
  loop x in xs {{ s = wrapping_add(s, x) }}
  s
}}

fn first_of(hs: take List[Task[u64]]) -> u64 <task> {{
  loop h in take hs {{
    return join(take h)
  }}
  0
}}

fn run_rounds(n: u64) -> u64 <task, alloc> {{
  mut sum: u64 = 0
  loop r in 0..n {{
    mut hs: List[Task[u64]] = []
    loop q in 0..4 {{ push(mut hs, spawn {{ total(build(250)) }}) }}
{step}
    // Give detached children a chance to finish and return their stacks.
    j = spawn {{ wrapping_add(r, 1) }}
    sum = wrapping_add(sum, wrapping_add(1, wrapping_mul(join(take j), 0)))
  }}
  // Empty body drops every task cleanly.
  mut hs2: List[Task[u64]] = []
  loop i in 1..4 {{ push(mut hs2, spawn {{ i }}) }}
  loop h in take hs2 {{ }}
  sum
}}

fn main() <console, alloc, diverge> {{
  with test_scheduler(1)
  a = spawn {{ run_rounds({rounds}) }}
  print("{{join(take a)}}")
}}
"#
        )
    };
    let allocated = |source: &str| -> (String, usize) {
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
        assert_eq!(scalar::check(&program), Ok(()));
        let (outcome, requests) = scalar::run_counting(&scalar::passes(&program), usize::MAX);
        assert_eq!(outcome.status, 0);
        (
            String::from_utf8(outcome.stdout).expect("utf8"),
            requests.iter().sum(),
        )
    };
    for mode in ["break", "return"] {
        let (few_out, few_bytes) = allocated(&make(mode, 4));
        let (many_out, many_bytes) = allocated(&make(mode, 24));
        assert_eq!((few_out, many_out), ("4\n".to_string(), "24\n".to_string()));
        let more = many_bytes.saturating_sub(few_bytes);
        // 20 extra rounds × 3 unjoined children × >= 4 KB stack/frame each
        // would leak > 256 KB (one pool chunk) if remaining elements were not
        // detached on `break`/`return`.
        assert!(
            more <= scalar::pool::CHUNK as usize,
            "{mode}: {more} extra bytes allocated for 20 extra rounds (few={few_bytes}, many={many_bytes})"
        );
    }
}

/// A round of `loop x in take xs` in scalar form has one comparison and one
/// load, with no call and no bounds check.
fn loop_in_take_round_is_one_comparison_and_one_load_with_no_call() {
    let source = r#"use std.bits (u64)
use std.console (console, print)
use std.int (wrapping_add)

fn sum_take(xs: take List[u64]) -> u64 {
  mut total: u64 = 0
  loop x in take xs {
    total = wrapping_add(total, x)
  }
  total
}

fn main() <console, alloc> {
  print("{sum_take([1, 2, 3, 4])}")
}
"#;
    let program = lower(source.as_bytes()).expect("lowers");
    assert_eq!(scalar::check(&program), Ok(()));
    let passed = scalar::passes(&program);
    let f = &passed.functions[passed.main];
    // Find the loop header and its body block (the block with the back-edge).
    let (header, body) = f
        .blocks
        .iter()
        .enumerate()
        .find_map(|(b, block)| match &block.end {
            scalar::End::Jump(j) if j.block <= b => Some((j.block, b)),
            _ => None,
        })
        .expect("a loop back-edge");
    let loop_blocks: Vec<&scalar::Block> = (header..=body).map(|b| &f.blocks[b]).collect();
    let calls = loop_blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter(|i| matches!(i.op, Op::Call { .. }))
        .count();
    let loads = loop_blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter(|i| matches!(i.op, Op::Load { .. }))
        .count();
    let compares = loop_blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter(|i| matches!(i.op, Op::Compare { .. }))
        .count();
    assert_eq!(calls, 0, "expected no calls in sum_take loop");
    assert_eq!(loads, 1, "expected one load in sum_take loop");
    assert_eq!(compares, 1, "expected one comparison in sum_take loop");
}

/// A task cancelled while paused inside `loop c in take cs` closes every
/// remaining connection once each (and does not re-close already-closed ones),
/// and a function holding `loop c in take cs` across a wait without `net` is
/// refused.
fn loop_in_take_cancel_exit_closes_remaining_handles_once_each() {
    let missing_net = r#"use std.instant (ms)
use std.net (Connection, connection, release)
use std.time (sleep, time)

fn wait_each(cs: take List[Connection]) <time> {
  loop c in take cs {
    _ = release(take c)
    sleep(ms(10))
  }
}

fn main() <time, alloc> {
  wait_each([connection(1)])
}
"#;
    let errors = check(missing_net.as_bytes()).expect_err("missing net");
    assert!(
        errors.iter().any(|e| e.message.contains("net")),
        "expected missing net error, got: {errors:?}"
    );

    // Task cancelled while waiting inside `loop c in take cs`:
    // 1) closes c1 normally in round 0, pauses in round 1 AFTER closing c2 ->
    //    cancel exit closes c3 once (not c1 or c2).
    // 2) pauses in round 1 BEFORE closing c2 -> cancel exit closes c2 and c3
    //    once each (not c1).
    for pause_before_close in [false, true] {
        let body = if pause_before_close {
            r#"    n = handle(c)
    if n == 2 {
      _ = test_ready(wait_on)
    }
    close(take c)"#
        } else {
            r#"    n = handle(c)
    close(take c)
    if n == 2 {
      _ = test_ready(wait_on)
    }"#
        };
        let source = format!(
            r#"use std.bits (u64)
use std.console (console, print)
use std.instant (ms)
use std.list (push)
use std.net (close, connection, handle, net, release, Connection)
use std.task (Descriptor, spawn, task, test_ready, test_ready_by, test_scheduler_with_io)

fn drain(cs: take List[Connection], wait_on: Descriptor) <net, task> {{
  loop c in take cs {{
{body}
  }}
}}

fn run(seed: u64) -> u64 <net, diverge, alloc> {{
  with test_scheduler_with_io(seed, [])
  mut cs: List[Connection] = []
  push(mut cs, connection(1))
  push(mut cs, connection(2))
  push(mut cs, connection(3))
  _ = spawn {{ drain(take cs, 10) }}
  _ = test_ready_by(99, ms(10))
  1
}}

fn main() <console, alloc, diverge> {{
  r = net(
    listen_on: fn(host, port) {{ .err(.refused(host)) }},
    accept: fn(l) {{ .err(.closed(l.host)) }},
    stop: fn(l) {{ n = release(take l) }},
    connect_to: fn(host, port) {{ .err(.refused(host)) }},
    read: fn(c, most) {{ .err(.closed(c.host)) }},
    write: fn(c, bytes) {{ .ok(()) }},
    close: fn(c) {{
      print("closed {{handle(c)}}")
      n = release(take c)
    }},
    bind_to: fn(host, port) {{ .err(.refused(host)) }},
    send: fn(s, to, bytes) {{ .err(.closed(s.host)) }},
    receive: fn(s, most) {{ .err(.closed(s.host)) }},
    unbind: fn(s) {{ n = release(take s) }},
    body: {{ run(0) }},
  )
  print("{{r}}")
}}
"#
        );
        let out = eval_stdout(&source);
        let mut lines: Vec<&str> = out.lines().collect();
        let last = lines.pop().expect("result");
        assert_eq!(last, "1", "pause_before_close={pause_before_close}");
        lines.sort();
        assert_eq!(
            lines,
            vec!["closed 1", "closed 2", "closed 3"],
            "pause_before_close={pause_before_close}"
        );
    }
}
