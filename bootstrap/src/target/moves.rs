//! Copying values to new places as if all were copied at once, which every
//! chip needs where a jump gives a block its parameters. The places are
//! registers and places in the frame, and the chip says how to copy between
//! them.

/// A value to copy: `width` bytes from `from` to `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move<L> {
    pub to: L,
    pub from: L,
    pub width: u32,
}

/// One copy of the sequence, in the order they are done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<L> {
    /// Copies from a place to another.
    Copy { to: L, from: L, width: u32 },
    /// Holds what is in `from` aside, before it is overwritten. At most one
    /// value is held at a time.
    Save { from: L, width: u32 },
    /// Copies what was held aside to `to`.
    Restore { to: L, width: u32 },
}

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::hash::Hash;

/// Whether the moves change nothing at all.
pub fn is_empty<L: PartialEq>(moves: &[Move<L>]) -> bool {
    moves.iter().all(|m| m.to == m.from)
}

/// Orders the moves so that doing the steps one after another leaves every
/// place with what it would have after copying all at once. A move whose
/// place is read by no other goes first. When every place left is still to be
/// read, they go round in a circle, and holding one aside breaks it.
pub fn sequence<L: Copy + Eq + Hash>(moves: &[Move<L>]) -> Vec<Step<L>> {
    // `None` as a source is what was held aside.
    let mut left: Vec<(L, Option<L>, u32)> = moves
        .iter()
        .filter(|m| m.to != m.from)
        .map(|m| (m.to, Some(m.from), m.width))
        .collect();
    if left.is_empty() {
        return Vec::new();
    }
    if left.len() <= 16 {
        let mut steps = Vec::with_capacity(left.len());
        while !left.is_empty() {
            let free = (0..left.len()).find(|&i| left.iter().all(|m| m.1 != Some(left[i].0)));
            match free {
                Some(i) => {
                    let (to, from, width) = left.remove(i);
                    steps.push(match from {
                        Some(from) => Step::Copy { to, from, width },
                        None => Step::Restore { to, width },
                    });
                }
                None => {
                    let (place, _, _) = left[0];
                    // What is held aside is what the place holds, which is as wide as
                    // each move that reads it, and not as the move that writes it,
                    // for a vector and a float may take each other's place.
                    let width = (left.iter())
                        .filter(|m| m.1 == Some(place))
                        .map(|m| m.2)
                        .max()
                        .expect("a place that is still to be read is read by a move");
                    steps.push(Step::Save { from: place, width });
                    for m in &mut left {
                        if m.1 == Some(place) {
                            m.1 = None;
                        }
                    }
                }
            }
        }
        return steps;
    }

    let n = left.len();
    let mut reads: HashMap<L, usize> = HashMap::with_capacity(n);
    let mut readers: HashMap<L, Vec<usize>> = HashMap::with_capacity(n);
    let mut writers: HashMap<L, Vec<usize>> = HashMap::with_capacity(n);
    for (i, &(to, from, _)) in left.iter().enumerate() {
        writers.entry(to).or_default().push(i);
        if let Some(src) = from {
            *reads.entry(src).or_insert(0) += 1;
            readers.entry(src).or_default().push(i);
        }
    }

    let mut ready: BinaryHeap<Reverse<usize>> = BinaryHeap::with_capacity(n);
    for (i, &(to, _, _)) in left.iter().enumerate() {
        if reads.get(&to).copied().unwrap_or(0) == 0 {
            ready.push(Reverse(i));
        }
    }

    let mut done = vec![false; n];
    let mut remaining = n;
    let mut next_cycle = 0usize;
    let mut steps = Vec::with_capacity(n);

    while remaining > 0 {
        if let Some(Reverse(i)) = ready.pop() {
            if done[i] {
                continue;
            }
            done[i] = true;
            remaining -= 1;
            let (to, from, width) = left[i];
            steps.push(match from {
                Some(from) => Step::Copy { to, from, width },
                None => Step::Restore { to, width },
            });
            if let Some(src) = from
                && let Some(count) = reads.get_mut(&src)
            {
                *count -= 1;
                if *count == 0
                    && let Some(ws) = writers.get(&src)
                {
                    for &w in ws {
                        if !done[w] {
                            ready.push(Reverse(w));
                        }
                    }
                }
            }
        } else {
            while done[next_cycle] {
                next_cycle += 1;
            }
            let place = left[next_cycle].0;
            let mut width = 0;
            if let Some(rs) = readers.get(&place) {
                for &r in rs {
                    if !done[r] && left[r].1 == Some(place) {
                        width = width.max(left[r].2);
                        left[r].1 = None;
                    }
                }
            }
            debug_assert!(
                width > 0,
                "a place that is still to be read is read by a move"
            );
            steps.push(Step::Save { from: place, width });
            if let Some(count) = reads.get_mut(&place) {
                *count = 0;
            }
            if let Some(ws) = writers.get(&place) {
                for &w in ws {
                    if !done[w] {
                        ready.push(Reverse(w));
                    }
                }
            }
        }
    }
    steps
}
