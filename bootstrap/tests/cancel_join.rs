//! A task that is asked to end while it waits for a child, because its own parent
//! failed, ends the child before itself, and every connection the chain of tasks
//! opened is closed once, those of the child before those of the task: under the
//! scheduler of a test and under the group of a program. A chain of four tasks,
//! each of which holds the connection its parent gave it and one of its own, in
//! which the second runs out of memory while the third waits for the fourth, which
//! never stops waiting. Under a scheduler that gave the third task the frame of
//! a fourth that had not ended, the fourth was never ended, and its two connections,
//! 7 and 8, stayed open.

use std::collections::HashSet;

use smith::{lower, scalar};

use crate::Test;
use crate::targets;

pub const ONCE: &[Test] = &[(
    "a_task_asked_to_end_while_it_waits_for_a_child_ends_the_child_first_and_every_connection_is_closed_once_under_the_scheduler_of_a_test",
    a_task_asked_to_end_while_it_waits_for_a_child_ends_the_child_first_and_every_connection_is_closed_once_under_the_scheduler_of_a_test,
)];

pub const MACHINE: &[Test] = &[
    (
        "a_task_asked_to_end_while_it_waits_for_a_child_ends_the_child_first_and_every_connection_is_closed_once_under_the_group_of_a_program",
        a_task_asked_to_end_while_it_waits_for_a_child_ends_the_child_first_and_every_connection_is_closed_once_under_the_group_of_a_program,
    ),
    (
        "a_three_level_join_chain_cancelled_under_the_group_unlinks_each_waiter_and_closes_children_first",
        a_three_level_join_chain_cancelled_under_the_group_unlinks_each_waiter_and_closes_children_first,
    ),
    (
        "a_cancelled_task_exiting_done_wakes_its_detached_parked_child_under_the_group",
        a_cancelled_task_exiting_done_wakes_its_detached_parked_child_under_the_group,
    ),
];

const TEST_SCHEDULER: &str = include_str!("cancel_join.smith");
const GROUP: &str = include_str!("cancel_join_group.smith");

/// A three-level join chain (`parent` -> `child` -> `grandchild` parked on a
/// timer) cancelled when `n1` runs out of memory under `std.task.group`.
const THREE_LEVEL_GROUP: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)
use std.net (Connection, close, connection, handle, Net, release)
use std.task (Descriptor, join, outcome, spawn, Tasks, tasks)
use std.time (Time, ms, sleep)

fn eat() -> u64 <Alloc> {
  mut xs: List[u64] = []
  loop i in 0..9223372036854775807 {
    push(mut xs, i)
  }
  0
}

fn opened(id: Descriptor) -> Connection <Console, Alloc> {
  print("opened {id}")
  connection(id)
}

fn grandchild(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(10)
  sleep(ms(600000))
  close(take a)
  close(take c)
  0
}

fn child(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(8)
  g = opened(9)
  t = spawn { grandchild(take g) }
  mut total: u64 = 0
  match outcome(take t) {
    .ok(v) { total = wrapping_add(total, v) }
    .err(failure) { }
  }
  close(take a)
  close(take c)
  total
}

fn parent(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(6)
  g = opened(7)
  t = spawn { child(take g) }
  mut total: u64 = 0
  match outcome(take t) {
    .ok(v) { total = wrapping_add(total, v) }
    .err(failure) { }
  }
  close(take a)
  close(take c)
  total
}

fn n1(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(4)
  g = opened(5)
  t = spawn { parent(take g) }
  sleep(ms(50))
  b = opened(14)
  more = eat()
  close(take b)
  close(take a)
  close(take c)
  0
}

fn n0(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(2)
  g = opened(3)
  t = spawn { n1(take g) }
  r = outcome(take t)
  close(take a)
  close(take c)
  0
}

fn run() -> u64 <Net, Diverge, Alloc, Console, Time> {
  with tasks()
  g = opened(1)
  t = spawn { n0(take g) }
  r = join(take t)
  print("root done")
  1
}

