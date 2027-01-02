//! How many times the checker compares the two kinds of key its walks look
//! things up by: a definition of the file, and a copy of a function. A walk
//! that looks a key up in a list compares it with each key before it, so that
//! the count grows with the square of the program, and a walk that looks it up
//! by its hash compares it with one or two, so that the count grows with the
//! program. The count does not depend on the machine, as a time does, and is
//! read by `tests/build_scales.rs`.
//!
//! Inlining and threading count too: the parameters and instructions of the
//! blocks that inlining moves into a caller, and of the blocks that threading
//! goes through, which `tests/pass_depth.rs` reads.
//!
//! And every part of the compiler that a test calls counts its steps, which the
//! harness adds up for each test and compares with main: one for each
//! expression the checker checks, one for each instruction the lowering
//! writes, one for each instruction of the program each scalar pass is given,
//! and one for each instruction the evaluator runs. The end of a block is an
//! instruction, so a block of `n` instructions is `n + 1` of them. The count is
//! kept by thread, as each test runs on one, and counting changes nothing that
//! is built.

use std::cell::Cell;

thread_local! {
    static ITEMS: Cell<u64> = const { Cell::new(0) };
    static INSTANCES: Cell<u64> = const { Cell::new(0) };
    static MOVED: Cell<u64> = const { Cell::new(0) };
    static GONE_THROUGH: Cell<u64> = const { Cell::new(0) };
    static STEPS: Cell<u64> = const { Cell::new(0) };
    static PROOFS: Cell<u64> = const { Cell::new(0) };
    static ALLOC_STEPS: Cell<u64> = const { Cell::new(0) };
    static TRAIT_SEARCHES: Cell<u64> = const { Cell::new(0) };
}

/// A part of the compiler took this many steps.
#[inline]
pub fn step(steps: u64) {
    STEPS.set(STEPS.get() + steps);
}

/// The steps taken so far, in the thread that asks.
#[inline]
pub fn steps() -> u64 {
    STEPS.get()
}

/// The register allocator took this many basic steps.
#[inline]
pub fn alloc_step(steps: u64) {
    ALLOC_STEPS.set(ALLOC_STEPS.get() + steps);
}

/// How many basic steps the register allocator has taken so far, in the thread
/// that asks.
#[inline]
pub fn alloc_steps() -> u64 {
    ALLOC_STEPS.get()
}

/// `arith` was asked to prove a goal.
#[inline]
pub fn proof() {
    PROOFS.set(PROOFS.get() + 1);
}

/// How many times `arith` has been asked to prove a goal so far, in the thread
/// that asks.
#[inline]
pub fn proofs() -> u64 {
    PROOFS.get()
}

/// The checker searched for a trait implementation (a cache miss).
#[inline]
pub fn trait_search() {
    TRAIT_SEARCHES.set(TRAIT_SEARCHES.get() + 1);
}

/// How many uncached trait implementation searches this thread has performed.
#[inline]
pub fn trait_searches() -> u64 {
    TRAIT_SEARCHES.get()
}

/// Inlining moved or copied a block of this many parameters and instructions
/// into a caller.
#[inline]
pub fn moved(size: usize) {
    MOVED.set(MOVED.get() + size as u64);
}

/// Threading went through a block of this many parameters and instructions.
#[inline]
pub fn gone_through(size: usize) {
    GONE_THROUGH.set(GONE_THROUGH.get() + size as u64);
}

/// What the scalar passes have looked at so far, in this thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Looked {
    /// The parameters and instructions of the blocks that inlining moved or
    /// copied into a caller, one block each time it was placed and renamed.
    pub moved: u64,
    /// The parameters and instructions of the blocks that threading went
    /// through, one block each time a jump was sent past it.
    pub gone_through: u64,
}

/// What the scalar passes have looked at so far, in the thread that asks.
#[inline]
pub fn looked() -> Looked {
    Looked {
        moved: MOVED.get(),
        gone_through: GONE_THROUGH.get(),
    }
}

/// A definition was compared with another.
#[inline]
pub fn item() {
    ITEMS.set(ITEMS.get() + 1);
}

/// A copy of a function was compared with another.
#[inline]
pub fn instance() {
    INSTANCES.set(INSTANCES.get() + 1);
}

/// How many comparisons of each kind this thread has made so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compared {
    /// Definitions of a file, which `reach` and `recursion` look up.
    pub items: u64,
    /// Copies of a function, which `copies` and the lowering look up.
    pub instances: u64,
}

/// The comparisons made so far by the thread that asks.
#[inline]
pub fn compared() -> Compared {
    Compared {
        items: ITEMS.get(),
        instances: INSTANCES.get(),
    }
}
