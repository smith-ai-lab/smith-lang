---
type: specification
title: Cancellation
description: Ending a group's block is the one way to cancel a task, and a cancelled task ends at once if it is waiting and at its next suspension if it is running.
status: partial
built:
  - "when the block of a scheduler ends, in a native executable and under `test_scheduler`, each task that is still in its group is ended and the frame and the stack it held go back to the pool, the one started last first, so a child is ended before the task that started it, and a block that leaves children waiting for ever, 1,000 times over, asks the system for the memory it asks for 20 times over"
  - "a task is asked to end by a bit of its frame, which each function the task is in reads from its own frame, and after each call that may suspend the task a function leaves at once when the bit is set, with zeros for what it gives, as the call it is in is left by its own callee, and the exit asks the children the function holds to end; when the block of a scheduler ends, each task still in its group is asked to end, and each leaves by those exits, or by the first look of its lambda if it has not run, the one started last first, so a child is ended before its parent; in the block of a loop over a value the exit answers `.stop`, so the loop does not go on to the next element, and the function leaves once the loop has stopped, for a block that calls a function that carries `net`, `time`, or `task`"
  - "the handles of `net` and the `ReadFile`s and `WriteFile`s of `fs` that a task owns when it is ended, in a value, a struct, a tuple, an array, an enum, or a list, or that the lambda of a task that has not run was given, are closed by the handler in force, once, and a peer sees the end of the file while the program goes on, for a thousand such tasks one after another under a limit of 256 descriptors"
  - "a task that is asked to end while it waits for a child asks the child to end and goes on waiting, so the child, and each task and connection under it, ends by its own exits before the task does, also when the task that waits is asked to end by the failure of its parent and not by the end of a block"
  - "not built: the ending of the values a task held that are not children, handles of `net`, or files of `fs`, a group opened inside a task that a scheduler runs, which ends its own children, and the block waiting for the children it cancelled"
---

# Cancellation

Ending a group's block is the one way to cancel. When the block of `with tasks()` ends, each child still running is cancelled. User code cannot end a task in any other way.

```
fn first_page(a: str, b: str) -> Result[List[Byte], NetError] <net, alloc> {
  with tasks()
  ta = spawn { fetch(a) }
  tb = spawn { fetch(b) }
  join(ta)
}
```

`first_page` joins `ta` only. When the block ends, `tb` is cancelled if it has not finished.

## A deadline

Giving up on work that takes too long is ordinary code: spawn the work and a wait, take the first to finish, and let the end of the block cancel the other. This fetches a page, or says that 5 seconds passed.

```
use std.fetch (FetchError, Response, fetch, get)
use std.instant (seconds)
use std.time (sleep, time)

enum Outcome {
  page: Result[Response[65536], FetchError]
  late
}

fn fetch_within_5_seconds(url: str) -> Result[Response[65536], FetchError] <fetch, time, alloc> {
  with tasks()
  work = spawn { Outcome.page(get[65536](url)) }
  wait = spawn {
    sleep(seconds(5))
    Outcome.late
  }
  (finished, _) = first(work, [wait])
  match finished {
    .page(result) { result }
    .late { .err(.failed((url, "the time ran out after 5 seconds"))) }
  }
}
```

If the page comes first, the sleeping child is cancelled when the block ends, and it ends at once, as a waiting task does. If the 5 seconds come first, the fetch is cancelled the same way, and what `get` was waiting for is not waited for. A call of an operation takes no time to give up of its own: the deadline is the second child.

## When it takes effect

A cancelled task that is waiting, as for a read, ends at once. One that is running ends the next time it would suspend, so code that never suspends is never interrupted.

```
use std.bits (u64)
use std.int (wrapping_add)

fn busy(n: u64) -> u64 {
  mut total: u64 = 0
  loop i in 0..n { total = wrapping_add(total, i) }
  total
}

fn leave(n: u64) {
  with tasks()
  _ = spawn { busy(n) }
  ()
}
```

`busy` carries no effect and so never suspends. The block of `leave` ends at once, and the block waits until `busy` has ended on its own, as [Tasks](tasks.md) says.

## Its own children

A task's own children are cancelled with it.

```
fn outer(a: str) <net, alloc> {
  with tasks()
  _ = spawn {
    with tasks()
    _ = spawn { fetch(a) }
    ()
  }
  ()
}
```

When the block of `outer` ends, the child is cancelled, and the grandchild that fetches with it.

## The forms

| The task | Ends |
| --- | --- |
| Waiting, as for a read | At once |
| Running and about to suspend | When it would suspend |
| Running and never suspending | Not interrupted |
| Having children | They are cancelled with it |

Next: [How a task ends](task-ending.md)