fn main() <Console, Alloc, Diverge, Time> {
  r = Net(
    listen_on: fn(host, port) { .err(.refused(host)) },
    accept: fn(l) { .err(.closed(l.host)) },
    stop: fn(l) { n = release(take l) },
    connect_to: fn(host, port) { .err(.refused(host)) },
    read: fn(c, most) { .err(.closed(c.host)) },
    write: fn(c, bytes) { .ok(()) },
    close: fn(c) {
      print("closed {handle(c)}")
      n = release(take c)
    },
    bind_to: fn(host, port) { .err(.refused(host)) },
    send: fn(s, to, bytes) { .err(.closed(s.host)) },
    receive: fn(s, most) { .err(.closed(s.host)) },
    unbind: fn(s) { n = release(take s) },
    body: { run() },
  )
  print("{r}")
}
"#;

/// A cancelled task (`parent`) that exits via `.done` while holding an unjoined
/// parked child (`child`), so `parent`'s exit detaches and cancels `child`.
const DETACHED_CHILD_GROUP: &str = r#"use std.console (Console, print)
use std.list (push)
use std.net (Connection, close, connection, handle, Net, release)
use std.task (Descriptor, join, outcome, spawn, Tasks, tasks)
use std.time (Time, ms, sleep)

fn eat() -> u64 <Alloc> {
  mut xs: List[u64] = []
  loop i in 0..9223372036854775807 {
    push(mut xs, i)
  }
  0
}

fn opened(id: Descriptor) -> Connection <Console, Alloc> {
  print("opened {id}")
  connection(id)
}

fn child(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(8)
  sleep(ms(600000))
  close(take a)
  close(take c)
  0
}

fn parent(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(6)
  g = opened(7)
  t = spawn { child(take g) }
  sleep(ms(600000))
  r = outcome(take t)
  close(take a)
  close(take c)
  0
}

fn n1(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(4)
  g = opened(5)
  t = spawn { parent(take g) }
  sleep(ms(50))
  b = opened(14)
  more = eat()
  close(take b)
  close(take a)
  close(take c)
  0
}

fn n0(c: take Connection) -> u64 <Net, Tasks, Console, Alloc, Time> {
  a = opened(2)
  g = opened(3)
  t = spawn { n1(take g) }
  r = outcome(take t)
  sleep(ms(50))
  close(take a)
  close(take c)
  0
}

fn run() -> u64 <Net, Diverge, Alloc, Console, Time> {
  with tasks()
  g = opened(1)
  t = spawn { n0(take g) }
  r = join(take t)
  print("root done")
  1
}

fn main() <Console, Alloc, Diverge, Time> {
  r = Net(
    listen_on: fn(host, port) { .err(.refused(host)) },
    accept: fn(l) { .err(.closed(l.host)) },
    stop: fn(l) { n = release(take l) },
    connect_to: fn(host, port) { .err(.refused(host)) },
    read: fn(c, most) { .err(.closed(c.host)) },
    write: fn(c, bytes) { .ok(()) },
    close: fn(c) {
      print("closed {handle(c)}")
      n = release(take c)
    },
    bind_to: fn(host, port) { .err(.refused(host)) },
    send: fn(s, to, bytes) { .err(.closed(s.host)) },
    receive: fn(s, most) { .err(.closed(s.host)) },
    unbind: fn(s) { n = release(take s) },
    body: { run() },
  )
  print("{r}")
}
"#;

/// Says that each connection opened was closed once, and that the two of the
/// fourth task, 7 and 8, were closed before the two of the third, 5 and 6.
fn closed_once_children_first(said: &str, source: &str) {
    let lines: Vec<&str> = said.lines().collect();
    let numbers = |word: &str| -> Vec<u64> {
        lines
            .iter()
            .filter_map(|l| l.strip_prefix(word)?.trim().parse().ok())
            .collect()
    };
    let (opened, closed) = (numbers("opened "), numbers("closed "));
    let once: HashSet<u64> = closed.iter().copied().collect();
    assert_eq!(once.len(), closed.len(), "a connection was closed twice: {said} for {source}");
    assert_eq!(
        opened.iter().copied().collect::<HashSet<u64>>(),
        once,
        "the connections opened are not those closed: {said} for {source}"
    );
    let at = |n: u64| closed.iter().position(|c| *c == n).unwrap();
    for child in [7, 8] {
        for parent in [5, 6] {
            assert!(at(child) < at(parent), "{child} was closed after {parent}: {said} for {source}");
        }
    }
}

