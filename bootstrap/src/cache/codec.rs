//! Compact binary encoder and bounds-checked decoder for on-disk cache entries.
//!
//! Uses unsigned LEB128 varints for sizes and indices so AST and scalar IR
//! entries stay small and deserialize in sub-millisecond time. Every decode
//! operation returns `Option<T>` and never panics on truncated or malformed
//! bytes.

use std::collections::{BTreeSet, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use crate::diag::{Error, Pos};

pub(super) struct Encoder {
    pub(super) buf: Vec<u8>,
    /// Line offset subtracted from every encoded `Pos` whose `line >= line_subtract`,
    /// normalizing module-slot-shifted ASTs back to 1-based module lines.
    pub(super) line_subtract: usize,
}

impl Encoder {
    pub(super) fn new() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
            line_subtract: 0,
        }
    }

    pub(super) fn with_line_subtract(line_subtract: usize) -> Self {
        Self {
            buf: Vec::with_capacity(4096),
            line_subtract,
        }
    }

    #[inline]
    pub(super) fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    #[inline]
    pub(super) fn bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    #[inline]
    pub(super) fn u32(&mut self, v: u32) {
        self.var_u64(u64::from(v));
    }

    #[inline]
    pub(super) fn u64(&mut self, v: u64) {
        self.var_u64(v);
    }

    #[inline]
    pub(super) fn usize(&mut self, v: usize) {
        self.var_u64(v as u64);
    }

    #[inline]
    pub(super) fn u64_fixed(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub(super) fn u128(&mut self, v: u128) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub(super) fn i128(&mut self, v: i128) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub(super) fn var_u64(&mut self, mut v: u64) {
        loop {
            let mut byte = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            self.buf.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    #[inline]
    pub(super) fn bytes(&mut self, b: &[u8]) {
        self.usize(b.len());
        self.buf.extend_from_slice(b);
    }

    #[inline]
    pub(super) fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    #[inline]
    pub(super) fn pos(&mut self, pos: Pos) {
        let line = if self.line_subtract > 0 && pos.line >= self.line_subtract {
            pos.line - self.line_subtract
        } else {
            pos.line
        };
        self.usize(line);
        self.usize(pos.col);
    }

    pub(super) fn opt<T>(&mut self, v: &Option<T>, f: impl FnOnce(&mut Self, &T)) {
        match v {
            None => self.u8(0),
            Some(inner) => {
                self.u8(1);
                f(self, inner);
            }
        }
    }

    pub(super) fn slice<T>(&mut self, items: &[T], mut f: impl FnMut(&mut Self, &T)) {
        self.usize(items.len());
        for item in items {
            f(self, item);
        }
    }

    pub(super) fn error(&mut self, e: &Error) {
        self.pos(e.pos);
        self.str(&e.message);
        self.opt(&e.fix, |w, s| w.str(s));
        self.opt(&e.goal, |w, s| w.str(s));
        self.opt(&e.module, |w, s| w.str(s));
        self.bool(e.unbuilt);
    }
}

pub(super) struct Decoder<'a> {
    bytes: &'a [u8],
    at: usize,
    /// Line offset added to every decoded `Pos` whose `line > 0`, placing
    /// normalized module ASTs into the current compilation's module slot.
    pub(super) line_add: usize,
}

impl<'a> Decoder<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            line_add: 0,
        }
    }

    pub(super) fn with_line_add(bytes: &'a [u8], line_add: usize) -> Self {
        Self {
            bytes,
            at: 0,
            line_add,
        }
    }

    pub(super) fn is_finished(&self) -> bool {
        self.at == self.bytes.len()
    }

    pub(super) fn position(&self) -> usize {
        self.at
    }

    #[inline]
    pub(super) fn u8(&mut self) -> Option<u8> {
        let &b = self.bytes.get(self.at)?;
        self.at += 1;
        Some(b)
    }

    #[inline]
    pub(super) fn bool(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn var_u64(&mut self) -> Option<u64> {
        let mut out = 0u64;
        let mut shift = 0u32;
        loop {
            let b = self.u8()?;
            if shift >= 64 {
                return None;
            }
            out |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Some(out);
            }
            shift += 7;
        }
    }

    #[inline]
    pub(super) fn u32(&mut self) -> Option<u32> {
        u32::try_from(self.var_u64()?).ok()
    }

    #[inline]
    pub(super) fn u64(&mut self) -> Option<u64> {
        self.var_u64()
    }

    #[inline]
    pub(super) fn usize(&mut self) -> Option<usize> {
        usize::try_from(self.var_u64()?).ok()
    }

    #[inline]
    pub(super) fn u64_fixed(&mut self) -> Option<u64> {
        let end = self.at.checked_add(8)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(u64::from_le_bytes(slice.try_into().ok()?))
    }

    #[inline]
    pub(super) fn u128(&mut self) -> Option<u128> {
        let end = self.at.checked_add(16)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(u128::from_le_bytes(slice.try_into().ok()?))
    }

    #[inline]
    pub(super) fn i128(&mut self) -> Option<i128> {
        let end = self.at.checked_add(16)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(i128::from_le_bytes(slice.try_into().ok()?))
    }

    #[inline]
    pub(super) fn bytes(&mut self) -> Option<Vec<u8>> {
        let len = self.usize()?;
        let end = self.at.checked_add(len)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice.to_vec())
    }

    #[inline]
    pub(super) fn string(&mut self) -> Option<String> {
        let raw = self.bytes()?;
        String::from_utf8(raw).ok()
    }

    #[inline]
    pub(super) fn pos(&mut self) -> Option<Pos> {
        let line = self.usize()?;
        let col = self.usize()?;
        let line = if self.line_add > 0 && line > 0 {
            line.checked_add(self.line_add)?
        } else {
            line
        };
        Some(Pos { line, col })
    }

    pub(super) fn opt<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        match self.u8()? {
            0 => Some(None),
            1 => Some(Some(f(self)?)),
            _ => None,
        }
    }

    pub(super) fn vec<T>(&mut self, mut f: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let len = self.usize()?;
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(f(self)?);
        }
        Some(out)
    }

    pub(super) fn arc_vec<T>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<Arc<T>>> {
        let len = self.usize()?;
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(Arc::new(f(self)?));
        }
        Some(out)
    }

    pub(super) fn hash_set<T: Eq + Hash>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<HashSet<T>> {
        let len = self.usize()?;
        let mut out = HashSet::with_capacity(len.min(4096));
        for _ in 0..len {
            out.insert(f(self)?);
        }
        Some(out)
    }

    pub(super) fn btree_set<T: Ord>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<BTreeSet<T>> {
        let len = self.usize()?;
        let mut out = BTreeSet::new();
        for _ in 0..len {
            out.insert(f(self)?);
        }
        Some(out)
    }

    pub(super) fn error(&mut self) -> Option<Error> {
        let pos = self.pos()?;
        let message = self.string()?;
        let fix = self.opt(Self::string)?;
        let goal = self.opt(Self::string)?;
        let module = self.opt(Self::string)?;
        let unbuilt = self.bool()?;
        Some(Error {
            pos,
            message,
            fix,
            goal,
            module,
            unbuilt,
        })
    }
}
