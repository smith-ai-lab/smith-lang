---
type: specification
title: Test
description: std.test, with expect, expect_ok, expect_err, expect_close, seeded property-based testing (Gen, ChoiceTape, forall, forall_check, and automatic shrinking), stateful command-sequence testing (StateMachine, draw_weighted, stateful), and Failed and Sides.
status: built
---

# Test

`std.test` holds `expect`, `expect_ok`, `expect_err`, `expect_close`, seeded property-based testing (`Gen`, `forall`, `forall_check`, and automatic shrinking), stateful command-sequence testing (`StateMachine`, `draw_weighted`, `stateful`), and `Failed` and `Sides`, which say where a check failed and what each side of a comparison was.

```
use std.test (Failed, expect)

fn test_one_and_one() -> Result[(), Failed] {
  expect { 1 + 1 == 2 }
}
```

`expect` gives `.ok(())` when its check is `true`, and otherwise a `Failed`. It is given its check in braces after it, as one expression, because it reads the code of the check, as [Functions over code](../language/code.md) says. `expect(holds)` with a check held in a name is refused at the call. When unwrapped with [`try`](../language/try.md) (or matched on `.ok`), any comparison or logical predicate in `expect` that [`arith`](../language/arith.md#what-it-starts-from) decides holds as a fact for the rest of the block, so later indexing or arithmetic needs no duplicate `if` guard.

## Unwrapping results and comparing floats

`expect_ok`, `expect_err`, and `expect_close` are ordinary functions that return a `Result` with `Failed` as its error, so they chain with [`try`](../language/try.md) alongside `expect`.

```
use std.test (Failed, expect_close, expect_err, expect_ok)

fn test_helpers() -> Result[(), Failed] {
  got = try expect_ok(parse_args(["--name", "Ada"]))
  _err = try expect_err(parse_args([]))
  expect_close(got.score, 1.0, tol: 0.0001)
}
```

| Function | Signature | Behaviour |
| --- | --- | --- |
| `expect_ok` | `fn expect_ok[T, E](result: take Result[T, E]) -> Result[T, Failed]` (`Fmt[E]`, `Discard[E]`) | Returns `.ok(v)` on `.ok(v)`, and `.err(Failed)` containing the formatted error on `.err(e)`. |
| `expect_err` | `fn expect_err[T, E](result: take Result[T, E]) -> Result[E, Failed]` (`Discard[T]`) | Returns `.ok(e)` on `.err(e)`, and `.err(Failed)` on `.ok(_)`. |
| `expect_close` | `fn expect_close[T](actual: T, expected: T, tol: T) -> Result[(), Failed]` (`f32` or `f64`) | Returns `.ok(())` when `actual` and `expected` are equal (including matching infinities) or within `tol`, and fails on `nan`, negative `tol`, or differing values with `actual` and `expected` in `Failed.sides`. |

## Seeded properties and shrinking

`forall` and `forall_check` run a property deterministically from a `u64` seed using [`std.random`](random.md) (Threefry), record every generator choice on a `ChoiceTape`, and automatically shrink any failing input to a minimal counterexample.

```
use std.test (Failed, expect, forall, forall_check, int_range, list_of)

fn test_add_zero() -> Result[(), Failed] {
  forall(int_range(-100, 100), trials: 50, seed: 42) { n -> n + 0 == n }
}

fn test_list_bound() -> Result[(), Failed] {
  forall_check(list_of(int_range(0, 10), 8), seed: 7) { xs ->
    expect { xs.size <= 8 }
  }
}
```

A generator implements the `Gen[G, out T]` trait:

```
pub trait Gen[G, out T] {
  fn generate(g: G, tape: mut ChoiceTape) -> Option[T] <Alloc>
}
```

Custom generators draw bounded `u64` choices from a `ChoiceTape` (constructed with `choice_tape(seed)`) using `draw_u64` or `draw_biased` (where `0` is the simplest choice) and mark removable variable-length items with `begin_span` and `end_span`. Shrinking deletes recorded spans and minimizes remaining choices toward `0` by binary search, preserving generator invariants (including `filter`, `map`, and `flat_map`).

| Function | Signature | Behaviour |
| --- | --- | --- |
| `int_range` | `fn int_range(lo: Int, hi: Int) -> IntRange` | Inclusive `Int` in `lo..=hi`, shrinking toward `0` (or the endpoint nearest `0`). |
| `nat_range` | `fn nat_range(lo: Nat, hi: Nat) -> NatRange` | Inclusive `Nat` in `lo..=hi`, shrinking toward `lo`. |
| `bool_gen` | `fn bool_gen() -> BoolGen` | `bool`, shrinking `true` toward `false`. |
| `ascii_text` | `fn ascii_text(max_len: Nat) -> AsciiTextGen` | Printable ASCII (`' '` through `'~'`) of length `0..=max_len`. |
| `text_gen` | `fn text_gen(max_len: Nat) -> TextGen` | Valid UTF-8 text of up to `max_len` Unicode scalars (7/8 printable ASCII, 1/8 non-surrogate Unicode). |
| `list_of` | `fn list_of[G: Gen[G, T], T](elem: take G, max_len: Nat) -> ListGen[G]` | `List[T]` of length `0..=max_len`, shrinking length and elements. |
| `option_of` | `fn option_of[G: Gen[G, T], T](elem: take G) -> OptionGen[G]` | `Option[T]`, shrinking `.some(v)` toward `.none`. |
| `one_of` | `fn one_of[T: Copy](items: take List[T]) -> OneOfGen[T]` | Uniform element of `items`, shrinking toward earlier items. |
| `constant` | `fn constant[T: Copy](value: take T) -> ConstantGen[T]` | Always yields `value`. |
| `map` | `fn map[G: Gen[G, T], T, U](inner: take G, f: fn(T) -> U) -> MapGen[G, T, U]` | Transforms generated values with `f`. |
| `flat_map` | `fn flat_map[G: Gen[G, T], T, H: Gen[H, U], U](inner: take G, f: fn(T) -> H) -> FlatMapGen[G, T, H]` | Builds a dependent generator from each generated value. |
| `filter` | `fn filter[G: Gen[G, T], T](inner: take G, pred: fn(T) -> bool; max_tries: Nat = 64) -> FilterGen[G, T]` | Keeps values satisfying `pred` with bounded retries (`max_tries`). |
| `forall` | `fn forall[G: Gen[G, T], T](gen: G, prop: fn(T) -> bool; trials: Nat = 100, seed: u64 = 1) -> Result[(), Failed]` (`Repr[T]`, `Discard[T]`) | Runs `prop` for `trials` seeded inputs; on failure shrinks and returns `Failed` with the seed, trial, shrink count, and minimal counterexample. |
| `forall_check` | `fn forall_check[G: Gen[G, T], T](gen: G, prop: fn(T) -> Result[(), Failed]; trials: Nat = 100, seed: u64 = 1) -> Result[(), Failed]` (`Repr[T]`, `Discard[T]`) | Like `forall`, accepting a check that returns `Result[(), Failed]` (such as `expect`) and preserving its location and `sides`. |

## Stateful command-sequence testing

`stateful` drives a `StateMachine` through deterministically seeded sequences of state-conditioned commands, checks `precondition` before each step and `check_invariant` before the first step and after every step, and shrinks any failing trace to a minimal valid command sequence.

```
use std.int (wrapping_add)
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

fn test_counter_machine() -> Result[(), Failed] {
  stateful(CounterMachine(), trials: 40, max_steps: 25, seed: 7)
}
```

Each step draws its command from its own per-step `ChoiceTape`. `draw_weighted(mut tape, weights)` picks an index in `0..weights.size` proportionally to `weights`, skipping weight-`0` entries; during shrinking it replays the recorded index and rejects any step whose weight has become `0` in the shrunk state. Using fixed command slots with weight `0` for unavailable actions keeps command indices stable as earlier steps are deleted.

When a trial fails in `check_invariant` or `step`, `stateful` shrinks the trace under a bounded evaluation budget:

1. **Step deletion**: removes chunks of redundant steps (halving from half the trace down to single steps), re-checking `precondition` and `draw_weighted` on every candidate so every shrunk trace stays valid.
2. **Argument shrinking**: deletes variable-length choice spans inside each remaining step and minimizes each remaining choice toward `0` by binary search.

The returned `Failed` preserves the failing `expect` location and `sides` and reports the `seed`, `trial`, minimal `steps` count, `shrinks`, and `trace` formatted via `Repr`.

| Item | Signature | Behaviour |
| --- | --- | --- |
| `StateMachine` | `pub trait StateMachine[M, out State, out Cmd]` | Defines `init`, `next_command`, `precondition`, `step`, and `check_invariant` for stateful model-based testing. |
| `draw_weighted` | `fn draw_weighted(tape: mut ChoiceTape, weights: List[Nat]) -> Option[Nat] <Alloc>` | Picks a weighted index in `0..weights.size` (skipping `0` weights), shrinking toward lower indices and rejecting `0`-weight slots on replay. |
| `stateful` | `fn stateful[M: StateMachine[M, State, Cmd], State, Cmd](machine: M; trials: Nat = 50, max_steps: Nat = 30, seed: u64 = 1) -> Result[(), Failed]` (`Repr[Cmd]`, `Discard[State]`, `Discard[Cmd]`) | Runs up to `trials` seeded sequences of up to `max_steps` steps and shrinks any failing trace to a minimal valid reproducer. |

## `Failed` and `Sides`

```
pub struct Failed {
  pub path: str
  pub line: Nat
  pub column: Nat
  pub check: str
  pub sides: Option[Sides]
}

pub struct Sides {
  pub left: str
  pub right: str
}
```

A `Failed` holds the file of the `expect`, its line and column, and the check as it is written. When the check is a comparison, with `==`, `!=`, `<`, `<=`, `>`, or `>=`, or a failed `expect_close`, `sides` holds what each side was, as `repr` writes it, and each side is worked out once. Any other check, `not (a == b)` among them, has no sides. A test that lists no `Alloc` can fail: the failure asks for its memory under a handler of its own.