/// Builds and runs a `std.task.group` cancellation program on each runnable
/// Linux target under `ulimit -v 60000`, calling `check` with its stdout.
fn run_group_under_ulimit(source: &str, name: &str, check: impl Fn(&str, &str)) {
    // The memory the failing task runs out of is limited by `ulimit -v`, which
    // is Linux's, as the unwinder of the native executables is.
    for target in targets::runnable()
        .into_iter()
        .filter(|t| t.name().starts_with("linux"))
    {
        let bytes = targets::build(source.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));
        targets::record(target, &[&bytes]);
        if targets::fingerprinting() {
            continue;
        }
        let dir = crate::scratch::path(name);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("program");
        crate::executable::write(&path, &bytes);
        let output = crate::clock::output_within(
            std::process::Command::new("sh")
                .arg("-c")
                .arg("ulimit -v 60000; exec \"$0\"")
                .arg(&path),
            true,
        )
        .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let said = String::from_utf8_lossy(&output.stdout).to_string();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{} said {said} stderr {}",
            target.name(),
            String::from_utf8_lossy(&output.stderr)
        );
        check(&said, target.name());
    }
}

fn a_task_asked_to_end_while_it_waits_for_a_child_ends_the_child_first_and_every_connection_is_closed_once_under_the_scheduler_of_a_test()
 {
    for seed in [22, 0] {
        let source = TEST_SCHEDULER.replace("test_scheduler_with_io(22,", &format!("test_scheduler_with_io({seed},"));
        let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
        assert_eq!(scalar::check(&program), Ok(()), "for {source}");
        let (outcome, _) = scalar::run_poisoning_freed_frames(&scalar::passes(&program), 1 << 20);
        let said = String::from_utf8(outcome.stdout).expect("text");
        assert_eq!(outcome.status, 0, "{said} for {source}");
        closed_once_children_first(&said, &source);
    }
}

fn a_task_asked_to_end_while_it_waits_for_a_child_ends_the_child_first_and_every_connection_is_closed_once_under_the_group_of_a_program()
 {
    run_group_under_ulimit(GROUP, "cancel_join", closed_once_children_first);
}

fn a_three_level_join_chain_cancelled_under_the_group_unlinks_each_waiter_and_closes_children_first()
{
    run_group_under_ulimit(THREE_LEVEL_GROUP, "cancel_join_three_level", |said, target| {
        closed_once_children_first(said, target);
        let closed: Vec<u64> = said
            .lines()
            .filter_map(|l| l.strip_prefix("closed ")?.trim().parse().ok())
            .collect();
        let at = |n: u64| closed.iter().position(|c| *c == n).unwrap();
        for grandchild in [9, 10] {
            for child in [7, 8] {
                assert!(
                    at(grandchild) < at(child),
                    "{grandchild} was closed after {child}: {said} for {target}"
                );
            }
        }
    });
}

fn a_cancelled_task_exiting_done_wakes_its_detached_parked_child_under_the_group() {
    run_group_under_ulimit(DETACHED_CHILD_GROUP, "cancel_join_detached_child", |said, target| {
        let lines: Vec<&str> = said.lines().collect();
        let numbers = |word: &str| -> Vec<u64> {
            lines
                .iter()
                .filter_map(|l| l.strip_prefix(word)?.trim().parse().ok())
                .collect()
        };
        let (opened, closed) = (numbers("opened "), numbers("closed "));
        let once: HashSet<u64> = closed.iter().copied().collect();
        assert_eq!(once.len(), closed.len(), "a connection was closed twice: {said} for {target}");
        assert_eq!(
            opened.iter().copied().collect::<HashSet<u64>>(),
            once,
            "the connections opened are not those closed: {said} for {target}"
        );
        let root_done = lines
            .iter()
            .position(|l| *l == "root done")
            .unwrap_or_else(|| panic!("missing root done: {said} for {target}"));
        for child_conn in ["closed 7", "closed 8"] {
            let pos = lines
                .iter()
                .position(|l| *l == child_conn)
                .unwrap_or_else(|| panic!("missing {child_conn}: {said} for {target}"));
            assert!(
                pos < root_done,
                "{child_conn} ran after root done (child was not woken on .done): {said} for {target}"
            );
        }
    });
}
