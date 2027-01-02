//! What `arith` is given, and what it is asked, when a plain `+`, `-`, or `*`
//! on whole numbers is checked.
//!
//! The facts in scope are the condition of each `if` the operation is inside,
//! which holds in the first block and is false in the `else`, and what each
//! binding that is not a `mut` was given. The range of each value's type and
//! the value of each literal are added when a goal is asked. A `mut` can be
//! given another value between a fact and a use, so nothing is known of one
//! but the range of its type, except inside one round of a loop that assigns
//! it, where the value it holds is tracked as a sum of the variables.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::arith::{Formula, Lin, proves, proves_one_of};
use super::proof_functions::{Held, owed_by};
use super::{
    Body, Checker, DynDim, Int, Numbers, Signature, Ty, addr, blocks, exprs, module_of, params_of,
    pattern_names, statements, written_expr, written_with,
};
use crate::diag::{Error, Pos};
use crate::parser::{
    ArithOp, Call, Expr, Form, Function, Loop, Match, Pattern, Range, Stmt, gives_back,
};

/// Upper bound of an indexed container: a list/slice/str's `.size`, a static
/// constant array dimension, or an immutable runtime `Nat`/`Pos` binding name.
#[derive(Clone, Copy)]
pub(super) enum ArrayBound<'b> {
    List,
    Const(u64),
    Var(&'b str),
}

/// The greatest size of a `List`, a `Slice`, or a `str`, which is below 2 to the
/// 48: each element has at least a byte, and no address has more than 48 bits.
pub(super) const MAX_SIZE: i128 = (1 << 48) - 1;

/// The greatest byte that is a character of its own in UTF-8, so that a
/// place on either side of it falls between characters.
const ASCII_MOST: i128 = 127;

/// What a variable of `arith` stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    /// A name that is not a `mut`, by its place among the names, with the
    /// range of its type.
    Name(usize, i128, i128),
    /// A field read from such a name, written out, with its range.
    Field(String, i128, i128),
    /// A value nothing is known of but the range of its type: a `mut`, or
    /// what a call gives. Each is its own.
    Fresh(usize, i128, i128),
    /// What a call gave, by the place of the call, with the range of its
    /// type. The call is one value, so every fact about it is about the same
    /// variable.
    Call(usize, i128, i128),
    /// A product of two values that are not constants, as it is written in
    /// the variables it multiplies. Nothing is known of it but the facts
    /// that are about the same product.
    Product(String),
    /// Whether a function of a trait holds of values whose type is not
    /// known, as it is written with the values. Nothing is known of it but
    /// the facts that are about the same text.
    Atom(String),
}

impl Key {
    fn range(&self) -> Option<(i128, i128)> {
        match self {
            Key::Name(_, lo, hi)
            | Key::Field(_, lo, hi)
            | Key::Fresh(_, lo, hi)
            | Key::Call(_, lo, hi) => Some((*lo, *hi)),
            Key::Product(_) | Key::Atom(_) => None,
        }
    }
}

/// Whether a type is, or holds, a type parameter.
fn holds_param(t: &Ty) -> bool {
    matches!(t, Ty::Param(_)) || t.args().iter().any(holds_param)
}

/// A function of `Bits` whose result `arith` knows something of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BitOp {
    And,
    Or,
    Xor,
    ShiftLeft,
    ShiftRight,
}

/// A call of a function of `Bits` on a whole number of type `ty`, with the
/// places among its arguments of the two numbers it works on: the number and
/// the other number, or the amount.
#[derive(Clone, Copy, Debug)]
pub(super) struct BitCall {
    pub(super) op: BitOp,
    pub(super) ty: Int,
    pub(super) first: usize,
    pub(super) second: usize,
}

/// A call whose `requires` calls a predicate that `arith` does not read, with
/// every argument known when the program is built, which the kernel works out
/// once the whole program is checked.
pub(super) struct KernelCall {
    pub(super) pos: Pos,
    /// The predicate, by its place among the file's functions.
    pub(super) predicate: usize,
    pub(super) args: Vec<crate::kernel::Value>,
    /// The requirement as it is written, with the arguments put in.
    pub(super) written: String,
    /// The comment above the `requires`, which is the message of the refusal.
    pub(super) note: Option<String>,
}

/// The value of an expression that is written out whole, or none.
fn literal_value(e: &Expr) -> Option<crate::kernel::Value> {
    use crate::kernel::Value;
    match e {
        Expr::Number {
            magnitude,
            negative,
            ..
        } => {
            let n = i128::try_from(*magnitude).ok()?;
            Some(Value::Int(if *negative { -n } else { n }))
        }
        Expr::Text { text, .. } => Some(Value::Text(text.clone())),
        Expr::List { items, .. } | Expr::Tuple { items, .. } => Some(Value::Parts(
            items.iter().map(literal_value).collect::<Option<_>>()?,
        )),
        Expr::Name { name, .. } if name == "true" || name == "false" => {
            Some(Value::Case(usize::from(name == "true"), Vec::new()))
        }
        _ => None,
    }
}

/// The size of a list or a text written out, or of the bytes of a text
/// written out: what is written, a text counted in its bytes.
fn written_size(e: &Expr) -> Option<i128> {
    match e {
        Expr::List { items, .. } => Some(items.len() as i128),
        Expr::Text { text, .. } => Some(text.len() as i128),
        Expr::Field { of, name, .. } if name == "bytes" => match &**of {
            Expr::Text { text, .. } => Some(text.len() as i128),
            _ => None,
        },
        _ => None,
    }
}

/// The places that fall between two characters of the valid UTF-8 `text`,
/// as runs from the least to the greatest of each: every place but the one
/// before a byte that continues a character.
fn literal_boundaries(text: &[u8]) -> Vec<(i128, i128)> {
    let mut runs: Vec<(i128, i128)> = Vec::new();
    for at in 0..=text.len() {
        if text.get(at).is_some_and(|b| b & 0xC0 == 0x80) {
            continue;
        }
        let at = at as i128;
        match runs.last_mut() {
            Some(run) if run.1 + 1 == at => run.1 = at,
            _ => runs.push((at, at)),
        }
    }
    runs
}

/// What `arith` has been told in a body, and the variables it has.
#[derive(Default)]
pub(super) struct Facts {
    /// The calls of the functions of `Bits` that have been checked, by the
    /// place of the call.
    bits: HashMap<usize, BitCall>,
    known: Vec<Formula>,
    /// The names, by their place among the names, that were given a number
    /// that is the same every time, with the number.
    constants: Vec<(usize, i128)>,
    /// The names, by their place among the names, that were given a `bool`
    /// expression whose exact formulas for `true` and `false` are known.
    bool_defs: Vec<(usize, Formula, Formula)>,
    /// The names, by their place among the names, that were given a `bool`
    /// expression whose `arith` formulas for `true` and `false` are known.
    bool_facts: Vec<(usize, Option<Formula>, Option<Formula>)>,
    keys: Vec<Key>,
    ids: HashMap<Key, usize>,
    /// The variable of each field, by its path: one field is one variable,
    /// whichever range the place that made it knew, and the narrowest is kept.
    fields: HashMap<String, usize>,
    /// The variable of each call, by `addr(call)`: one call is one variable,
    /// whichever range the place that made it knew, and the narrowest is kept.
    calls: HashMap<usize, usize>,
    fresh: usize,
    /// While a function's contract is read at a call, the sum each of its
    /// parameters, and its result, stands for there.
    subst: Option<HashMap<String, Lin>>,
    /// While a function's contract is read at a call, the `(true, false)`
    /// formulas each `bool` parameter and `bool` result stands for there.
    bool_subst: Option<HashMap<String, (Formula, Formula)>>,
    /// All names bound in the active `subst` scope (parameters, struct fields,
    /// `result_name`, and enum `ensures` pattern bindings), so a bound name
    /// without a `Lin` or `place` never falls through to an imported top-level
    /// constant of the same name.
    subst_bound: Option<HashSet<String>>,
    /// While a requirement of a trait's function is read, the text and the
    /// type each of its parameters stands for at the call, or in the body of
    /// the implementation, it is read for.
    args: Option<HashMap<String, (String, Ty)>>,
    /// The trait whose function's requirement is read, so that a call it
    /// writes of another function of the trait needs no trait before it.
    pub(super) sibling: Option<usize>,
    /// How many predicates are being read through, one inside another.
    depth: usize,
    /// The `mut`s, by their place among the names, whose value is tracked
    /// through one round of a loop, each with the sum it holds now or none
    /// when it is not known. The newest entry for a place is the one that
    /// counts.
    held: Vec<(usize, Option<Lin>)>,
    /// The version of each `mut`, by its place among the names, that the
    /// facts about its fields are about. A version is never used twice.
    versions: HashMap<usize, usize>,
    epoch: usize,
    /// While the ranges of the `mut`s are solved, the range each `mut` that is
    /// solved holds now, by its place among the names, or none when it is
    /// not known. The newest entry for a place is the one that counts.
    steps: Vec<(usize, Option<Int>)>,
    /// Whether the ranges of the `mut`s are being solved.
    pub(super) solving: bool,
    /// Whether a byte of a text that is read is a variable of its own, which
    /// only a function that may need a `boundary` asks for.
    pub(super) reads_bytes: bool,
    /// Each `boundary(s, i)` that was read, as a fact or as a goal.
    bounds: Vec<Bound>,
    /// Each byte of a text that was read as a whole number.
    bytes: Vec<ByteRead>,
    /// While a function's contract is read at a call, the path of the text
    /// each of its parameters that is a text stands for there.
    paths: Option<HashMap<String, String>>,
    /// The bytes of each text written out, by the path of the name it was
    /// given to, or of the text itself. The newest entry for a path counts.
    literals: Vec<(String, Vec<u8>)>,
    /// While a function's contract is read at a call, the path each of its
    /// parameters that is a struct stands for there, and of each marked
    /// `mut`, as `old(c)`, the path of what it was given.
    places: Option<HashMap<String, String>>,
    /// The `mut`, by its place among the names, that a call has just changed,
    /// and the version of it that what the call ensures is about, which the
    /// assignment of what the call gives back takes instead of a new one.
    given_back: Option<(usize, usize)>,
    /// Postcondition argument snapshots for calls that return an enum whose
    /// function has an `ensures match r { ... }`, keyed by `addr(call)`.
    enum_calls: HashMap<usize, EnumEnsures>,
    /// Variable IDs (0..=1) for calls returning `bool` whose callee has
    /// boolean `ensures` postconditions, keyed by `addr(call)`.
    bool_calls: HashMap<usize, usize>,
    /// Local bindings (by index in `body.names`) that hold the result of an
    /// enum-returning call with an `ensures match r { ... }`.
    enum_names: Vec<(usize, EnumEnsures)>,
    /// For a `Match` or `if` expression of `Result` type, keyed by `addr(m)`,
    /// the `arith` formula known to hold when it evaluates to `.ok(...)`.
    ok_matches: HashMap<usize, Formula>,
    /// For a pre-splice `std.test.expect { P }` call, keyed by `addr(call)`,
    /// the `arith` formula known to hold when it evaluates to `.ok(...)`.
    ok_calls: HashMap<usize, Formula>,
    /// Non-`mut` local bindings (by index in `body.names`) holding a `Result`
    /// whose `.ok(...)` case establishes an `arith` formula.
    ok_names: Vec<(usize, Formula)>,
    /// Path-sensitive narrowed ranges for bindings (by index in `body.names`),
    /// learned from `if` conditions, early-exit guards, `requires`, loop ranges,
    /// and bindings. `None` invalidates any earlier narrowing (e.g. when a `mut`
    /// is assigned). The newest entry for a place is the one that counts.
    narrowed: Vec<(usize, Option<Int>)>,
}

/// Snapshot of a call whose callee returns an enum with an `ensures match`.
#[derive(Clone)]
struct EnumEnsures {
    callee: usize,
    subst: HashMap<String, Lin>,
    bound: HashSet<String>,
}

/// A `boundary(s, i)` that was read: the variable that is the place `i`, the
/// variable that is 1 where the place falls between two characters of `s`
/// and 0 where it does not, the sum the place was when it was read, and the
/// sum of the size of `s`. `arith` does not look inside the fact: it knows it
/// of a place where it was told it of the same place, at 0 and at the size,
/// and on both sides of a byte below 128, as such a byte is a character of
/// its own in UTF-8.
struct Bound {
    text: String,
    at: usize,
    holds: usize,
    sum: Lin,
    size: Option<Lin>,
}

/// A byte of the text `text` that was read: the variable that is its place,
/// the sum the place was when it was read, and the variable that is the byte.
struct ByteRead {
    text: String,
    at: usize,
    place: Lin,
    value: usize,
}

/// How much is known at a moment, to go back to when a block ends.
pub(super) struct Mark {
    known: usize,
    constants: usize,
    bool_defs: usize,
    bool_facts: usize,
    held: usize,
    steps: usize,
    literals: usize,
    enum_names: usize,
    ok_names: usize,
    narrowed: usize,
    versions: HashMap<usize, usize>,
}

impl Facts {
    /// How much is known now, to go back to when a block ends.
    pub(super) fn mark(&self) -> Mark {
        Mark {
            known: self.known.len(),
            constants: self.constants.len(),
            bool_defs: self.bool_defs.len(),
            bool_facts: self.bool_facts.len(),
            held: self.held.len(),
            steps: self.steps.len(),
            literals: self.literals.len(),
            enum_names: self.enum_names.len(),
            ok_names: self.ok_names.len(),
            narrowed: self.narrowed.len(),
            versions: self.versions.clone(),
        }
    }

    /// Forgets what was learned after the mark.
    pub(super) fn reset(&mut self, mark: &Mark) {
        self.known.truncate(mark.known);
        self.constants.truncate(mark.constants);
        self.bool_defs.truncate(mark.bool_defs);
        self.bool_facts.truncate(mark.bool_facts);
        self.held.truncate(mark.held);
        self.steps.truncate(mark.steps);
        self.literals.truncate(mark.literals);
        self.enum_names.truncate(mark.enum_names);
        self.ok_names.truncate(mark.ok_names);
        self.narrowed.truncate(mark.narrowed);
        self.versions.clone_from(&mark.versions);
    }

    /// The current path-sensitive narrowed range for binding `at`, if any.
    pub(super) fn narrowed_range(&self, at: usize) -> Option<Int> {
        self.narrowed
            .iter()
            .rev()
            .find(|(k, _)| *k == at)
            .and_then(|(_, r)| *r)
    }

    /// Extracts single-variable range bounds (including De Morgan negations
    /// and `!=` / open-interval exclusions) from `formula` and intersects them
    /// with each affected binding's current range.
    pub(super) fn narrow_from_formula(&mut self, body: &Body, formula: &Formula) {
        if let Formula::Ge(lin) = formula
            && lin.terms.len() != 1
        {
            return;
        }
        fn collect_conjuncts<'f>(f: &'f Formula, out: &mut Vec<&'f Formula>) {
            match f {
                Formula::And(items) => {
                    for item in items {
                        collect_conjuncts(item, out);
                    }
                }
                other => out.push(other),
            }
        }
        fn single_var_bound(lin: &Lin) -> Option<(usize, bool, i128)> {
            if lin.terms.len() != 1 {
                return None;
            }
            let (&id, &coeff) = lin.terms.iter().next()?;
            if coeff > 0 {
                let rhs = lin.constant.checked_neg()?;
                let q = rhs.div_euclid(coeff);
                let r = rhs.rem_euclid(coeff);
                let lo = if r == 0 { q } else { q.checked_add(1)? };
                Some((id, true, lo))
            } else if coeff < 0 {
                let d = coeff.checked_neg()?;
                let hi = lin.constant.div_euclid(d);
                Some((id, false, hi))
            } else {
                None
            }
        }

        #[derive(Default)]
        struct VarBounds {
            lo: Option<i128>,
            hi: Option<i128>,
            exclusions: Vec<(i128, i128)>,
        }

        let mut conjuncts = Vec::new();
        collect_conjuncts(formula, &mut conjuncts);
        let mut by_id: BTreeMap<usize, VarBounds> = BTreeMap::new();
        for c in conjuncts {
            match c {
                Formula::Ge(lin) => {
                    if let Some((id, is_lo, val)) = single_var_bound(lin) {
                        let entry = by_id.entry(id).or_default();
                        if is_lo {
                            entry.lo = Some(entry.lo.map_or(val, |prev| prev.max(val)));
                        } else {
                            entry.hi = Some(entry.hi.map_or(val, |prev| prev.min(val)));
                        }
                    }
                }
                Formula::Or(items) if items.len() == 2 => {
                    if let (Formula::Ge(l0), Formula::Ge(l1)) = (&items[0], &items[1])
                        && let (Some((id0, is_lo0, v0)), Some((id1, is_lo1, v1))) =
                            (single_var_bound(l0), single_var_bound(l1))
                        && id0 == id1
                        && is_lo0 != is_lo1
                    {
                        let (upper, lower) = if is_lo0 { (v1, v0) } else { (v0, v1) };
                        by_id
                            .entry(id0)
                            .or_default()
                            .exclusions
                            .push((upper, lower));
                    }
                }
                _ => {}
            }
        }
        if by_id.is_empty() {
            return;
        }
        let mut mut_ids: Vec<(usize, usize)> = Vec::new();
        if !body.vars.is_empty() && !self.held.is_empty() {
            for var_name in &body.vars {
                if let Some(at) = body.names.iter().rposition(|(n, _)| n == var_name)
                    && matches!(body.names[at].1, Ty::Int(_))
                    && let Some(Some(lin)) = self.holds(at)
                    && lin.constant == 0
                    && lin.terms.len() == 1
                    && let Some((&var_id, &1)) = lin.terms.iter().next()
                {
                    mut_ids.push((var_id, at));
                }
            }
        }
        for (
            id,
            VarBounds {
                lo: lo_bound,
                hi: hi_bound,
                exclusions,
            },
        ) in by_id
        {
            let mut targets = Vec::new();
            if let Some(&Key::Name(at, _, _)) = self.keys.get(id)
                && at < body.names.len()
                && !body.vars.contains(&body.names[at].0)
            {
                targets.push(at);
            }
            for &(var_id, at) in &mut_ids {
                if var_id == id {
                    targets.push(at);
                }
            }
            for at in targets {
                let Ty::Int(declared) = body.names[at].1 else {
                    continue;
                };
                let current = self.narrowed_range(at).unwrap_or(declared);
                // Preserve >127-bit `u128` upper bounds unless an explicit `i128` upper bound is given.
                if current.ends().is_none() && hi_bound.is_none() {
                    continue;
                }
                let mut lo = current.min();
                let mut hi = if current.ends().is_some() {
                    current.max()
                } else {
                    i128::MAX
                };
                if let Some(b) = lo_bound {
                    lo = lo.max(b);
                }
                if let Some(b) = hi_bound {
                    hi = hi.min(b);
                }
                let mut progress = true;
                while progress && lo <= hi {
                    progress = false;
                    for &(upper, lower) in &exclusions {
                        if lo > upper && lower > lo {
                            lo = lower;
                            progress = true;
                        }
                        if hi < lower && upper < hi {
                            hi = upper;
                            progress = true;
                        }
                    }
                }
                if lo <= hi
                    && let Some(narrow) = Int::between(lo, hi)
                    && narrow != current
                    && current.holds(narrow)
                {
                    self.narrowed.push((at, Some(narrow)));
                }
            }
        }
    }

    /// The bytes a text was written with, by its path, when it was written out.
    fn literal(&self, path: &str) -> Option<&[u8]> {
        (self.literals.iter().rev())
            .find(|(p, _)| p == path)
            .map(|(_, text)| text.as_slice())
    }

    /// The `mut` at `at` may hold another value: nothing known of its
    /// fields so far is known of what it holds now.
    fn bump(&mut self, at: usize) {
        if !self.narrowed.is_empty() && self.narrowed_range(at).is_some() {
            self.narrowed.push((at, None));
        }
        if self.solving {
            self.steps.push((at, None));
        }
        if let Some((changed, version)) = self.given_back.take()
            && changed == at
        {
            self.versions.insert(at, version);
            return;
        }
        self.epoch += 1;
        self.versions.insert(at, self.epoch);
    }

    /// Notes that `call`, a call of the function `name` of `Bits` on a whole
    /// number of type `ty`, is one whose result `arith` knows something of.
    pub(super) fn note_bit_call(&mut self, call: &Call, sig: &Signature, name: &str, ty: Int) {
        let op = match name {
            "bit_and" => BitOp::And,
            "bit_or" => BitOp::Or,
            "bit_xor" => BitOp::Xor,
            "shift_left" => BitOp::ShiftLeft,
            "shift_right" => BitOp::ShiftRight,
            _ => return,
        };
        let Some(places) = params_of(&sig.params, sig.by_position(), &call.args) else {
            return;
        };
        let (Some(first), Some(second)) = (
            places.iter().position(|p| *p == 0),
            places.iter().position(|p| *p == 1),
        ) else {
            return;
        };
        let info = BitCall {
            op,
            ty,
            first,
            second,
        };
        self.bits.insert(addr(call), info);
    }

    /// What the `mut` at `at` holds, when it is tracked: the sum, or none
    /// when it is not known.
    /// The range the `mut` at `at` holds now, where it is known.
    pub(super) fn step(&self, at: usize) -> Option<Int> {
        self.steps
            .iter()
            .rfind(|(k, _)| *k == at)
            .and_then(|(_, v)| *v)
    }

    /// The `mut` at `at` was given a value whose range is not known.
    pub(super) fn unset_step(&mut self, at: usize) {
        self.steps.push((at, None));
    }

    /// The `mut` at `at` was given a value of the range `held`.
    pub(super) fn set_step(&mut self, at: usize, held: Int) {
        self.steps.push((at, Some(held)));
    }

    fn holds(&self, at: usize) -> Option<&Option<Lin>> {
        self.held.iter().rfind(|(k, _)| *k == at).map(|(_, v)| v)
    }

    /// Allocates a fresh variable with the range of `t` for a `mut` whose
    /// value is otherwise unknown, or none when `t` has no `i128` bounds.
    fn fresh_int(&mut self, t: Int) -> Option<Lin> {
        let (lo, hi) = t.ends()?;
        self.fresh += 1;
        let id = self.id(Key::Fresh(self.fresh, lo, hi));
        Some(Lin {
            terms: BTreeMap::from([(id, 1)]),
            constant: 0,
        })
    }

    /// Tracks the `mut` whole number at `at` with a fresh variable of `t`.
    pub(super) fn track_fresh_int(&mut self, at: usize, t: Int) {
        let held = self.fresh_int(t);
        self.held.push((at, held));
    }

    fn id(&mut self, key: Key) -> usize {
        if let Key::Field(path, lo, hi) = &key {
            if let Some(&id) = self.fields.get(path) {
                if let Key::Field(_, least, most) = &mut self.keys[id] {
                    *least = (*least).max(*lo);
                    *most = (*most).min(*hi);
                }
                return id;
            }
            self.fields.insert(path.clone(), self.keys.len());
            self.keys.push(key);
            return self.keys.len() - 1;
        }
        if let Key::Call(call_addr, lo, hi) = &key {
            if let Some(&id) = self.calls.get(call_addr) {
                if let Key::Call(_, least, most) = &mut self.keys[id] {
                    *least = (*least).max(*lo);
                    *most = (*most).min(*hi);
                }
                return id;
            }
            self.calls.insert(*call_addr, self.keys.len());
            self.keys.push(key);
            return self.keys.len() - 1;
        }
        if let Some(id) = self.ids.get(&key) {
            return *id;
        }
        self.keys.push(key.clone());
        self.ids.insert(key, self.keys.len() - 1);
        self.keys.len() - 1
    }
}

/// The least and the greatest value of the sum `lin`, from the range of each
/// variable it is a sum of, cut by each fact that bounds that variable alone.
fn known_bounds(facts: &Facts, lin: &Lin) -> Option<(i128, i128)> {
    let (mut low, mut high) = (lin.constant, lin.constant);
    for (&id, &k) in &lin.terms {
        let (mut lo, mut hi) = facts.keys[id].range()?;
        for f in &facts.known {
            let Formula::Ge(l) = f else { continue };
            let mut one = l.terms.iter();
            let (Some((&at, &c)), None) = (one.next(), one.next()) else {
                continue;
            };
            if at != id || c == 0 {
                continue;
            }
            // `c * x + constant >= 0`.
            if c > 0 {
                lo = lo.max(
                    (-l.constant).div_euclid(c) + i128::from((-l.constant).rem_euclid(c) != 0),
                );
            } else {
                hi = hi.min(l.constant.div_euclid(-c));
            }
        }
        let (a, b) = (k.checked_mul(lo)?, k.checked_mul(hi)?);
        low = low.checked_add(a.min(b))?;
        high = high.checked_add(a.max(b))?;
    }
    Some((low, high))
}

/// Turns expressions into sums of variables.
struct Builder<'b, 'a> {
    checker: &'b Checker<'a>,
    body: &'b Body<'a>,
    facts: &'b mut Facts,
    /// Whether an expression arith knows nothing of is a variable of its own,
    /// as it is when a goal is asked, and not left out, as it is for a fact.
    goal: bool,
    /// Whether a number grew too large to hold.
    overflow: bool,
    /// Whether the expression being lowered is a callee parameter's default,
    /// which may not read the caller's local names.
    in_default: bool,
}

fn constant(n: i128) -> Lin {
    Lin {
        terms: BTreeMap::new(),
        constant: n,
    }
}

impl Builder<'_, '_> {
    fn range_of(&self, e: &Expr) -> (i128, i128) {
        match self.checker.expr_type(addr(e)) {
            Some(Ty::Int(t)) => (t.min(), t.max()),
            _ => (i128::MIN / 4, i128::MAX / 4),
        }
    }

    fn variable(&mut self, key: Key) -> Lin {
        let id = self.facts.id(key);
        Lin {
            terms: BTreeMap::from([(id, 1)]),
            constant: 0,
        }
    }

    /// The linear sum for top-level integer value `f`: an exact constant when
    /// its proven bounds are a singleton, or a shared variable with its proven
    /// bounds otherwise.
    fn top_value_lin(&mut self, f: usize) -> Option<Lin> {
        let (lo, hi) = self.checker.defs.top_value_bounds(f)?;
        if lo == hi {
            Some(constant(lo))
        } else {
            Some(self.variable(Key::Field(format!("^{f}"), lo, hi)))
        }
    }

    /// What `old(n)` stands for, where `n` is a parameter marked `mut` that
    /// is a whole number: what the call gave it, which is what the name held
    /// when the body began.
    fn old_value(&mut self, e: &Expr, call: &Call) -> Option<Lin> {
        if let Some(sums) = &self.facts.subst {
            return sums.get(&old_of(self.checker.defs, call)?).cloned();
        }
        if self.in_default {
            return None;
        }
        let name = super::mut_parameters::old_name(self.checker.defs, call)?;
        let at = self.body.names.iter().rposition(|(n, _)| n == name)?;
        match &self.body.names[at].1 {
            Ty::Int(t) => Some(self.variable(Key::Name(at, t.min(), t.max()))),
            _ => self.goal.then(|| self.fresh(e)),
        }
    }

    fn fresh(&mut self, e: &Expr) -> Lin {
        let (lo, hi) = self.range_of(e);
        self.facts.fresh += 1;
        let key = Key::Fresh(self.facts.fresh, lo, hi);
        self.variable(key)
    }

    /// The value of the quotient or the remainder `e` of `l` by `r`, which is
    /// a value of its own, about which what is true of every pair is said:
    /// for a divisor that is a number above zero, the quotient times it is
    /// within less than the divisor of the dividend, and the remainder is the
    /// dividend less that; for an unsigned dividend, neither is above it, and
    /// the remainder is below the divisor.
    fn quotient(
        &mut self,
        e: &Expr,
        (op, left): (ArithOp, &Expr),
        (l, r): (Option<Lin>, Option<Lin>),
    ) -> Lin {
        let (lo, hi) = self.range_of(left);
        let unsigned = lo >= 0 && matches!(self.checker.expr_type(addr(left)), Some(Ty::Int(_)));
        let k = r
            .as_ref()
            .filter(|r| r.terms.is_empty() && r.constant > 0)
            .map(|r| r.constant);
        let value = match (op, k, &l) {
            (ArithOp::Rem, Some(k), Some(l)) => {
                // Its quotient is a value, and the remainder is the dividend
                // less k times it.
                self.facts.fresh += 1;
                let key = Key::Fresh(self.facts.fresh, lo.min(0), hi.max(0));
                let q = self.variable(key);
                self.bound_quotient(l, k, &q, unsigned);
                let value = self.combine(l, -k, &q);
                if unsigned {
                    self.state(value.clone());
                    let mut within = value.negated().expect("small");
                    within.constant = within.constant.saturating_add(k - 1);
                    self.state(within);
                }
                return value;
            }
            _ => self.fresh(e),
        };
        if let (ArithOp::Div, Some(k), Some(l)) = (op, k, &l) {
            self.bound_quotient(l, k, &value, unsigned);
        }
        if unsigned && let Some(l) = &l {
            // Neither the quotient nor the remainder is above the dividend,
            // which is so for every divisor above zero.
            if let Some(mut under) = value.negated() {
                under = self.combine(&under, 1, l);
                self.state(under);
            }
        }
        if let (ArithOp::Rem, true, Some(r)) = (op, unsigned, &r) {
            // And the remainder is below the divisor.
            if let Some(mut below) = value.negated() {
                below = self.combine(&below, 1, r);
                below.constant = below.constant.saturating_sub(1);
                self.state(below);
            }
        }
        value
    }

    /// Says that `k * q` is within `k - 1` of `a`, which is so of `q`, the
    /// quotient of `a` by the number `k` above zero, rounded toward zero.
    fn bound_quotient(&mut self, a: &Lin, k: i128, q: &Lin, unsigned: bool) {
        let scaled = self.scaled(k, q);
        // a - k*q + (k - 1) >= 0 and k*q - a + (k - 1) >= 0, and for a number
        // that is not negative, a - k*q >= 0.
        let mut above = self.combine(a, -1, &scaled);
        if !unsigned {
            above.constant = above.constant.saturating_add(k - 1);
        }
        self.state(above);
        let mut below = self.combine(&scaled, -1, a);
        below.constant = below.constant.saturating_add(k - 1);
        self.state(below);
    }

    /// `a + k * b`, where a number that is too large is noted.
    fn combine(&mut self, a: &Lin, k: i128, b: &Lin) -> Lin {
        let mut out = a.clone();
        let mut step = |x: Option<i128>| match x {
            Some(x) => x,
            None => {
                self.overflow = true;
                0
            }
        };
        for (v, n) in &b.terms {
            let sum = step(
                k.checked_mul(*n)
                    .and_then(|m| out.terms.get(v).unwrap_or(&0).checked_add(m)),
            );
            if sum == 0 {
                out.terms.remove(v);
            } else {
                out.terms.insert(*v, sum);
            }
        }
        out.constant = step(
            k.checked_mul(b.constant)
                .and_then(|m| out.constant.checked_add(m)),
        );
        out
    }

    fn scaled(&mut self, k: i128, a: &Lin) -> Lin {
        self.combine(&constant(0), k, a)
    }

    fn show(&self, l: &Lin) -> String {
        let terms: Vec<String> = l.terms.iter().map(|(v, k)| format!("{k}v{v}")).collect();
        format!("{}+{}", terms.join("+"), l.constant)
    }

    /// The sum an expression stands for, or none when it is left out as a
    /// fact because nothing is known of a part of it.
    fn lin(&mut self, e: &Expr) -> Option<Lin> {
        // A range whose greatest number is above `i128::MAX` has no fact, as no
        // bound of it is a number the proof holds, so nothing is proven of a
        // value of one. A number written is its own value, whatever range it is
        // taken at. A product of two values that are not constants is one
        // value with no range, whatever range its type has, so it is read
        // below, where its sides are known.
        if !matches!(
            e,
            Expr::Number { .. }
                | Expr::Arith {
                    op: ArithOp::Mul,
                    ..
                }
        ) && matches!(self.checker.expr_type(addr(e)), Some(Ty::Int(t)) if t.ends().is_none())
            || (!self.in_default
                && matches!(e, Expr::Name { name, .. } if matches!(
                    self.body.names.iter().rev().find(|(n, _)| n == name),
                    Some((_, Ty::Int(t))) if t.ends().is_none())))
        {
            self.overflow = true;
            return None;
        }
        match e {
            Expr::Number {
                magnitude,
                negative,
                ..
            } => {
                let n = i128::try_from(*magnitude).unwrap_or_else(|_| {
                    self.overflow = true;
                    0
                });
                Some(constant(if *negative { -n } else { n }))
            }
            Expr::Name { name, pos } if self.facts.subst.is_some() => {
                if let Some(lin) = self.facts.subst.as_ref().and_then(|s| s.get(name)) {
                    return Some(lin.clone());
                }
                if self
                    .facts
                    .subst_bound
                    .as_ref()
                    .is_some_and(|bound| bound.contains(name))
                {
                    return None;
                }
                let f = self.checker.defs.top_value_at(*pos, name)?;
                self.top_value_lin(f)
            }
            Expr::Name { .. } if self.in_default => {
                let Some(Ty::Int(t)) = self.checker.expr_type(addr(e)) else {
                    return None;
                };
                let Some((lo, hi)) = t.ends() else {
                    self.overflow = true;
                    return None;
                };
                if lo == hi {
                    Some(constant(lo))
                } else {
                    self.goal.then(|| self.fresh(e))
                }
            }
            Expr::Name { name, pos } => {
                if let Some(at) = self.body.names.iter().rposition(|(n, _)| n == name) {
                    let Ty::Int(t) = &self.body.names[at].1 else {
                        return None;
                    };
                    if self.body.vars.contains(name) {
                        if let Some(Some(held)) = self.facts.holds(at) {
                            return Some(held.clone());
                        }
                        return self.goal.then(|| self.fresh(e));
                    }
                    if let Some((_, n)) = self.facts.constants.iter().rfind(|(k, _)| *k == at) {
                        return Some(constant(*n));
                    }
                    return Some(self.variable(Key::Name(at, t.min(), t.max())));
                }
                let f = self.checker.defs.top_value_at(*pos, name)?;
                self.top_value_lin(f)
            }
            Expr::Field { of, name, .. } if name == "size" && self.facts.subst.is_some() => {
                let list = match &**of {
                    Expr::Name { name, .. } => Some(name.as_str()),
                    // The bytes of a text parameter are as many as the text.
                    Expr::Field { of, name, .. } if name == "bytes" => match &**of {
                        Expr::Name { name, .. }
                            if (self.facts.args.as_ref())
                                .and_then(|args| args.get(name))
                                .is_some_and(|(_, ty)| matches!(ty, Ty::Text)) =>
                        {
                            Some(name.as_str())
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(list) = list
                    && let Some(sum) = self
                        .facts
                        .subst
                        .as_ref()
                        .and_then(|s| s.get(&format!("{list}.size")).cloned())
                {
                    return Some(sum);
                }
                if self.facts.places.is_some()
                    && let Some(path) = self.path(e)
                {
                    let (lo, mut hi) = self.range_of(e);
                    if let Some(most) = self.size_most(of) {
                        hi = hi.min(most);
                    }
                    return Some(self.variable(Key::Field(path, lo, hi)));
                }
                None
            }
            // A list or a text written out has the size of what is written.
            Expr::Field { of, name, .. } if name == "size" && written_size(of).is_some() => {
                self.list_size(of)
            }
            Expr::Field { of, name, .. }
                if name == "size"
                    && matches!(self.checker.expr_type(addr(of)), Some(Ty::Array(_, _))) =>
            {
                let Some(Ty::Array(_, n)) = self.checker.expr_type(addr(of)) else {
                    unreachable!()
                };
                Some(constant(*n as i128))
            }
            Expr::Field { of, name, .. } => {
                let (lo, mut hi) = self.range_of(e);
                if name == "size"
                    && let Some(most) = self.size_most(of)
                {
                    hi = hi.min(most);
                }
                self.hold_along(e);
                match self.path(e) {
                    Some(path) => Some(self.variable(Key::Field(path, lo, hi))),
                    None => self.goal.then(|| {
                        self.facts.fresh += 1;
                        let key = Key::Fresh(self.facts.fresh, lo, hi);
                        self.variable(key)
                    }),
                }
            }
            Expr::Arith {
                op, left, right, ..
            } => {
                if matches!(op, ArithOp::Div | ArithOp::Rem) {
                    // Two numbers that are known are divided now, and what is
                    // not known is one value, of the range of its type.
                    let (l, r) = (self.lin(left), self.lin(right));
                    if let (Some(l), Some(r)) = (&l, &r)
                        && l.terms.is_empty()
                        && r.terms.is_empty()
                        && let Some(n) = match op {
                            ArithOp::Div => l.constant.checked_div(r.constant),
                            _ => l.constant.checked_rem(r.constant),
                        }
                    {
                        return Some(Lin {
                            terms: BTreeMap::new(),
                            constant: n,
                        });
                    }
                    return Some(self.quotient(e, (*op, left), (l, r)));
                }
                let (l, r) = (self.lin(left), self.lin(right));
                let (l, r) = (l?, r?);
                Some(match op {
                    ArithOp::Div | ArithOp::Rem => unreachable!("one value"),
                    ArithOp::Pow => return None,
                    ArithOp::Add => self.combine(&l, 1, &r),
                    ArithOp::Sub => self.combine(&l, -1, &r),
                    ArithOp::Mul => {
                        let wide = matches!(self.checker.expr_type(addr(e)), Some(Ty::Int(t)) if t.ends().is_none());
                        let scaled = if l.terms.is_empty() {
                            Some(self.scaled(l.constant, &r))
                        } else if r.terms.is_empty() {
                            Some(self.scaled(r.constant, &l))
                        } else {
                            None
                        };
                        if let Some(scaled) = scaled {
                            if wide && known_bounds(self.facts, &scaled).is_none() {
                                self.overflow = true;
                                return None;
                            }
                            scaled
                        } else {
                            let (a, b) = (self.show(&l), self.show(&r));
                            let key = if a <= b {
                                format!("{a}*{b}")
                            } else {
                                format!("{b}*{a}")
                            };
                            self.variable(Key::Product(key))
                        }
                    }
                })
            }
            Expr::Call(call) if super::mut_parameters::is_old(self.checker.defs, call) => {
                self.old_value(e, call)
            }
            Expr::Call(call)
                if call.qualifier.is_none()
                    && call.args.is_empty()
                    && crate::parser::value_name(&call.callee).is_some() =>
            {
                let f = self.checker.defs.function(call.name_pos, &call.callee)?;
                self.top_value_lin(f)
            }
            Expr::Call(call)
                if self.facts.subst.is_none() && self.facts.bits.contains_key(&addr(call)) =>
            {
                self.bit_call(call)
            }
            Expr::Call(call) => {
                let (lo, hi) = match self.checker.expr_type(addr(e)) {
                    Some(Ty::Int(t)) => (t.min(), t.max()),
                    _ => return self.goal.then(|| self.fresh(e)),
                };
                Some(self.variable(Key::Call(addr(call), lo, hi)))
            }
            Expr::Index { of, index, .. } if self.facts.reads_bytes => match self.text_of_bytes(of)
            {
                Some(text) => self.byte(e, text, index),
                None => match self.path(e) {
                    Some(path) => {
                        let (lo, hi) = self.range_of(e);
                        Some(self.variable(Key::Field(path, lo, hi)))
                    }
                    None => self.goal.then(|| self.fresh(e)),
                },
            },
            Expr::Index { .. } => match self.path(e) {
                Some(path) => {
                    let (lo, hi) = self.range_of(e);
                    Some(self.variable(Key::Field(path, lo, hi)))
                }
                None => self.goal.then(|| self.fresh(e)),
            },
            _ => self.goal.then(|| self.fresh(e)),
        }
    }

    /// The path of the text whose bytes `of` reads, when it is a text or the
    /// bytes of one.
    fn text_of_bytes(&self, of: &Expr) -> Option<String> {
        let text = match of {
            Expr::Field { of, name, .. } if name == "bytes" => &**of,
            of => of,
        };
        (self.is_text(text) || matches!(self.checker.expr_type(addr(text)), Some(Ty::Text)))
            .then(|| self.path(text))
            .flatten()
    }

    /// The byte at `index` of the text `text`, which `e` reads: a variable of
    /// its own, whose place is noted, so that a byte below 128 is known to
    /// stand between two characters.
    fn byte(&mut self, e: &Expr, text: String, index: &Expr) -> Option<Lin> {
        let Some(place) = self.lin(index) else {
            return self.goal.then(|| self.fresh(e));
        };
        self.facts.fresh += 1;
        let at = self
            .facts
            .id(Key::Fresh(self.facts.fresh, i128::MIN / 4, i128::MAX / 4));
        let value = self.fresh(e);
        let me = Lin {
            terms: BTreeMap::from([(at, 1)]),
            constant: 0,
        };
        let up = self.combine(&me, -1, &place);
        let down = self.combine(&place, -1, &me);
        self.state(up);
        self.state(down);
        let (&value_id, _) = value.terms.iter().next().expect("one variable");
        self.facts.bytes.push(ByteRead {
            text,
            at,
            place,
            value: value_id,
        });
        Some(value)
    }

    /// What each struct that a field is read from holds, along the field
    /// reads and the items of lists `e` is made of.
    fn hold_along(&mut self, e: &Expr) {
        let mut at = e;
        while let Expr::Field { of, .. } | Expr::Index { of, .. } = at {
            self.hold_proof_fields(of);
            at = of;
        }
    }

    /// A struct that holds a proof is a value whose fields the proof is of, so
    /// what each proof field says of the fields of `of` is known wherever
    /// `of` is read from.
    fn hold_proof_fields(&mut self, of: &Expr) {
        if self.facts.subst.is_some() {
            return;
        }
        let Some(Ty::Struct(s, _)) = self.checker.expr_type(addr(of)) else {
            return;
        };
        let defs = self.checker.defs;
        let def = &defs.file.structs[*s];
        if def.fields.iter().all(|f| f.ty.statement.is_none()) {
            return;
        }
        let Some(path) = self.path(of) else {
            return;
        };
        let mut sums = HashMap::new();
        for (field, ty) in def.fields.iter().zip(&defs.fields[*s]) {
            match ty {
                Ty::Int(t) => {
                    let key = Key::Field(format!("{path}.{}", field.name), t.min(), t.max());
                    let sum = self.variable(key);
                    sums.insert(field.name.clone(), sum);
                }
                Ty::List(_) | Ty::Slice(_) | Ty::Text => {
                    let key = Key::Field(format!("{path}.{}.size", field.name), 0, MAX_SIZE);
                    let sum = self.variable(key);
                    sums.insert(format!("{}.size", field.name), sum);
                }
                _ => {}
            }
        }
        let bound: HashSet<String> = def.fields.iter().map(|f| f.name.clone()).collect();
        let overflow = self.overflow;
        for field in &def.fields {
            let Some(statement) = field.ty.statement.as_deref() else {
                continue;
            };
            self.facts.subst = Some(sums.clone());
            self.facts.subst_bound = Some(bound.clone());
            let said = self.checker.said(self.body, self.facts, statement, true);
            self.facts.subst = None;
            self.facts.subst_bound = None;
            if let Some(said) = said
                && !self.facts.known.contains(&said)
            {
                self.facts.known.push(said);
            }
        }
        self.overflow = overflow;
    }

    /// Whether `goal` follows from what is known.
    fn provable(&mut self, goal: &Formula) -> bool {
        let used = background(self.facts, std::iter::once(goal));
        proves(&used, goal)
    }

    /// Says that `lin >= 0`, which is so whatever values the call is given.
    fn state(&mut self, lin: Lin) {
        let fact = Formula::Ge(lin);
        if !self.facts.known.contains(&fact) {
            self.facts.known.push(fact);
        }
    }

    /// The sum a call of a function of `Bits` stands for: the number it
    /// gives, which of an unsigned number is known by what is known of its
    /// operands, where that is true of every value.
    ///
    /// - `bit_and(a, b)` is at most `a` and at most `b`.
    /// - `bit_or(a, b)` and `bit_xor(a, b)` are below the least power of two
    ///   that is above both `a` and `b`.
    /// - `shift_right(a, k)` by a number `k` is `a / 2^k`, rounded down.
    /// - `shift_left(a, k)` by a number `k` is `a * 2^k` when that is proven
    ///   to fit the type, since no bit is dropped.
    fn bit_call(&mut self, call: &Call) -> Option<Lin> {
        let info = self.facts.bits[&addr(call)];
        let t = info.ty;
        let result = {
            let key = Key::Call(addr(call), t.min(), t.max());
            self.variable(key)
        };
        let operands = (
            self.lin(&call.args[info.first].value),
            self.lin(&call.args[info.second].value),
        );
        let (Some(a), Some(b)) = operands else {
            return Some(result);
        };
        // A number too large for the facts is no fact, and no overflow of
        // the operands.
        let base = self.overflow;
        match info.op {
            BitOp::And if !t.signed() => {
                for side in [&a, &b] {
                    let up = self.combine(side, -1, &result);
                    if self.overflow == base {
                        self.state(up);
                    }
                }
            }
            BitOp::Or | BitOp::Xor if !t.signed() => {
                // The least number of bits that both operands are proven to
                // fit, found by halving, as what fits more bits fits fewer.
                let (mut low, mut high) = (0u32, t.bits());
                while low < high {
                    let mid = low + (high - low) / 2;
                    let top = (1i128 << mid) - 1;
                    let both = Formula::And(vec![
                        Formula::Ge(self.combine(&constant(top), -1, &a)),
                        Formula::Ge(self.combine(&constant(top), -1, &b)),
                    ]);
                    if self.overflow != base {
                        self.overflow = base;
                        return Some(result);
                    }
                    if self.provable(&both) {
                        high = mid;
                    } else {
                        low = mid + 1;
                    }
                }
                if low < t.bits() {
                    let top = constant((1i128 << low) - 1);
                    let up = self.combine(&top, -1, &result);
                    if self.overflow == base {
                        self.state(up);
                    }
                }
            }
            BitOp::ShiftRight if !t.signed() => {
                if let Some(power) = self.power(&b) {
                    // `power * result <= a <= power * result + power - 1`.
                    let scaled = self.scaled(power, &result);
                    let low = self.combine(&a, -1, &scaled);
                    let mut high = self.combine(&scaled, -1, &a);
                    high.constant = high.constant.saturating_add(power - 1);
                    if self.overflow == base {
                        self.state(low);
                        self.state(high);
                    }
                }
            }
            BitOp::ShiftLeft => {
                if let Some(power) = self.power(&b) {
                    let product = self.scaled(power, &a);
                    let (mut up, down) = (
                        product.negated().unwrap_or_default(),
                        self.combine(&product, 1, &constant(t.min().saturating_neg())),
                    );
                    up.constant = up.constant.saturating_add(t.max());
                    let fits = Formula::And(vec![Formula::Ge(up), Formula::Ge(down)]);
                    if self.overflow == base && self.provable(&fits) {
                        return Some(product);
                    }
                }
            }
            _ => {}
        }
        self.overflow = base;
        Some(result)
    }

    /// Two to the power of the amount `by` of a shift, when the amount is a
    /// number below 64.
    fn power(&self, by: &Lin) -> Option<i128> {
        let k = u32::try_from(by.constant).ok().filter(|k| *k < 64)?;
        by.terms.is_empty().then(|| 1i128 << k)
    }

    /// The sum a bound stands for: the name, or the size of `xs` for `xs.size`.
    fn bound(&mut self, name: &str, pos: Pos) -> Option<Lin> {
        let name_of = |n: &str| Expr::Name {
            name: n.to_string(),
            pos,
        };
        match name.strip_suffix(".size") {
            Some(list) => self.list_size(&name_of(list)),
            None => self.lin(&name_of(name)),
        }
    }

    /// The linear expression for a runtime array dimension (`"n"` or `"img.h"`
    /// or `"a.b.h"`), matching the `Key::Name` or `Key::Field` produced for
    /// user-written expressions of the same name or field path.
    fn dyn_dim_lin(&mut self, name: &str) -> Option<Lin> {
        let Some((root_name, rest)) = name.split_once('.') else {
            return self.lin(&Expr::Name {
                name: name.to_string(),
                pos: Pos { line: 0, col: 0 },
            });
        };
        if self.facts.subst.is_some() {
            return None;
        }
        let at = self.body.names.iter().rposition(|(n, _)| n == root_name)?;
        let ty = super::dyn_dim_ty(self.checker.defs, &self.body.names, name)?;
        let Ty::Int(t) = ty else {
            return None;
        };
        if t.ends().is_none() {
            self.overflow = true;
            return None;
        }
        let path = format!("{}.{rest}", root(self.body, self.facts, at));
        Some(self.variable(Key::Field(path, t.min(), t.max())))
    }

    /// The sum the size of the list `of` stands for.
    pub(super) fn list_size(&mut self, of: &Expr) -> Option<Lin> {
        // A list or a text written out has the size of what is written.
        if let Some(size) = written_size(of) {
            return Some(constant(size));
        }
        // A piece `xs[from..to]` has size `to - from`.
        if let Expr::Slice { of, from, to, .. } = of {
            let start = match from {
                Some(f) => self.lin(f)?,
                None => constant(0),
            };
            let end = match to {
                Some(t) => self.lin(t)?,
                None => self.list_size(of)?,
            };
            return Some(self.combine(&end, -1, &start));
        }
        let range = (0, self.size_most(of).unwrap_or(u64::MAX as i128));
        if self.facts.subst.is_some() {
            return None;
        }
        self.hold_along(of);
        match self.path(of) {
            Some(path) => Some(self.variable(Key::Field(format!("{path}.size"), range.0, range.1))),
            None => self.goal.then(|| {
                self.facts.fresh += 1;
                let key = Key::Fresh(self.facts.fresh, range.0, range.1);
                self.variable(key)
            }),
        }
    }

    /// The greatest the size of `of` can be: below 2 to the 48 for a list, a
    /// slice, or a text, as each element has at least a byte and no address
    /// has more than 48 bits, and `None` for any other type (such as a user
    /// struct with a wide `size` field).
    fn size_most(&self, of: &Expr) -> Option<i128> {
        // The type of what the size is read from is known where it was checked.
        if self
            .checker
            .expr_type(addr(of))
            .is_some_and(|t| self.checker.defs.is_sized(t))
        {
            return Some(MAX_SIZE);
        }
        match of {
            Expr::Name { name, .. } if !self.in_default => {
                let sized = (self.body.names.iter().rev())
                    .find(|(n, _)| n == name)
                    .is_some_and(|(_, t)| self.checker.defs.is_sized(t));
                sized.then_some(MAX_SIZE)
            }
            // The bytes of a text are the text.
            Expr::Field { of, name, .. } if name == "bytes" && self.is_text(of) => {
                self.size_most(of)
            }
            _ => None,
        }
    }

    fn is_text(&self, e: &Expr) -> bool {
        if self.in_default {
            return false;
        }
        let Expr::Name { name, .. } = e else {
            return false;
        };
        (self.body.names.iter().rev())
            .find(|(n, _)| n == name)
            .is_some_and(|(_, t)| matches!(t, Ty::Text))
    }

    /// A field read from a name, written out with the place of the name, and
    /// for a `mut` its version.
    fn path(&self, e: &Expr) -> Option<String> {
        if let Some(places) = &self.facts.places {
            return match e {
                Expr::Name { name, pos } => places.get(name).cloned().or_else(|| {
                    if self
                        .facts
                        .subst_bound
                        .as_ref()
                        .is_some_and(|bound| bound.contains(name))
                    {
                        return None;
                    }
                    let f = self.checker.defs.top_value_at(*pos, name)?;
                    Some(format!("^{f}"))
                }),
                Expr::Call(call)
                    if call.qualifier.is_none()
                        && call.args.is_empty()
                        && crate::parser::value_name(&call.callee).is_some() =>
                {
                    let f = self.checker.defs.function(call.name_pos, &call.callee)?;
                    Some(format!("^{f}"))
                }
                Expr::Call(call) => places.get(&old_of(self.checker.defs, call)?).cloned(),
                Expr::Field { of, name, .. } => Some(format!("{}.{name}", self.path(of)?)),
                Expr::Index { of, index, .. } => {
                    let base = self.path(of)?;
                    let at = match &**index {
                        Expr::Number {
                            magnitude,
                            negative: false,
                            ..
                        } => magnitude.to_string(),
                        Expr::Name { .. } => self.path(index)?,
                        _ => return None,
                    };
                    (!base.contains('@') && !at.contains('@')).then(|| format!("{base}[{at}]"))
                }
                _ => None,
            };
        }
        if self.facts.subst.is_some() || self.in_default {
            return None;
        }
        match e {
            Expr::Name { name, pos } => {
                if let Some(at) = self.body.names.iter().rposition(|(n, _)| n == name) {
                    Some(root(self.body, self.facts, at))
                } else {
                    self.checker
                        .defs
                        .top_value_at(*pos, name)
                        .map(|f| format!("^{f}"))
                }
            }
            // A value at the top level is one value wherever it is read.
            Expr::Call(call)
                if call.qualifier.is_none()
                    && call.args.is_empty()
                    && crate::parser::value_name(&call.callee).is_some() =>
            {
                let f = self.checker.defs.function(call.name_pos, &call.callee)?;
                Some(format!("^{f}"))
            }
            // What a parameter marked `mut` was given is its first version.
            Expr::Call(call) => {
                let name = super::mut_parameters::old_name(self.checker.defs, call)?;
                let at = self.body.names.iter().rposition(|(n, _)| n == name)?;
                Some(match self.body.vars.contains(&self.body.names[at].0) {
                    true => format!("{at}@0"),
                    false => at.to_string(),
                })
            }
            // The bytes of a text are the text, so what is known of the size of
            // one is known of the size of the other.
            Expr::Field { of, name, .. } if name == "bytes" && self.is_text(of) => self.path(of),
            Expr::Field { of, name, .. } => Some(format!("{}.{name}", self.path(of)?)),
            // An element of a list that is never assigned, at a number or at
            // a name that is not a `mut`.
            Expr::Index { of, index, .. } => {
                let base = self.path(of)?;
                let at = match &**index {
                    Expr::Number {
                        magnitude,
                        negative: false,
                        ..
                    } => magnitude.to_string(),
                    Expr::Name { .. } => self.path(index)?,
                    _ => return None,
                };
                (!base.contains('@') && !at.contains('@')).then(|| format!("{base}[{at}]"))
            }
            _ => None,
        }
    }
}

/// The key `old(c)` is held by among the sums and the paths of a contract
/// read at a call, when `call` is `old(c)`.
fn old_of(defs: &super::Defs, call: &Call) -> Option<String> {
    super::mut_parameters::old_name(defs, call).map(|name| format!("old({name})"))
}

/// How the name at `at` starts the path of a field: its place, and for a
/// `mut` the version of what it holds.
fn root(body: &Body, facts: &Facts, at: usize) -> String {
    if body.vars.contains(&body.names[at].0) {
        format!("{at}@{}", facts.versions.get(&at).copied().unwrap_or(0))
    } else {
        at.to_string()
    }
}

/// `lin >= 0`.
fn at_least_zero(lin: Lin) -> Formula {
    Formula::Ge(lin)
}

/// `id == 1` when `holds`, or `id == 0` when `!holds`, for a `0..=1` bool variable.
fn bool_atom(id: usize, holds: bool) -> Formula {
    let lin = if holds {
        Lin {
            terms: BTreeMap::from([(id, 1)]),
            constant: -1,
        }
    } else {
        Lin {
            terms: BTreeMap::from([(id, -1)]),
            constant: 0,
        }
    };
    Formula::Ge(lin)
}

impl<'a> Checker<'a> {
    fn builder<'b>(
        &'b self,
        body: &'b Body<'a>,
        facts: &'b mut Facts,
        goal: bool,
    ) -> Builder<'b, 'a> {
        Builder {
            checker: self,
            body,
            facts,
            goal,
            overflow: false,
            in_default: false,
        }
    }

    /// Whether the numbers a body binds to names have been decided, so that
    /// every whole number has the type it will keep.
    fn decided(body: &Body) -> bool {
        !matches!(body.numbers, super::Numbers::Finding(_))
    }

    /// What `cond` says when it is `holds`, if it is something arith knows:
    /// a comparison of whole numbers, joined with `and`, `or`, and `not`.
    pub(super) fn said(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        cond: &Expr,
        holds: bool,
    ) -> Option<Formula> {
        self.said_in(body, facts, cond, holds, false)
    }

    /// Exact logical translation of `cond == holds`: returns `Some(f)` only
    /// when `f` is equivalent to `cond == holds` (never dropping an unknown
    /// conjunct), and also models `bool` bindings, `bool` fields, `bool`
    /// equality, and `if` expressions over `bool`.
    fn said_exact(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        cond: &Expr,
        holds: bool,
    ) -> Option<Formula> {
        self.said_in(body, facts, cond, holds, true)
    }

    fn said_in(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        cond: &Expr,
        holds: bool,
        exact: bool,
    ) -> Option<Formula> {
        let both = |a: Option<Formula>, b: Option<Formula>| match (a, b) {
            (Some(a), Some(b)) => Some(Formula::And(vec![a, b])),
            _ if exact => None,
            (a, b) => a.or(b),
        };
        let either = |a: Option<Formula>, b: Option<Formula>| match (a, b) {
            (Some(a), Some(b)) => Some(Formula::Or(vec![a, b])),
            _ => None,
        };
        match cond {
            Expr::Name { name, .. }
            | Expr::Case {
                name,
                payload: None,
                ..
            } if matches!(name.split('@').next(), Some("true" | "false")) => {
                let truth = (name.split('@').next() == Some("true")) == holds;
                Some(if truth {
                    Formula::And(Vec::new())
                } else {
                    Formula::Or(Vec::new())
                })
            }
            Expr::Name { name, .. } if facts.subst.is_some() => {
                let (t, f) = facts.bool_subst.as_ref()?.get(name)?;
                Some(if holds { t.clone() } else { f.clone() })
            }
            Expr::Name { name, .. } => {
                let at = body.names.iter().rposition(|(n, _)| n == name)?;
                if body.names[at].1 != self.defs.bool_ty() || body.vars.contains(name) {
                    return None;
                }
                if let Some((_, t, f)) = facts.bool_defs.iter().rfind(|(k, ..)| *k == at) {
                    return Some(if holds { t.clone() } else { f.clone() });
                }
                if !exact {
                    if let Some((_, t, f)) = facts.bool_facts.iter().rfind(|(k, ..)| *k == at) {
                        return if holds { t.clone() } else { f.clone() };
                    }
                    if body.contract {
                        let id = facts.id(Key::Name(at, 0, 1));
                        return Some(bool_atom(id, holds));
                    }
                    return None;
                }
                let id = facts.id(Key::Name(at, 0, 1));
                Some(bool_atom(id, holds))
            }
            Expr::Field { .. }
                if exact
                    && facts.subst.is_none()
                    && self.expr_type(addr(cond)) == Some(&self.defs.bool_ty()) =>
            {
                let path = self.builder(body, facts, false).path(cond)?;
                let id = facts.id(Key::Field(path, 0, 1));
                Some(bool_atom(id, holds))
            }
            Expr::Match(m) => {
                let side = |arm: usize| match m.arms[arm].body.as_slice() {
                    [Stmt::Expr(e)] => Some(e),
                    _ => None,
                };
                match m.form {
                    Form::Not => self.said_in(body, facts, &m.of, !holds, exact),
                    Form::And => {
                        let (a, b) = (
                            self.said_in(body, facts, &m.of, holds, exact),
                            side(0).and_then(|e| self.said_in(body, facts, e, holds, exact)),
                        );
                        if holds { both(a, b) } else { either(a, b) }
                    }
                    Form::Or => {
                        let (a, b) = (
                            self.said_in(body, facts, &m.of, holds, exact),
                            side(1).and_then(|e| self.said_in(body, facts, e, holds, exact)),
                        );
                        if holds { either(a, b) } else { both(a, b) }
                    }
                    Form::Match => self.said_order(body, facts, m, holds),
                    Form::If { otherwise: true } if exact => {
                        let (t, f) = (side(0)?, side(1)?);
                        let ct = self.said_in(body, facts, &m.of, true, true)?;
                        let cf = self.said_in(body, facts, &m.of, false, true)?;
                        let th = self.said_in(body, facts, t, holds, true)?;
                        let fh = self.said_in(body, facts, f, holds, true)?;
                        Some(Formula::Or(vec![
                            Formula::And(vec![ct, th]),
                            Formula::And(vec![cf, fh]),
                        ]))
                    }
                    Form::If { .. } | Form::Try | Form::Fallback | Form::Is => None,
                }
            }
            Expr::Call(call)
                if call
                    .qualifier
                    .as_ref()
                    .is_some_and(|(q, _)| q.split('@').next() == Some("Eq"))
                    && call.callee == "eq"
                    && call.args.len() == 2 =>
            {
                let (a, b) = (&call.args[0].value, &call.args[1].value);
                if let Some((l, r)) = self.operands(body, facts, a, b) {
                    let (up, down) = (
                        self.sum(body, facts, &l, &r, 0)?,
                        self.sum(body, facts, &r, &l, 0)?,
                    );
                    return if holds {
                        Some(Formula::And(vec![up, down]))
                    } else {
                        let (up, down) = (
                            self.sum(body, facts, &l, &r, -1)?,
                            self.sum(body, facts, &r, &l, -1)?,
                        );
                        Some(Formula::Or(vec![up, down]))
                    };
                }
                if let (Some(lt), Some(lf), Some(rt), Some(rf)) = (
                    self.said_in(body, facts, a, true, true),
                    self.said_in(body, facts, a, false, true),
                    self.said_in(body, facts, b, true, true),
                    self.said_in(body, facts, b, false, true),
                ) {
                    return Some(if holds {
                        Formula::Or(vec![Formula::And(vec![lt, rt]), Formula::And(vec![lf, rf])])
                    } else {
                        Formula::Or(vec![Formula::And(vec![lt, rf]), Formula::And(vec![lf, rt])])
                    });
                }
                None
            }
            Expr::Call(call) if super::lists_and_text::is_boundary(self.defs, call) => {
                self.said_boundary(body, facts, call, holds)
            }
            Expr::Call(call)
                if facts.subst.is_none() && facts.bool_calls.contains_key(&addr(call)) =>
            {
                let id = facts.bool_calls[&addr(call)];
                Some(bool_atom(id, holds))
            }
            Expr::Call(call) => match self.trait_function_of(facts, call) {
                Some((k, fi)) => self.said_trait(body, facts, call, (k, fi), holds, exact),
                None => self.said_predicate(body, facts, call, holds, exact),
            },
            _ => None,
        }
    }

    /// What `boundary(s, i)` says: that the place `i` falls between two
    /// characters of the text `s`, a fact `arith` does not look inside.
    fn said_boundary(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        call: &Call,
        holds: bool,
    ) -> Option<Formula> {
        let [text, at] = call.args.as_slice() else {
            return None;
        };
        let sum = {
            let mut builder = self.builder(body, facts, false);
            builder.lin(&at.value).filter(|_| !builder.overflow)?
        };
        self.boundary_of(body, facts, &text.value, sum, holds)
    }

    /// That the place `sum` falls between two characters of the text `text`,
    /// or, where not `holds`, that it does not.
    pub(super) fn boundary_of(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        text: &Expr,
        sum: Lin,
        holds: bool,
    ) -> Option<Formula> {
        let (path, size) = match (&facts.paths, text) {
            (Some(paths), Expr::Name { name, .. }) => {
                let path = paths.get(name).cloned();
                let size =
                    (facts.subst.as_ref()).and_then(|s| s.get(&format!("{name}.size")).cloned());
                (path, size)
            }
            (Some(_), _) => return None,
            (None, _) if facts.subst.is_some() => return None,
            (None, text) => {
                let mut builder = self.builder(body, facts, false);
                let path = builder.path(text);
                let size = builder.list_size(text).filter(|_| !builder.overflow);
                (path, size)
            }
        };
        // A text that no path names, as one written out, is a text of its
        // own, which only its two ends are known of.
        facts.fresh += 1;
        let path = path.unwrap_or_else(|| {
            let path = format!("#{}", facts.fresh);
            if let Expr::Text { text, .. } = text {
                facts.literals.push((path.clone(), text.clone()));
            }
            path
        });
        facts.fresh += 1;
        let at = facts.id(Key::Fresh(facts.fresh, i128::MIN / 4, i128::MAX / 4));
        facts.fresh += 1;
        let truth = facts.id(Key::Fresh(facts.fresh, 0, 1));
        let place = equal_sums(&variable(at), &sum)?;
        facts.bounds.push(Bound {
            text: path,
            at,
            holds: truth,
            sum,
            size,
        });
        let said = match holds {
            // `truth - 1 >= 0`.
            true => Lin {
                terms: BTreeMap::from([(truth, 1)]),
                constant: -1,
            },
            // `-truth >= 0`.
            false => Lin {
                terms: BTreeMap::from([(truth, -1)]),
                constant: 0,
            },
        };
        Some(Formula::And(vec![place, Formula::Ge(said)]))
    }

    /// The function of a trait that a call is of, when it names the trait, or
    /// is written inside a trait's requirement and names a function of it.
    fn trait_function_of(&self, facts: &Facts, call: &Call) -> Option<(usize, usize)> {
        let defs = self.defs;
        let k = match &call.qualifier {
            Some((q, at)) => defs.trait_at(*at, q)?,
            None => facts.sibling?,
        };
        let fi = super::traits::trait_function(&defs.file.traits[k], &call.callee)?;
        Some((k, fi))
    }

    /// What a call of a function of a trait that returns `bool` says: what the
    /// body of the implementation its types choose says, with the arguments
    /// put in, when the types are known, and a fact of its own when they are
    /// not, which holds where a `requires` of the same call stands.
    fn said_trait(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        call: &Call,
        (k, fi): (usize, usize),
        holds: bool,
        exact: bool,
    ) -> Option<Formula> {
        let defs = self.defs;
        if facts.depth >= 16 {
            return None;
        }
        let sig = &defs.trait_sigs[k][fi];
        if sig.gives != defs.bool_ty() {
            return None;
        }
        let places = params_of(&sig.params, sig.by_position(), &call.args)?;
        // The text, the type, the sum, and container size/place/path of each argument.
        let mut texts = Vec::new();
        let mut sol: Vec<Option<Ty>> = vec![None; sig.scope.names.len()];
        let mut sums: Vec<(usize, Lin)> = Vec::new();
        let mut sizes: Vec<(usize, Lin)> = Vec::new();
        let mut arg_places: Vec<(usize, String)> = Vec::new();
        let mut arg_paths: Vec<(usize, String)> = Vec::new();
        for (arg, place) in call.args.iter().zip(&places) {
            let (text, ty) = match (&arg.value, &facts.args) {
                (Expr::Name { name, .. }, Some(args)) => args.get(name).cloned()?,
                (_, Some(_)) => return None,
                (Expr::Name { name, .. }, None) => {
                    let (_, ty) = body.names.iter().rev().find(|(n, _)| n == name)?;
                    (name.clone(), ty.clone())
                }
                (e, None) => (written_expr(e), self.expr_type(addr(e))?.clone()),
            };
            super::unify(&sig.params[*place].1, &ty, &mut sol);
            if matches!(ty, Ty::Int(_)) {
                let sum = match &arg.value {
                    Expr::Name { name, .. } if facts.args.is_some() => {
                        facts.subst.as_ref().and_then(|s| s.get(name).cloned())
                    }
                    e => {
                        let mut builder = self.builder(body, facts, false);
                        builder.lin(e).filter(|_| !builder.overflow)
                    }
                };
                if let Some(sum) = sum {
                    sums.push((*place, sum));
                }
            } else if self.defs.is_sized(&ty) {
                let size = match &arg.value {
                    Expr::Name { name, .. } if facts.args.is_some() => facts
                        .subst
                        .as_ref()
                        .and_then(|s| s.get(&format!("{name}.size")).cloned()),
                    e => {
                        let mut builder = self.builder(body, facts, false);
                        builder.list_size(e).filter(|_| !builder.overflow)
                    }
                };
                if let Some(size) = size {
                    sizes.push((*place, size));
                }
                if matches!(ty, Ty::Text) {
                    let path = match &arg.value {
                        Expr::Name { name, .. } if facts.args.is_some() => {
                            facts.paths.as_ref().and_then(|p| p.get(name).cloned())
                        }
                        e => {
                            let builder = self.builder(body, facts, false);
                            builder.path(e)
                        }
                    };
                    if let Some(path) = path {
                        arg_paths.push((*place, path));
                    }
                }
            } else if matches!(ty, Ty::Struct(..)) {
                let path = match &arg.value {
                    Expr::Name { name, .. } if facts.args.is_some() => {
                        facts.places.as_ref().and_then(|p| p.get(name).cloned())
                    }
                    e => {
                        let builder = self.builder(body, facts, false);
                        builder.path(e)
                    }
                };
                if let Some(path) = path {
                    arg_places.push((*place, path));
                }
            }
            texts.push(text);
        }
        for (i, j) in defs.defaulted(k) {
            if sol[i].is_none() {
                sol[i] = sol[j].clone();
            }
        }
        let name = format!(
            "{}.{}({})",
            defs.file.traits[k].name,
            call.callee,
            texts.join(", ")
        );
        let known = |t: &Option<Ty>| t.as_ref().is_some_and(|t| !t.unknown());
        let outs = &defs.outs[k];
        let given: Vec<&Option<Ty>> = (sol.iter().zip(outs))
            .filter(|(_, o)| !**o)
            .map(|(t, _)| t)
            .collect();
        if !given.iter().all(|t| known(t)) {
            return None;
        }
        let types: Vec<Ty> = sol
            .iter()
            .map(|t| t.clone().unwrap_or(Ty::Unknown))
            .collect();
        // Whether any type is one that stands for others.
        let open = given.iter().any(|t| t.as_ref().is_some_and(holds_param));
        let found = defs.find(k, &types, body.scope, &mut Vec::new());
        let i = match found {
            super::traits::Found::Yes(_, super::traits::By::Impl(i, _)) => {
                // When open, only expand the impl's predicate if no other impl
                // can specialize it at a concrete instantiation.
                let specialized = open && {
                    let mut stack = Vec::new();
                    defs.impls_of[k]
                        .iter()
                        .any(|&other| other != i && defs.more_specific(other, i, &mut stack))
                };
                if specialized {
                    let mut builder = self.builder(body, facts, true);
                    let mut lin = builder.variable(Key::Atom(name));
                    return Some(if holds {
                        lin.constant = -1;
                        at_least_zero(lin)
                    } else {
                        at_least_zero(lin.negated()?)
                    });
                }
                i
            }
            _ if open => {
                let mut builder = self.builder(body, facts, true);
                let mut lin = builder.variable(Key::Atom(name));
                return Some(if holds {
                    lin.constant = -1;
                    at_least_zero(lin)
                } else {
                    at_least_zero(lin.negated()?)
                });
            }
            _ => return None,
        };
        let info = defs.impls[i].as_ref()?;
        let place = info.fns[fi]?;
        let def = &defs.file.impls[i].functions[place];
        // For a whole number, `valid` of an operator is that the answer fits.
        if let Some(op) = defs.operators.iter().position(|o| *o == k)
            && super::of_prelude(def.pos)
            && let [Ty::Int(t), ..] = types.as_slice()
            && let Some(ends) = t.ends()
        {
            let at = |p: usize| sums.iter().find(|(q, _)| *q == p).map(|(_, l)| l.clone());
            let (a, b) = (at(0)?, at(1)?);
            if op >= 3 {
                let fits = Self::division_fits(op == 3, *t, ends.0, (a, b))?;
                return if holds { Some(fits) } else { fits.not() };
            }
            let mut builder = self.builder(body, facts, false);
            let answer = match op {
                0 => builder.combine(&a, 1, &b),
                1 => builder.combine(&a, -1, &b),
                _ if a.terms.is_empty() => builder.scaled(a.constant, &b),
                _ if b.terms.is_empty() => builder.scaled(b.constant, &a),
                _ => return None,
            };
            if builder.overflow {
                return None;
            }
            let (mut above, mut below) = (builder.scaled(-1, &answer), answer);
            above.constant = above.constant.checked_add(ends.1)?;
            below.constant = below.constant.checked_sub(ends.0)?;
            let fits = Formula::And(vec![at_least_zero(below), at_least_zero(above)]);
            return if holds { Some(fits) } else { fits.not() };
        }
        let [Stmt::Expr(inner)] = def.body.as_slice() else {
            return None;
        };
        if !def.effects.is_empty() || !def.generics.is_empty() || def.result.is_none() {
            return None;
        }
        let mut named: HashMap<String, Lin> = (sums.into_iter())
            .filter_map(|(place, sum)| Some((def.params.get(place)?.name.clone(), sum)))
            .collect();
        for (place, size) in sizes {
            if let Some(p) = def.params.get(place) {
                named.insert(format!("{}.size", p.name), size);
            }
        }
        let named_places: HashMap<String, String> = (arg_places.into_iter())
            .filter_map(|(place, path)| Some((def.params.get(place)?.name.clone(), path)))
            .collect();
        let named_paths: HashMap<String, String> = (arg_paths.into_iter())
            .filter_map(|(place, path)| Some((def.params.get(place)?.name.clone(), path)))
            .collect();
        let bound: HashSet<String> = def.params.iter().map(|p| p.name.clone()).collect();
        let outer = (
            facts.subst.replace(named),
            facts.subst_bound.replace(bound),
            facts.args.replace(HashMap::new()),
        );
        let sibling = facts.sibling.take();
        let texts = facts.paths.replace(named_paths);
        let places = facts.places.replace(named_places);
        facts.depth += 1;
        let said = self.said_in(body, facts, inner, holds, exact);
        facts.depth -= 1;
        facts.places = places;
        facts.paths = texts;
        facts.sibling = sibling;
        facts.subst = outer.0;
        facts.subst_bound = outer.1;
        facts.args = outer.2;
        said
    }

    /// What a call of a predicate says: what the one expression of its body
    /// says, with the sums of the arguments put for its parameters. A
    /// function is a predicate when it returns `bool`, carries no effect, and
    /// is that expression alone.
    fn said_predicate(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        call: &Call,
        holds: bool,
        exact: bool,
    ) -> Option<Formula> {
        // A predicate that calls itself, or others in a circle, is not read.
        if facts.depth >= 16 || call.qualifier.is_some() {
            return None;
        }
        let f = self.defs.function(call.name_pos, &call.callee)?;
        let (def, sig) = (&self.defs.file.functions[f], &self.defs.signatures[f]);
        let [Stmt::Expr(inner)] = def.body.as_slice() else {
            return None;
        };
        let bool_ty = self.defs.bool_ty();
        if !def.effects.is_empty()
            || !def.generics.is_empty()
            || sig.gives != bool_ty
            || !sig.effects.is_empty()
        {
            return None;
        }
        let places = params_of(&sig.params, sig.by_position(), &call.args)?;
        let mut sums = HashMap::new();
        for (arg, place) in call.args.iter().zip(places) {
            let (name, ty) = &sig.params[place];
            if !matches!(ty, Ty::Int(_)) {
                continue;
            }
            let mut builder = self.builder(body, facts, false);
            if let Some(sum) = builder.lin(&arg.value).filter(|_| !builder.overflow) {
                sums.insert(name.clone(), sum);
            }
        }
        let bound: HashSet<String> = def.params.iter().map(|p| p.name.clone()).collect();
        let outer = facts.subst.replace(sums);
        let outer_bound = facts.subst_bound.replace(bound);
        let texts = facts.paths.replace(HashMap::new());
        let places = facts.places.replace(HashMap::new());
        facts.depth += 1;
        let said = self.said_in(body, facts, inner, holds, exact);
        facts.depth -= 1;
        facts.subst = outer;
        facts.subst_bound = outer_bound;
        facts.paths = texts;
        facts.places = places;
        said
    }

    /// The sums of two whole numbers that are compared.
    fn operands(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        a: &Expr,
        b: &Expr,
    ) -> Option<(Lin, Lin)> {
        // The body of a predicate is read where it is called, so what is
        // known of its types is what its parameters are.
        let reading = facts.subst.is_some();
        let int = |e: &Expr| match self.expr_type(addr(e)) {
            Some(t) => matches!(t, Ty::Int(_)),
            None => reading,
        };
        if !int(a) || !int(b) {
            return None;
        }
        let mut builder = self.builder(body, facts, false);
        let (l, r) = (builder.lin(a)?, builder.lin(b)?);
        (!builder.overflow).then_some((l, r))
    }

    /// `a - b + extra >= 0`.
    fn sum(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        a: &Lin,
        b: &Lin,
        extra: i128,
    ) -> Option<Formula> {
        let mut builder = self.builder(body, facts, false);
        let mut lin = builder.combine(a, -1, b);
        lin.constant = lin.constant.checked_add(extra)?;
        (!builder.overflow).then(|| at_least_zero(lin))
    }

    /// A comparison `a < b`, as the `match` on how `a` and `b` stand that it
    /// is written as: what it says is the cases whose block gives `holds`.
    fn said_order(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        m: &crate::parser::Match,
        holds: bool,
    ) -> Option<Formula> {
        let Expr::Call(call) = &m.of else {
            return None;
        };
        if !(call
            .qualifier
            .as_ref()
            .is_some_and(|(q, _)| q.split('@').next() == Some("Ord"))
            && call.callee == "compare"
            && call.args.len() == 2)
        {
            return None;
        }
        let (l, r) = self.operands(body, facts, &call.args[0].value, &call.args[1].value)?;
        // The cases whose block gives `holds`.
        let (mut less, mut equal, mut greater) = (false, false, false);
        for arm in &m.arms {
            let Pattern::Case { name, .. } = &arm.pattern else {
                return None;
            };
            let [Stmt::Expr(Expr::Name { name: gives, .. } | Expr::Case { name: gives, .. })] =
                arm.body.as_slice()
            else {
                return None;
            };
            if (gives.split('@').next() == Some("true")) == holds {
                match name.as_str() {
                    "less" => less = true,
                    "equal" => equal = true,
                    "greater" => greater = true,
                    _ => return None,
                }
            }
        }
        let (r_l, l_r) = (
            self.sum(body, facts, &r, &l, 0)?,
            self.sum(body, facts, &l, &r, 0)?,
        );
        Some(match (less, equal, greater) {
            (false, false, false) => Formula::Or(Vec::new()),
            (true, true, true) => Formula::And(Vec::new()),
            // `l < r` is `r - l - 1 >= 0`, and `l <= r` is `r - l >= 0`.
            (true, false, false) => self.sum(body, facts, &r, &l, -1)?,
            (true, true, false) => r_l,
            (false, false, true) => self.sum(body, facts, &l, &r, -1)?,
            (false, true, true) => l_r,
            (false, true, false) => Formula::And(vec![r_l, l_r]),
            (true, false, true) => Formula::Or(vec![
                self.sum(body, facts, &r, &l, -1)?,
                self.sum(body, facts, &l, &r, -1)?,
            ]),
        })
    }

    /// The path-sensitive effective range of `expr`, falling back to `fallback`.
    pub(super) fn effective_range(&self, body: &Body<'a>, expr: &Expr, fallback: Int) -> Int {
        if body.facts.narrowed.is_empty() {
            return fallback;
        }
        match expr {
            Expr::Name { name, .. } => {
                if let Some(at) = body.names.iter().rposition(|(n, _)| n == name)
                    && let Some(narrow) = body.facts.narrowed_range(at)
                    && fallback.holds(narrow)
                {
                    return narrow;
                }
                fallback
            }
            Expr::Arith {
                op, left, right, ..
            } => {
                if let (Some(a), Some(b)) = (
                    self.expr_type(addr(left.as_ref()))
                        .and_then(|t| match t.strip_unit() {
                            Ty::Int(i) => Some(*i),
                            _ => None,
                        }),
                    self.expr_type(addr(right.as_ref()))
                        .and_then(|t| match t.strip_unit() {
                            Ty::Int(i) => Some(*i),
                            _ => None,
                        }),
                ) {
                    let eff_a = self.effective_range(body, left, a);
                    let eff_b = self.effective_range(body, right, b);
                    if let Some(narrow) = super::numbers_and_operators::exact(*op, eff_a, eff_b)
                        && fallback.holds(narrow)
                    {
                        return narrow;
                    }
                }
                fallback
            }
            _ => fallback,
        }
    }

    /// Computes the path-sensitive effective range of `expr` even before
    /// `self.types` has an entry for `expr` itself (e.g. inside `would_fit`).
    fn effective_range_of(&self, body: &Body<'a>, expr: &Expr) -> Option<Int> {
        if body.facts.narrowed.is_empty() {
            return None;
        }
        match expr {
            Expr::Arith {
                op, left, right, ..
            } => {
                let a = match self.expr_type(addr(left.as_ref()))?.strip_unit() {
                    Ty::Int(i) => *i,
                    _ => return None,
                };
                let b = match self.expr_type(addr(right.as_ref()))?.strip_unit() {
                    Ty::Int(i) => *i,
                    _ => return None,
                };
                let eff_a = self.effective_range(body, left, a);
                let eff_b = self.effective_range(body, right, b);
                super::numbers_and_operators::exact(*op, eff_a, eff_b)
            }
            _ => {
                let fallback = match self.expr_type(addr(expr))?.strip_unit() {
                    Ty::Int(i) => *i,
                    _ => return None,
                };
                Some(self.effective_range(body, expr, fallback))
            }
        }
    }

    /// Notes that `cond` is so, or not so, in the block that follows.
    pub(super) fn assume(&mut self, body: &mut Body<'a>, cond: &Expr, holds: bool) {
        if !Self::decided(body) {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        if let Some(said) = self.said(body, &mut facts, cond, holds) {
            facts.narrow_from_formula(body, &said);
            facts.known.push(said);
        }
        body.facts = facts;
    }

    /// Notes what the name defined last was given, when it is a whole number
    /// and not a `mut`.
    pub(super) fn assume_binding(&mut self, body: &mut Body<'a>, value: &Expr) {
        if body
            .names
            .last()
            .is_some_and(|(_, t)| self.defs.is_sized(t))
        {
            if Self::decided(body) {
                self.give_list(body, body.names.len() - 1, value);
            }
            return;
        }
        if let Some((name, Ty::Struct(s, _))) = body.names.last()
            && *s == self.defs.range
            && !body.vars.contains(name)
        {
            if Self::decided(body) {
                self.give_range(body, value);
            }
            return;
        }
        if let Some((name, Ty::Struct(s, _))) = body.names.last().cloned()
            && !body.vars.contains(&name)
            && self.defs.fields[s].iter().any(|t| {
                let mut v = Vec::new();
                t.collect_dyn_vars(&mut v);
                !v.is_empty()
            })
        {
            if Self::decided(body) {
                self.give_struct_dims(body, s, value);
            }
            return;
        }
        if let Some((name, ty @ Ty::Enum(..))) = body.names.last().cloned()
            && !body.vars.contains(&name)
        {
            let at = body.names.len() - 1;
            if Self::decided(body) && !body.contract && !body.skip_proofs {
                if ty == self.defs.bool_ty() {
                    if !self.expr_mutates_var(body, value) {
                        let mut facts = std::mem::take(&mut body.facts);
                        let t = self.said(body, &mut facts, value, true);
                        let f = self.said(body, &mut facts, value, false);
                        if t.is_some() || f.is_some() {
                            facts.bool_facts.push((at, t, f));
                        }
                        body.facts = facts;
                    }
                } else if let Some(f) = self.ok_formula_of(body, value) {
                    body.facts.ok_names.push((at, f));
                }
            }
            if Self::decided(body)
                && let Expr::Call(call) = value
                && let Some(info) = body.facts.enum_calls.get(&addr(call)).cloned()
            {
                body.facts.enum_names.push((at, info));
            }
            return;
        }
        let Some((name, Ty::Int(t))) = body.names.last().cloned() else {
            return;
        };
        if !Self::decided(body) || body.vars.contains(&name) {
            return;
        }
        let at = body.names.len() - 1;
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, false);
        let given = builder.lin(value);
        let overflow = builder.overflow;
        if let (Some(given), false) = (given, overflow) {
            if given.terms.is_empty() {
                facts.constants.push((at, given.constant));
            }
            if t.ends().is_some() {
                let id = facts.id(Key::Name(at, t.min(), t.max()));
                if let Some(same) = self.equal(body, &mut facts, id, &given) {
                    facts.known.push(same);
                }
                if let Some((lo, hi)) = known_bounds(&facts, &given) {
                    if lo > t.min() {
                        facts.known.push(Formula::Ge(Lin {
                            terms: BTreeMap::from([(id, 1)]),
                            constant: -lo,
                        }));
                    }
                    if hi < t.max() {
                        facts.known.push(Formula::Ge(Lin {
                            terms: BTreeMap::from([(id, -1)]),
                            constant: hi,
                        }));
                    }
                }
            }
        } else if !overflow
            && t.ends().is_some()
            && let Expr::Field { of, name, .. } = value
            && name == "size"
            && let Some(hi) = builder.size_most(of)
            && hi < t.max()
        {
            let id = facts.id(Key::Name(at, t.min(), t.max()));
            facts.known.push(Formula::Ge(Lin {
                terms: BTreeMap::from([(id, -1)]),
                constant: hi,
            }));
        }
        body.facts = facts;
        let eff = self.effective_range(body, value, t);
        if eff != t && t.holds(eff) {
            body.facts.narrowed.push((at, Some(eff)));
        }
    }

    /// Notes the ends of the `Range` the name defined last was given, when it
    /// was built from two ends: `r.start` and `r.end` are what they were.
    fn give_range(&mut self, body: &mut Body<'a>, value: &Expr) {
        let Expr::Call(call) = value else {
            return;
        };
        if call.callee != "Range" || call.args.len() != 2 {
            return;
        }
        let at = body.names.len() - 1;
        let mut facts = std::mem::take(&mut body.facts);
        for (end, arg) in ["start", "end"].into_iter().zip(&call.args) {
            let mut builder = self.builder(body, &mut facts, false);
            let given = builder.lin(&arg.value);
            let overflow = builder.overflow;
            let id = facts.id(Key::Field(
                format!("{}.{end}", root(body, &facts, at)),
                0,
                u64::MAX as i128,
            ));
            if let (Some(given), false) = (given, overflow)
                && let Some(same) = self.equal(body, &mut facts, id, &given)
            {
                facts.known.push(same);
            }
        }
        body.facts = facts;
    }

    /// Notes the integer dimension fields of a newly constructed struct with
    /// dependent array fields (e.g. `img = Image(h: a, w: b, pixels: arr)`
    /// records `img.h == a` and `img.w == b`).
    fn give_struct_dims(&mut self, body: &mut Body<'a>, s: usize, value: &Expr) {
        let Expr::Call(call) = value else {
            return;
        };
        let defs = self.defs;
        let def = &defs.file.structs[s];
        let mut needed = Vec::new();
        for ft in &defs.fields[s] {
            ft.collect_dyn_vars(&mut needed);
        }
        let at = body.names.len() - 1;
        let mut facts = std::mem::take(&mut body.facts);
        for dim_name in &needed {
            let Some(fi) = def.fields.iter().position(|f| &f.name == dim_name) else {
                continue;
            };
            let Ty::Int(int) = defs.fields[s][fi] else {
                continue;
            };
            let Some(arg) = call
                .field_args()
                .iter()
                .find(|a| a.name.as_ref().is_some_and(|(n, _)| n == dim_name))
            else {
                continue;
            };
            let mut builder = self.builder(body, &mut facts, false);
            let given = builder.lin(&arg.value);
            let overflow = builder.overflow;
            let id = facts.id(Key::Field(
                format!("{}.{dim_name}", root(body, &facts, at)),
                int.min(),
                int.max(),
            ));
            if let (Some(given), false) = (given, overflow)
                && let Some(same) = self.equal(body, &mut facts, id, &given)
            {
                facts.known.push(same);
            }
        }
        body.facts = facts;
    }

    /// Notes the size of the list the name at `at` was given, when the size
    /// is known: that of a list written out, or of another name's list. A
    /// `mut` is given a version of its own first.
    fn give_list(&mut self, body: &mut Body<'a>, at: usize, value: &Expr) {
        let mut facts = std::mem::take(&mut body.facts);
        let sized = self.defs.is_sized(&body.names[at].1);
        let range = (0, if sized { MAX_SIZE } else { u64::MAX as i128 });
        let mut builder = self.builder(body, &mut facts, false);
        let given = match value {
            Expr::List { .. } | Expr::Text { .. } => builder.list_size(value),
            Expr::Name { .. } => builder.list_size(value),
            // The bytes of a text are as many as the text.
            Expr::Field { of, name, .. } if name == "bytes" && builder.is_text(of) => {
                builder.list_size(value)
            }
            // A frozen list is as long as the list was.
            Expr::Call(call)
                if super::lists_and_text::is_freeze(self.defs, call) && call.args.len() == 1 =>
            {
                builder.list_size(&call.args[0].value)
            }
            // `with_capacity` gives an empty list (`size == 0`).
            Expr::Call(call)
                if call.args.len() == 1
                    && (super::lists_and_text::is_with_capacity(call)
                        || (super::written_name(&call.callee) == "with_capacity"
                            && self
                                .named_calls
                                .get(&addr(call))
                                .copied()
                                .or_else(|| self.defs.function(call.name_pos, &call.callee))
                                .is_some_and(|f| {
                                    super::of_std(self.defs.file.functions[f].pos)
                                }))) =>
            {
                Some(constant(0))
            }
            // A piece is as long as its ends are apart.
            Expr::Slice { of, from, to, .. } => {
                let size = match to {
                    Some(to) => builder.lin(to),
                    None => builder.list_size(of),
                };
                let start = match from {
                    Some(from) => builder.lin(from),
                    None => Some(constant(0)),
                };
                match (size, start) {
                    (Some(size), Some(start)) => Some(builder.combine(&size, -1, &start)),
                    _ => None,
                }
            }
            _ => None,
        };
        let overflow = builder.overflow;
        if body.vars.contains(&body.names[at].0) {
            facts.bump(at);
        }
        let path = root(body, &facts, at);
        // A text keeps the bytes it was written with, to know its boundaries.
        let written = match value {
            Expr::Text { text, .. } => Some(text.clone()),
            Expr::Name { .. } => {
                let from = self.builder(body, &mut facts, false).path(value);
                from.and_then(|from| facts.literal(&from).map(<[u8]>::to_vec))
            }
            _ => None,
        };
        if let (Some(text), Ty::Text) = (written, &body.names[at].1) {
            facts.literals.push((path.clone(), text));
        }
        let id = facts.id(Key::Field(format!("{path}.size"), range.0, range.1));
        if let (Some(given), false) = (given, overflow)
            && let Some(same) = self.equal(body, &mut facts, id, &given)
        {
            facts.known.push(same);
        }
        body.facts = facts;
    }

    /// Notes that the name defined last, the number of a `loop` over the
    /// range, is not below the first end and is below the second.
    pub(super) fn assume_range(&mut self, body: &mut Body<'a>, r: &Range) {
        let Some((_, Ty::Int(t))) = body.names.last().cloned() else {
            return;
        };
        if !Self::decided(body) {
            return;
        }
        let at = body.names.len() - 1;
        let mut facts = std::mem::take(&mut body.facts);
        let id = facts.id(Key::Name(at, t.min(), t.max()));
        let me = Lin {
            terms: BTreeMap::from([(id, 1)]),
            constant: 0,
        };
        let (from, to) = {
            let mut builder = self.builder(body, &mut facts, false);
            let (from, to) = (builder.lin(&r.from), builder.lin(&r.to));
            if builder.overflow {
                (None, None)
            } else {
                (from, to)
            }
        };
        // `i >= from`, and `i < to`, which is `to - i - 1 >= 0`.
        if let Some(from) = from
            && let Some(said) = self.sum(body, &mut facts, &me, &from, 0)
        {
            facts.known.push(said);
        }
        if let Some(to) = to
            && let Some(said) = self.sum(body, &mut facts, &to, &me, -1)
        {
            facts.known.push(said);
        }
        body.facts = facts;
        if let (Some(Ty::Int(from_ty)), Some(Ty::Int(to_ty))) = (
            self.expr_type(addr(&r.from)).cloned(),
            self.expr_type(addr(&r.to)).cloned(),
        ) {
            let eff_from = self.effective_range(body, &r.from, from_ty);
            let eff_to = self.effective_range(body, &r.to, to_ty);
            if eff_to.ends().is_some()
                && let Some(hi) = eff_to.max().checked_sub(1)
            {
                let lo = eff_from.min().max(t.min());
                let hi = hi.min(t.max());
                if lo <= hi
                    && let Some(narrow) = Int::between(lo, hi)
                    && narrow != t
                    && t.holds(narrow)
                {
                    body.facts.narrowed.push((at, Some(narrow)));
                }
            }
        }
    }

    /// Notes that the name defined last, an index of a `for` over a runtime
    /// dimension `dim_name`, satisfies `0 <= i < dim_name`.
    pub(super) fn assume_for_bound(&mut self, body: &mut Body<'a>, dim_name: &str, pos: Pos) {
        let Some((_, Ty::Int(t))) = body.names.last().cloned() else {
            return;
        };
        if !Self::decided(body) {
            return;
        }
        let at = body.names.len() - 1;
        let mut facts = std::mem::take(&mut body.facts);
        let id = facts.id(Key::Name(at, t.min(), t.max()));
        let me = Lin {
            terms: BTreeMap::from([(id, 1)]),
            constant: 0,
        };
        let to = {
            let mut builder = self.builder(body, &mut facts, false);
            let _ = pos;
            let to = builder.dyn_dim_lin(dim_name);
            if builder.overflow { None } else { to }
        };
        let zero = constant(0);
        if let Some(said) = self.sum(body, &mut facts, &me, &zero, 0) {
            facts.known.push(said);
        }
        if let Some(to) = to
            && let Some(said) = self.sum(body, &mut facts, &to, &me, -1)
        {
            facts.known.push(said);
        }
        body.facts = facts;
    }

    /// Whether `arith` proves that two dynamic dimensions `a` and `b` are equal.
    pub(super) fn dyn_dims_equal(&mut self, body: &mut Body<'a>, a: &DynDim, b: &DynDim) -> bool {
        if a == b {
            return true;
        }
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return false;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let lin_of = |builder: &mut Builder<'_, '_>, d: &DynDim| match d {
            DynDim::Const(n) => Some(constant(i128::from(*n))),
            DynDim::Var(name) => builder.dyn_dim_lin(name),
        };
        let la = lin_of(&mut builder, a);
        let lb = lin_of(&mut builder, b);
        let overflow = builder.overflow;
        let (ge, le) = match (la, lb) {
            (Some(la), Some(lb)) if !overflow => (
                self.sum(body, &mut facts, &la, &lb, 0),
                self.sum(body, &mut facts, &lb, &la, 0),
            ),
            _ => (None, None),
        };
        let ok = if let (Some(ge), Some(le)) = (ge, le) {
            let used = background(&facts, [&ge, &le].into_iter());
            proves(&used, &ge) && proves(&used, &le)
        } else {
            false
        };
        body.facts = facts;
        ok
    }

    /// Whether `arith` proves that two dynamic shapes have the same rank and
    /// equal dimensions at every axis.
    pub(super) fn dyn_shapes_equal(
        &mut self,
        body: &mut Body<'a>,
        a: &[DynDim],
        b: &[DynDim],
    ) -> bool {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(da, db)| self.dyn_dims_equal(body, da, db))
    }

    /// Whether `arith` proves that `dim >= 1` (needed by `mean`).
    pub(super) fn dyn_dim_positive(&mut self, body: &mut Body<'a>, dim: &DynDim) -> bool {
        match dim {
            DynDim::Const(n) => *n > 0,
            DynDim::Var(name) => {
                if let Some(Ty::Int(t)) = super::dyn_dim_ty(self.defs, &body.names, name)
                    && t.min() >= 1
                {
                    return true;
                }
                if !Self::decided(body) || body.contract || body.skip_proofs {
                    return false;
                }
                let mut facts = std::mem::take(&mut body.facts);
                let mut builder = self.builder(body, &mut facts, true);
                let ld = builder.dyn_dim_lin(name);
                let overflow = builder.overflow;
                let one = constant(1);
                let goal = match ld {
                    Some(ld) if !overflow => self.sum(body, &mut facts, &ld, &one, 0),
                    _ => None,
                };
                let ok = if let Some(g) = &goal {
                    let used = background(&facts, std::iter::once(g));
                    proves(&used, g)
                } else {
                    false
                };
                body.facts = facts;
                ok
            }
        }
    }

    /// That variable `id` is `given`, or none when a number grew too large.
    fn equal(&self, body: &Body<'a>, facts: &mut Facts, id: usize, given: &Lin) -> Option<Formula> {
        let me = Lin {
            terms: BTreeMap::from([(id, 1)]),
            constant: 0,
        };
        let mut builder = self.builder(body, facts, false);
        let over = builder.combine(&me, -1, given);
        let under = builder.combine(given, -1, &me);
        (!builder.overflow).then(|| Formula::And(vec![at_least_zero(over), at_least_zero(under)]))
    }

    /// Whether `arith` proves that `index` is below the size of the list or
    /// array `of`, and if it does not, the goal it could not prove.
    pub(super) fn in_range(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        bound: ArrayBound<'_>,
        index: &Expr,
        pos: Pos,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        // An array's size is in its type (constant or immutable binding), and a
        // list's is the size of its name.
        let size = match bound {
            ArrayBound::Const(n) => Some(constant(i128::from(n))),
            ArrayBound::Var(name) => builder.dyn_dim_lin(name),
            ArrayBound::List => builder.list_size(of),
        };
        let at = builder.lin(index);
        let overflow = builder.overflow;
        let goal = match (at, size) {
            (Some(at), Some(size)) if !overflow => self.sum(body, &mut facts, &size, &at, -1),
            _ => None,
        };
        let goals: Vec<&Formula> = goal.iter().collect();
        let used = background(&facts, goals.into_iter());
        body.facts = facts;
        if !goal.as_ref().is_some_and(|g| proves(&used, g)) {
            let (i, xs) = (written_expr(index), written_expr(of));
            let size = match bound {
                ArrayBound::Const(n) => n.to_string(),
                ArrayBound::Var(name) => name.to_string(),
                ArrayBound::List => format!("{xs}.size"),
            };
            self.errors.push(
                Error::new(
                    pos,
                    format!("cannot prove that `{i} < {size}`, which indexing `{xs}` needs"),
                )
                .with_fix(format!(
                    "put `{i}` in the range of a `loop` over `0..{size}`, check `{i} < {size}` \
                     with an `if`, or state it in a `requires`"
                )),
            );
        }
    }

    /// Whether `arith` proves that the first end of the range `r` of a `loop`
    /// is not above its second, and if it does not, the goal it could not
    /// prove.
    pub(super) fn range_ordered(&mut self, body: &mut Body<'a>, r: &Range) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let (from, to) = (builder.lin(&r.from), builder.lin(&r.to));
        let overflow = builder.overflow;
        let goal = match (from, to) {
            (Some(from), Some(to)) if !overflow => self.sum(body, &mut facts, &to, &from, 0),
            _ => None,
        };
        let goals: Vec<&Formula> = goal.iter().collect();
        let used = background(&facts, goals.into_iter());
        body.facts = facts;
        if !goal.as_ref().is_some_and(|g| proves(&used, g)) {
            let (a, b) = (written_expr(&r.from), written_expr(&r.to));
            self.errors.push(
                Error::new(
                    r.from.pos(),
                    format!("cannot prove that `{a} <= {b}`, which the range `{a}..{b}` needs"),
                )
                .with_fix(format!(
                    "check `{a} <= {b}` with an `if`, or state it in a `requires`"
                )),
            );
        }
    }

    /// Whether `arith` proves that the part of the slice `of` from `a` up to
    /// `b` lies inside it, that `a <= b` and `b <= of.size`, where an end that
    /// is left out is the start or the size, and if it does not, the goal it
    /// could not prove.
    pub(super) fn in_piece(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        ends: (Option<&Expr>, Option<&Expr>),
        pos: Pos,
        text: bool,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let size = builder.list_size(of);
        let from = match ends.0 {
            Some(from) => builder.lin(from),
            None => Some(constant(0)),
        };
        let to = match ends.1 {
            Some(to) => builder.lin(to),
            None => size.clone(),
        };
        let overflow = builder.overflow;
        let (from_sum, to_sum) = match overflow {
            true => (None, None),
            false => (from.clone(), to.clone()),
        };
        let goal = match (from, to, size) {
            (Some(from), Some(to), Some(size)) if !overflow => {
                let ordered = self.sum(body, &mut facts, &to, &from, 0);
                let inside = self.sum(body, &mut facts, &size, &to, 0);
                ordered
                    .zip(inside)
                    .map(|(ordered, inside)| Formula::And(vec![ordered, inside]))
            }
            _ => None,
        };
        // A piece of a text begins and ends between two characters.
        let mut between = Vec::new();
        if text {
            for (end, sum) in [(ends.0, from_sum), (ends.1, to_sum)] {
                let Some(end) = end else { continue };
                let said = sum.and_then(|sum| self.boundary_of(body, &mut facts, of, sum, true));
                between.push((end, said));
            }
        }
        let goals: Vec<&Formula> = goal.iter().collect();
        let used = background(&facts, goals.into_iter());
        let xs = written_expr(of);
        let unknown = between.iter().find(|(_, said)| {
            !said
                .as_ref()
                .is_some_and(|g| proves(&background(&facts, std::iter::once(g)), g))
        });
        body.facts = facts;
        let ordered = goal.as_ref().is_some_and(|g| proves(&used, g));
        if ordered && let Some((end, _)) = unknown {
            let at = written_expr(end);
            self.errors.push(
                Error::new(
                    pos,
                    format!("cannot prove that `boundary({xs}, {at})`, which a piece of `{xs}` needs"),
                )
                .with_fix(
                    "check that the byte is ASCII, or take the position from a function that promises a boundary",
                ),
            );
        }
        if !ordered {
            let a = ends.0.map_or_else(|| "0".to_string(), written_expr);
            let b = ends.1.map_or_else(|| format!("{xs}.size"), written_expr);
            self.errors.push(
                Error::new(
                    pos,
                    format!(
                        "cannot prove that `{a} <= {b}` and `{b} <= {xs}.size`, which a piece of `{xs}` needs"
                    ),
                )
                .with_fix(format!(
                    "check `{a} <= {b}` and `{b} <= {xs}.size` with an `if`, or state them in a `requires`"
                )),
            );
        }
    }

    /// Whether `arith` proves that the piece `of[a..b]` has fewer elements
    /// than `of`, which is `b - a < of.size`.
    pub(super) fn proves_shorter(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        ends: (Option<&Expr>, Option<&Expr>),
    ) -> bool {
        if !Self::decided(body) || body.contract {
            return false;
        }
        if body.skip_proofs {
            return true;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let size = builder.list_size(of);
        let from = match ends.0 {
            Some(from) => builder.lin(from),
            None => Some(constant(0)),
        };
        let to = match ends.1 {
            Some(to) => builder.lin(to),
            None => size.clone(),
        };
        let start = match (&size, &from) {
            (Some(size), Some(from)) => Some(builder.combine(size, 1, from)),
            _ => None,
        };
        let overflow = builder.overflow;
        let goal = match (start, to) {
            (Some(start), Some(to)) if !overflow => self.sum(body, &mut facts, &start, &to, -1),
            _ => None,
        };
        let used = background(&facts, goal.iter());
        body.facts = facts;
        goal.as_ref().is_some_and(|g| proves(&used, g))
    }

    /// Whether `arith` proves that the divisor of `left / right` or of
    /// `left % right` is not zero, and if it does not, the goal it could not
    /// prove.
    pub(super) fn divisor(&mut self, body: &mut Body<'a>, e: &Expr, op_pos: Pos) {
        let Expr::Arith { op, right, .. } = e else {
            return;
        };
        self.not_zero(body, right, (written_expr(e), *op), op_pos);
    }

    /// As `divisor`, for the divisor `right` of the division or remainder
    /// `whole` of kind `op`, which may be a call of a function that divides.
    pub(super) fn not_zero(
        &mut self,
        body: &mut Body<'a>,
        right: &Expr,
        (whole, op): (String, ArithOp),
        op_pos: Pos,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let value = builder.lin(right).filter(|_| !builder.overflow);
        // Above zero, or below it.
        let goal = value.and_then(|value| {
            let mut up = value.clone();
            up.constant = up.constant.checked_sub(1)?;
            let mut down = value.negated()?;
            down.constant = down.constant.checked_sub(1)?;
            Some(Formula::Or(vec![Formula::Ge(up), Formula::Ge(down)]))
        });
        let used = background(&facts, goal.iter());
        body.facts = facts;
        if goal.as_ref().is_some_and(|g| proves(&used, g)) {
            return;
        }
        let by = written_expr(right);
        self.zero_divisors.push(op_pos);
        let literal = matches!(right, Expr::Number { magnitude: 0, .. });
        if literal {
            self.errors.push(Error::new(
                op_pos,
                format!("`{whole}` divides by zero, which no number is divided by"),
            ));
            return;
        }
        self.errors.push(
            Error::new(
                op_pos,
                format!("cannot prove that `{by} != 0`, so `{whole}` may divide by zero"),
            )
            .with_fix(format!(
                "check `{by} != 0` with an `if`{}",
                if whole.contains('(') {
                    String::new()
                } else {
                    format!(", or use `{}`", named("wrapping", op))
                }
            )),
        );
    }

    /// What `valid` of `Div`, when `quotient`, or of `Rem` says of the whole
    /// numbers `a` and `b` of type `t`, whose least number is `least`: that
    /// `b` is not zero and, where `a / b` or `a % b` asks it, that `a` is not
    /// the least number divided by -1. A quotient asks it for a signed type,
    /// and what is left over for a signed type of 64 bits, as nothing larger
    /// holds the quotient the processor works out with it.
    fn division_fits(quotient: bool, t: Int, least: i128, (a, b): (Lin, Lin)) -> Option<Formula> {
        let mut above = b.clone();
        above.constant = above.constant.checked_sub(1)?;
        let mut below = b.negated()?;
        below.constant = below.constant.checked_sub(1)?;
        let not_zero = Formula::Or(vec![at_least_zero(above), at_least_zero(below)]);
        if !t.signed() || (!quotient && t.bits() < 64) {
            return Some(not_zero);
        }
        let mut more = a;
        more.constant = more.constant.checked_sub(least.checked_add(1)?)?;
        let mut under = b.negated()?;
        under.constant = under.constant.checked_sub(2)?;
        let not_minus_one = Formula::Or(vec![
            at_least_zero(more),
            at_least_zero(b),
            at_least_zero(under),
        ]);
        Some(Formula::And(vec![not_zero, not_minus_one]))
    }

    /// Whether `arith` proves that the quotient `e` fits `t`: that the least
    /// number of `t` is not divided by `-1`, and if it does not, the goal it
    /// could not prove.
    fn quotient_fits(&mut self, body: &mut Body<'a>, e: &Expr, t: Int) {
        let Expr::Arith {
            op,
            left,
            right,
            op_pos,
        } = e
        else {
            return;
        };
        if body.skip_proofs || self.zero_divisors.contains(op_pos) {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let (a, b) = (builder.lin(left), builder.lin(right));
        let goal = match (a, b) {
            (Some(a), Some(b)) if !builder.overflow => (|| {
                // Not the least number, or a divisor that is not `-1`.
                let mut above = a;
                above.constant = above.constant.checked_sub(t.min())?.checked_sub(1)?;
                let up = b.clone();
                let down = {
                    let mut down = b.negated()?;
                    down.constant = down.constant.checked_sub(2)?;
                    down
                };
                Some(Formula::Or(vec![
                    Formula::Ge(above),
                    Formula::Ge(up),
                    Formula::Ge(down),
                ]))
            })(),
            _ => None,
        };
        let used = background(&facts, goal.iter());
        body.facts = facts;
        if goal.as_ref().is_some_and(|g| proves(&used, g)) {
            return;
        }
        let written = written_expr(e);
        let text = match op {
            ArithOp::Rem => format!(
                "cannot prove that `{written}` does not take the least number of `{}` by `-1`, which a processor cannot do",
                self.defs.spelling(t)
            ),
            _ => format!(
                "cannot prove that `{written} <= {}`, so `{written}` may not fit `{}`",
                t.max(),
                self.defs.spelling(t)
            ),
        };
        self.errors.push(Error::new(*op_pos, text).with_fix(format!(
            "check the operands first, or use `{}`",
            named("wrapping", *op)
        )));
    }

    /// Whether `arith` proves that the result of the operation `e` fits `t`,
    /// and if it does not, the goal it could not prove.
    pub(super) fn would_fit(&mut self, body: &mut Body<'a>, e: &Expr, t: Int) -> bool {
        if !Self::decided(body) || body.contract {
            return true;
        }
        let Expr::Arith { op, .. } = e else {
            return true;
        };
        if matches!(op, ArithOp::Div | ArithOp::Rem) {
            return true;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let value = builder.lin(e).filter(|_| !builder.overflow);
        let (above, below) = match (op, t.signed()) {
            (ArithOp::Sub, false) => (false, true),
            (_, false) => (true, false),
            (_, true) => (true, true),
        };
        let mut goals = Vec::new();
        match &value {
            Some(value) => {
                if above && let Some(mut up) = value.negated() {
                    up.constant = up.constant.saturating_add(t.max());
                    goals.push(Formula::Ge(up));
                }
                if below {
                    let mut down = value.clone();
                    down.constant = down.constant.saturating_sub(t.min());
                    goals.push(Formula::Ge(down));
                }
            }
            None => goals.push(Formula::Or(Vec::new())),
        }
        let used = background(&facts, goals.iter());
        body.facts = facts;
        goals.iter().all(|g| proves(&used, g))
            || self.effective_range_of(body, e).is_some_and(|r| t.holds(r))
    }

    pub(super) fn fits(&mut self, body: &mut Body<'a>, e: &Expr, t: Int) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let Expr::Arith { op, op_pos, .. } = e else {
            return;
        };
        if matches!(op, ArithOp::Div | ArithOp::Rem) {
            return self.quotient_fits(body, e, t);
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let value = builder.lin(e).filter(|_| !builder.overflow);
        // Which side of the range the operation can leave: a sum or a product
        // of numbers that are not negative can only go above it, and a
        // difference of them only below.
        let (above, below) = match (op, t.signed()) {
            (ArithOp::Sub, false) => (false, true),
            (_, false) => (true, false),
            (_, true) => (true, true),
        };
        let mut goals = Vec::new();
        if let Some(value) = &value {
            if above {
                let mut up = value.negated();
                if let Some(up) = &mut up {
                    up.constant = up.constant.saturating_add(t.max());
                    goals.push((format!("<= {}", t.max_text()), Formula::Ge(up.clone())));
                }
            }
            if below {
                let mut down = value.clone();
                down.constant = down.constant.saturating_sub(t.min());
                goals.push((format!(">= {}", t.min()), Formula::Ge(down)));
            }
        } else {
            goals.push((format!("<= {}", t.max_text()), Formula::Or(Vec::new())));
        }
        let used = background(&facts, goals.iter().map(|(_, g)| g));
        body.facts = facts;
        for (text, goal) in goals {
            if !proves(&used, &goal) {
                if self.effective_range_of(body, e).is_some_and(|r| t.holds(r)) {
                    return;
                }
                let written = written_expr(e);
                self.errors.push(
                    Error::new(
                        *op_pos,
                        format!(
                            "cannot prove that `{written} {text}`, so `{written}` may not fit `{}`",
                            self.defs.spelling(t)
                        ),
                    )
                    .with_fix(if Int::ALL.contains(&t) {
                        format!(
                            "check the operands first, or use `{}` or `{}`",
                            named("wrapping", *op),
                            named("saturating", *op)
                        )
                    } else {
                        // A range that fills no size has none of those functions.
                        "check the operands first".to_string()
                    }),
                );
                return;
            }
        }
    }
}

impl<'a> Checker<'a> {
    /// Whether `arith` proves that the amount `by` of a shift of a number of
    /// type `t` is below the number of bits of `t`, and if it does not, the
    /// goal it could not prove.
    pub(super) fn shifts(&mut self, body: &mut Body<'a>, by: &Expr, t: Int, pos: Pos) {
        let bits = i128::from(t.bits());
        let what = format!("a shift of a `{}`", self.defs.spelling(t));
        self.amount_below(body, by, bits, &what, pos);
    }

    /// Whether `arith` proves that `by` is below `limit`, and if it does not,
    /// the goal it could not prove, for `what`, which needs it.
    pub(super) fn amount_below(
        &mut self,
        body: &mut Body<'a>,
        by: &Expr,
        limit: i128,
        what: &str,
        pos: Pos,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        if !self.proves_at_most(body, by, limit - 1) {
            let by = written_expr(by);
            self.errors.push(
                Error::new(
                    pos,
                    format!("cannot prove that `{by} < {limit}`, which {what} needs"),
                )
                .with_fix(format!(
                    "check `{by} < {limit}` with an `if`, or state it in a `requires`"
                )),
            );
        }
    }

    /// Whether `arith` proves that the number `a` times `power` is a value of
    /// `t`, which is so when a shift of `a` drops no bit.
    pub(super) fn proves_product_fits(
        &mut self,
        body: &mut Body<'a>,
        a: &Expr,
        power: i128,
        t: Int,
    ) -> bool {
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let value = builder.lin(a).filter(|_| !builder.overflow);
        let goals: Option<Vec<Formula>> = value.and_then(|value| {
            let product = builder.scaled(power, &value);
            let mut up = product.negated()?;
            up.constant = up.constant.checked_add(t.max())?;
            let mut down = product;
            down.constant = down.constant.checked_sub(t.min())?;
            Some(vec![Formula::Ge(up), Formula::Ge(down)])
        });
        let goals = goals.filter(|_| !builder.overflow);
        let used = background(&facts, goals.iter().flatten());
        body.facts = facts;
        goals.is_some_and(|goals| goals.iter().all(|g| proves(&used, g)))
    }

    /// Whether `arith` proves that the number `by` is at most `most`.
    /// The range of `value`, a whole number, that what is known of each of its
    /// parts gives: the range of its type, and each fact that bounds one of
    /// the variables it is a sum of. None where it is not a sum of variables
    /// with a range.
    pub(super) fn known_range(
        &mut self,
        body: &mut Body<'a>,
        value: &Expr,
    ) -> Option<(i128, i128)> {
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let lin = builder.lin(value).filter(|_| !builder.overflow);
        let found = lin.and_then(|lin| known_bounds(&facts, &lin));
        body.facts = facts;
        found
    }

    /// The range of the size of the list, slice, or text `of`, from its type
    /// and what is known of it: at most 2 to the 48 less one.
    pub(super) fn known_size(&mut self, body: &mut Body<'a>, of: &Expr) -> Option<(i128, i128)> {
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let lin = builder.list_size(of);
        let found = lin
            .and_then(|lin| known_bounds(&facts, &lin))
            .map(|(lo, hi)| (lo, hi.min(MAX_SIZE)));
        body.facts = facts;
        found
    }

    pub(super) fn proves_at_most(&mut self, body: &mut Body<'a>, by: &Expr, most: i128) -> bool {
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let value = builder.lin(by).filter(|_| !builder.overflow);
        let goal = value.and_then(|value| {
            let mut up = value.negated()?;
            up.constant = up.constant.checked_add(most)?;
            Some(Formula::Ge(up))
        });
        let used = background(&facts, goal.iter());
        body.facts = facts;
        goal.as_ref().is_some_and(|g| proves(&used, g))
    }

    /// Whether `arith` proves that `value`, a whole number of type `from`,
    /// fits `to`, and if it does not, the goal it could not prove. `written`
    /// is the call, as it is written.
    pub(super) fn narrows(
        &mut self,
        body: &mut Body<'a>,
        value: &Expr,
        (from, to): (Int, Int),
        (written, pos): (&str, Pos),
        fix: &str,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let lin = builder.lin(value).filter(|_| !builder.overflow);
        // The sides of the range of `to` that a value of `from` can leave.
        let mut goals = Vec::new();
        if from.above_max(to) {
            let up = lin.as_ref().and_then(|l| {
                let mut up = l.negated()?;
                up.constant = up.constant.checked_add(to.max())?;
                Some(Formula::Ge(up))
            });
            goals.push((format!("<= {}", to.max_text()), up));
        }
        if from.min() < to.min() {
            let down = lin.as_ref().and_then(|l| {
                let mut down = l.clone();
                down.constant = down.constant.checked_sub(to.min())?;
                Some(Formula::Ge(down))
            });
            goals.push((format!(">= {}", to.min()), down));
        }
        let used = background(&facts, goals.iter().filter_map(|(_, g)| g.as_ref()));
        body.facts = facts;
        let written_val = written_expr(value);
        for (text, goal) in goals {
            if !goal.as_ref().is_some_and(|g| proves(&used, g)) {
                if to.holds(self.effective_range(body, value, from)) {
                    return;
                }
                self.errors.push(
                    Error::new(
                        pos,
                        format!(
                            "cannot prove that `{written_val} {text}`, so `{written}` may not fit `{}`",
                            self.defs.spelling(to)
                        ),
                    )
                    .with_fix(fix),
                );
                return;
            }
        }
    }

    /// Reports a value given to a binding whose range has `name` for a bound,
    /// where `arith` does not show that it is below the name, when the name is
    /// the end of the range, or at least the name, when it is the first bound.
    pub(super) fn bounded(
        &mut self,
        body: &mut Body<'a>,
        value: &Expr,
        (name, end): (&str, bool),
        pos: Pos,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let (given, held) = (builder.lin(value), builder.bound(name, pos));
        let overflow = builder.overflow;
        let goal = match (given, held) {
            (Some(given), Some(held)) if !overflow => {
                // `value < name` is `name - value - 1 >= 0`, and `name <= value`
                // is `value - name >= 0`.
                if end {
                    self.sum(body, &mut facts, &held, &given, -1)
                } else {
                    self.sum(body, &mut facts, &given, &held, 0)
                }
            }
            _ => None,
        };
        let used = background(&facts, goal.iter());
        body.facts = facts;
        if goal.as_ref().is_some_and(|g| proves(&used, g)) {
            return;
        }
        let written = written_expr(value);
        let (text, range) = if end {
            (format!("{written} < {name}"), "below")
        } else {
            (format!("{name} <= {written}"), "at least")
        };
        self.errors.push(
            Error::new(
                value.pos(),
                format!("cannot prove that `{text}`, so `{written}` may not be {range} `{name}`"),
            )
            .with_fix("check the value first, or state it in a `requires`"),
        );
    }

    /// Notes that the name defined last is below the name that is the end of
    /// its range, and at least the one that is its first bound.
    pub(super) fn note_bounds(&mut self, body: &mut Body<'a>, named: &[(String, bool)]) {
        let Some((me, Ty::Int(_))) = body.names.last().cloned() else {
            return;
        };
        if !Self::decided(body) || body.vars.contains(&me) {
            return;
        }
        let pos = Pos::START;
        let own = Expr::Name { name: me, pos };
        for (name, end) in named {
            let mut facts = std::mem::take(&mut body.facts);
            let mut builder = self.builder(body, &mut facts, false);
            let (mine, theirs) = (builder.lin(&own), builder.bound(name, pos));
            let overflow = builder.overflow;
            if let (Some(mine), Some(theirs), false) = (mine, theirs, overflow) {
                let said = if *end {
                    self.sum(body, &mut facts, &theirs, &mine, -1)
                } else {
                    self.sum(body, &mut facts, &mine, &theirs, 0)
                };
                if let Some(said) = said {
                    facts.known.push(said);
                }
            }
            body.facts = facts;
        }
    }

    /// Reports a value of range `from` that enters the narrower range `to`
    /// where `arith` does not show that it fits.
    pub(super) fn enters(&mut self, body: &mut Body<'a>, value: &Expr, (from, to): (Int, Int)) {
        if body.skip_proofs {
            return;
        }
        // A quotient that leaves a signed type does so only for the least
        // number divided by -1, which its own proof asks for, whatever else is
        // known of its operands.
        if let Expr::Arith { op_pos, .. } = value
            && self.zero_divisors.contains(op_pos)
        {
            return;
        }
        if matches!(
            value,
            Expr::Arith {
                op: ArithOp::Div,
                ..
            }
        ) && to.signed()
            && to.min() == -to.max() - 1
            && from.min() >= to.min()
            && to.max().checked_add(1).is_some_and(|m| from.max() <= m)
        {
            return self.quotient_fits(body, value, to);
        }
        let written = written_expr(value);
        let before = self.errors.len();
        self.narrows(
            body,
            value,
            (from, to),
            (&written, value.pos()),
            "check the value first, or state it in a `requires`",
        );
        self.explain_inferred(body, value, to, before);
    }
}

/// What is known, and the range of each value it or the goals are about.
fn background<'g>(facts: &Facts, goals: impl Iterator<Item = &'g Formula>) -> Vec<Formula> {
    let mut used: Vec<Formula> = facts.known.clone();
    let mut ids: Vec<usize> = Vec::new();
    for f in facts.known.iter() {
        collect(f, &mut ids);
    }
    let known = ids.clone();
    let mut asked = Vec::new();
    for f in goals {
        collect(f, &mut asked);
    }
    ids.extend(&asked);
    // Each `boundary` that a goal asks and no fact says is known where one
    // of the ways it is known holds.
    let claims: Vec<(Formula, Vec<Formula>, usize)> = (facts.bounds.iter())
        .filter(|b| asked.contains(&b.holds) && !known.contains(&b.holds))
        .filter_map(|b| {
            let place = equal_sums(&variable(b.at), &b.sum)?;
            Some((place, boundary_ways(facts, b, &known)?, b.holds))
        })
        .collect();
    for (place, ways, _) in &claims {
        collect(place, &mut ids);
        for way in ways {
            collect(way, &mut ids);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        if let Some((lo, hi)) = facts.keys[id].range() {
            let me = Lin {
                terms: BTreeMap::from([(id, 1)]),
                constant: 0,
            };
            if let Some(neg_lo) = lo.checked_neg() {
                let mut over = me.clone();
                over.constant = neg_lo;
                used.push(Formula::Ge(over));
            }
            let mut under = me.negated().expect("small");
            under.constant = hi;
            used.push(Formula::Ge(under));
        }
    }
    for (place, ways, holds) in claims {
        used.push(place);
        let bound = (facts.bounds.iter())
            .find(|b| b.holds == holds)
            .expect("a claim is of a bound");
        if plainly(facts, bound, &bound.sum, &known, &used)
            || by_cases(facts, bound, &known, &used)
            || proves_one_of(&connected(&used, &ways), &ways)
        {
            used.push(Formula::Ge(Lin {
                terms: BTreeMap::from([(holds, 1)]),
                constant: -1,
            }));
        }
    }
    used
}

/// Whether the place of `bound` is plainly one that falls between
/// characters: it is written as 0, as the size, as a place a fact says it
/// of, or as the place of a byte, or the one after it, that is proven below
/// 128. This asks `arith` of at most one statement for each, and no `or` of
/// them, so it is quick, and the ways are worked through only where it fails.
fn plainly(facts: &Facts, bound: &Bound, place: &Lin, known: &[usize], used: &[Formula]) -> bool {
    if *place == constant(0) || bound.size.as_ref() == Some(place) {
        return true;
    }
    // A place of a text written out is plainly one where its bytes say so.
    if let Some(text) = facts.literal(&bound.text)
        && place.terms.is_empty()
        && (literal_boundaries(text).iter()).any(|(lo, hi)| (*lo..=*hi).contains(&place.constant))
    {
        return true;
    }
    let holds = |f: Formula| proves(&connected(used, std::slice::from_ref(&f)), &f);
    let said = (facts.bounds.iter()).any(|other| {
        other.text == bound.text
            && other.holds != bound.holds
            && known.contains(&other.holds)
            && other.sum == *place
            && holds(Formula::Ge(Lin {
                terms: BTreeMap::from([(other.holds, 1)]),
                constant: -1,
            }))
    });
    said || (facts.bytes.iter()).any(|byte| {
        let mut after = byte.place.clone();
        after.constant += 1;
        byte.text == bound.text
            && known.contains(&byte.value)
            && (byte.place == *place || after == *place)
            && holds(Formula::Ge(Lin {
                terms: BTreeMap::from([(byte.value, -1)]),
                constant: ASCII_MOST,
            }))
    })
}

/// Whether the place of `bound` is a value that the paths of an `if` that
/// joined gave, as a `mut` is after one, and on each path it is plainly a
/// place that falls between characters, with what that path knows.
fn by_cases(facts: &Facts, bound: &Bound, known: &[usize], used: &[Formula]) -> bool {
    let mut one = bound.sum.terms.iter();
    let (Some((&v, &1)), None, 0) = (one.next(), one.next(), bound.sum.constant) else {
        return false;
    };
    used.iter().any(|f| {
        let Formula::Or(sides) = f else {
            return false;
        };
        let places: Option<Vec<Lin>> = sides.iter().map(|side| equal_to(side, v)).collect();
        places.is_some_and(|places| {
            sides.iter().zip(&places).all(|(side, place)| {
                let mut with = used.to_vec();
                with.push(side.clone());
                plainly(facts, bound, place, known, &with)
            })
        })
    })
}

/// The sum a formula says the variable `v` equals, where it says so with two
/// facts that each hold `v` once, as `v - x >= 0` and `x - v >= 0`.
fn equal_to(f: &Formula, v: usize) -> Option<Lin> {
    fn atoms<'f>(f: &'f Formula, out: &mut Vec<&'f Formula>) {
        match f {
            Formula::And(items) => items.iter().for_each(|i| atoms(i, out)),
            f => out.push(f),
        }
    }
    let mut items = Vec::new();
    atoms(f, &mut items);
    items.iter().find_map(|item| {
        let Formula::Ge(l) = item else {
            return None;
        };
        if l.terms.get(&v) != Some(&1) {
            return None;
        }
        let other = l.negated()?;
        if !items.contains(&&Formula::Ge(other)) {
            return None;
        }
        // `l` is `v - x`, so `x` is `v - l`.
        let mut x = l.negated()?;
        x.terms.remove(&v);
        Some(x)
    })
}

/// The facts that share a variable with the ways, or with another fact that
/// does, however far: the others say nothing of the ways, so a way follows
/// from these exactly when it follows from all, where the facts can hold.
fn connected(facts: &[Formula], ways: &[Formula]) -> Vec<Formula> {
    let vars: Vec<Vec<usize>> = (facts.iter())
        .map(|f| {
            let mut ids = Vec::new();
            collect(f, &mut ids);
            ids
        })
        .collect();
    let mut reached = std::collections::HashSet::new();
    for way in ways {
        let mut ids = Vec::new();
        collect(way, &mut ids);
        reached.extend(ids);
    }
    let mut taken = vec![false; facts.len()];
    loop {
        let mut grew = false;
        for (k, ids) in vars.iter().enumerate() {
            if !taken[k] && ids.iter().any(|v| reached.contains(v)) {
                taken[k] = true;
                reached.extend(ids.iter().copied());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    (facts.iter().zip(taken))
        .filter(|(_, t)| *t)
        .map(|(f, _)| f.clone())
        .collect()
}

/// The variable `id`, as a sum.
fn variable(id: usize) -> Lin {
    Lin {
        terms: BTreeMap::from([(id, 1)]),
        constant: 0,
    }
}

/// `a == b`, or none when a number is too large.
fn equal_sums(a: &Lin, b: &Lin) -> Option<Formula> {
    let mut up = a.clone();
    for (v, k) in &b.terms {
        let sum = up.terms.get(v).unwrap_or(&0).checked_sub(*k)?;
        if sum == 0 {
            up.terms.remove(v);
        } else {
            up.terms.insert(*v, sum);
        }
    }
    up.constant = up.constant.checked_sub(b.constant)?;
    let down = up.negated()?;
    Some(Formula::And(vec![Formula::Ge(up), Formula::Ge(down)]))
}

/// The ways the place of `bound` is known to fall between two characters,
/// one of which must hold: it is 0, or the size of the text; it is a place
/// that a fact says is one, of the same text; or it is the place of a byte
/// of the text below 128, or the place after it. Only the facts and the bytes
/// that what is `known` is about are looked at.
fn boundary_ways(facts: &Facts, bound: &Bound, known: &[usize]) -> Option<Vec<Formula>> {
    let place = &bound.sum;
    let mut ways = vec![equal_sums(place, &constant(0))?];
    if let Some(size) = &bound.size {
        ways.push(equal_sums(place, size)?);
    }
    // A place of a text written out falls in a run of places its bytes say.
    for (lo, hi) in facts
        .literal(&bound.text)
        .map_or_else(Vec::new, literal_boundaries)
    {
        let mut over = place.clone();
        over.constant = over.constant.checked_sub(lo)?;
        let mut under = place.negated()?;
        under.constant = under.constant.checked_add(hi)?;
        ways.push(Formula::And(vec![Formula::Ge(over), Formula::Ge(under)]));
    }
    for other in &facts.bounds {
        if other.text == bound.text && other.holds != bound.holds && known.contains(&other.holds) {
            let said = Formula::Ge(Lin {
                terms: BTreeMap::from([(other.holds, 1)]),
                constant: -1,
            });
            ways.push(Formula::And(vec![
                equal_sums(place, &variable(other.at))?,
                said,
            ]));
        }
    }
    for byte in &facts.bytes {
        if byte.text != bound.text || !known.contains(&byte.value) {
            continue;
        }
        // `127 - byte >= 0`.
        let ascii = Formula::Ge(Lin {
            terms: BTreeMap::from([(byte.value, -1)]),
            constant: ASCII_MOST,
        });
        let mut after = variable(byte.at);
        after.constant = 1;
        ways.push(Formula::And(vec![
            equal_sums(place, &variable(byte.at))?,
            ascii.clone(),
        ]));
        ways.push(Formula::And(vec![equal_sums(place, &after)?, ascii]));
    }
    Some(ways)
}

/// Whether `m` is a desugared `<`, `<=`, `>`, or `>=` comparison (`match Ord.compare(a, b) { ... }`).
fn is_order_comparison(m: &Match) -> bool {
    matches!(m.form, Form::Match)
        && matches!(
            &m.of,
            Expr::Call(call)
                if call.qualifier.as_ref().is_some_and(|(q, _)| q.split('@').next() == Some("Ord"))
                    && call.callee == "compare"
                    && call.args.len() == 2
        )
        && m.arms.iter().all(|arm| {
            matches!(&arm.pattern, Pattern::Case { name, .. } if matches!(name.as_str(), "less" | "equal" | "greater"))
                && matches!(
                    arm.body.as_slice(),
                    [Stmt::Expr(Expr::Name { name, .. } | Expr::Case { name, .. })]
                        if matches!(name.split('@').next(), Some("true" | "false"))
                )
        })
}

/// The places of the expressions that `expr` can end with: `expr` itself, or
/// those the blocks of an `if` or `match` end with.
pub(super) fn expr_tails(expr: &Expr, out: &mut Vec<usize>) {
    match expr {
        Expr::Match(m)
            if matches!(m.form, Form::If { .. } | Form::Match) && !is_order_comparison(m) =>
        {
            for arm in &m.arms {
                tails(&arm.body, out);
            }
        }
        Expr::Return { .. } => {}
        e => out.push(addr(e)),
    }
}

/// The places of the expressions that a block can end with: its last
/// expression, or those the blocks of its last `if` or `match` end with.
pub(super) fn tails(stmts: &[Stmt], out: &mut Vec<usize>) {
    if let Some(Stmt::Expr(e)) = stmts.last() {
        expr_tails(e, out);
    }
}

/// How a contract is written, where `s` gives the text for a name.
pub(super) fn written_contract(s: &dyn Fn(&str) -> Option<String>, e: &Expr) -> String {
    let group = |inner: &Expr| match inner {
        Expr::Match(m) if matches!(m.form, Form::And | Form::Or) => {
            format!("({})", written_contract(s, inner))
        }
        _ => written_contract(s, inner),
    };
    // A side that is only a name is written as the text it stands for.
    let side = |side: &Expr| match side {
        Expr::Name { name, .. } => s(name).unwrap_or_else(|| name.clone()),
        _ => written_with(s, side),
    };
    match e {
        Expr::Match(m) => match m.form {
            Form::Not => match &m.of {
                Expr::Call(c)
                    if c.qualifier.as_ref().is_some_and(|(q, _)| q == "Eq")
                        && c.callee == "eq"
                        && c.args.len() == 2 =>
                {
                    format!("{} != {}", side(&c.args[0].value), side(&c.args[1].value))
                }
                inner => format!("not {}", group(inner)),
            },
            Form::And => match m.arms[0].body.as_slice() {
                [Stmt::Expr(r)] => format!("{} and {}", group(&m.of), group(r)),
                _ => written_with(s, e),
            },
            Form::Or => match m.arms[1].body.as_slice() {
                [Stmt::Expr(r)] => format!("{} or {}", group(&m.of), group(r)),
                _ => written_with(s, e),
            },
            Form::Match => {
                let Expr::Call(c) = &m.of else {
                    return written_with(s, e);
                };
                let holds = |case: &str| {
                    m.arms.iter().any(|a| {
                        matches!(&a.pattern, Pattern::Case { name, .. } if name == case)
                            && matches!(a.body.as_slice(),
                                [Stmt::Expr(Expr::Name { name, .. })] if name == "true")
                    })
                };
                let op = match (holds("less"), holds("equal"), holds("greater")) {
                    (true, false, false) => "<",
                    (true, true, false) => "<=",
                    (false, false, true) => ">",
                    _ => ">=",
                };
                format!("{} {op} {}", side(&c.args[0].value), side(&c.args[1].value))
            }
            Form::If { .. } | Form::Try | Form::Fallback | Form::Is => written_with(s, e),
        },
        Expr::Call(c)
            if c.qualifier.as_ref().is_some_and(|(q, _)| q == "Eq")
                && c.callee == "eq"
                && c.args.len() == 2 =>
        {
            format!("{} == {}", side(&c.args[0].value), side(&c.args[1].value))
        }
        _ => written_with(s, e),
    }
}

impl<'a> Checker<'a> {
    /// Checks the contracts of a function at its signature: each is a
    /// comparison of whole numbers, joined with `and`, `or`, and `not`,
    /// over the parameters and, in an `ensures`, the name of the result.
    pub(super) fn contracts(&mut self, f: &'a Function, sig: &'a Signature) {
        if f.requires.is_empty() && f.ensures.is_empty() {
            return;
        }
        let mut body = Body {
            f: Some(f),
            default: None,
            scope: &sig.scope,
            // A contract is never run, so the memory of what it names costs nothing.
            listed: vec![super::Effect::Named("Alloc".to_string())],
            extra: Vec::new(),
            unknown_effect: false,
            missing: Vec::new(),
            missing_at: Vec::new(),
            used: Vec::new(),
            names: sig.params.clone(),
            params: sig.params.len(),
            vars: Vec::new(),
            numbers: Numbers::Off,
            decided: HashMap::new(),
            facts: Facts::default(),
            tails: Vec::new(),
            gives: sig.gives.clone(),
            contract: true,
            loops: 0,
            outer_loops: 0,
            returns: Ty::Nothing,
            returned: None,
            lambdas: 0,
            kept: 0,
            proofs: Vec::new(),
            call_proofs: HashMap::new(),
            props: Vec::new(),
            expr_props: HashMap::new(),
            parts: Vec::new(),
            has_hole: false,
            skip_proofs: self.defs.skip_proofs(f.pos),
            comptime_names: Vec::new(),
            const_ints: Vec::new(),
            comptime_known: crate::hash::Set::default(),
            in_code: 0,
            is_code_fn: false,
            owner: None,
        };
        let proof_param = |e: &Expr| {
            (0..f.params.len()).any(|k| {
                f.params[k].default.is_none()
                    && super::proof_functions::owed_by(f, k).is_some_and(|o| std::ptr::eq(o, e))
            })
        };
        for e in &f.requires {
            if proof_param(e) {
                self.condition(&mut body, e);
            } else {
                self.contract(&mut body, e);
            }
        }
        // A function that gives back only its parameters marked `mut`
        // ensures what it did to them.
        if f.result_name.is_none() && gives_back(f) {
            self.ensuring = true;
            for e in &f.ensures {
                self.contract(&mut body, e);
            }
            self.ensuring = false;
            return;
        }
        let Some((name, pos)) = &f.result_name else {
            if let Some(e) = f.ensures.first() {
                self.errors.push(
                    Error::new(
                        e.pos(),
                        format!(
                            "`{}` has an `ensures`, and its signature does not name its result",
                            f.name
                        ),
                    )
                    .with_fix(
                        "write the result as `-> name: type`, and use the name in the `ensures`",
                    ),
                );
            }
            return;
        };
        if f.ensures.is_empty() {
            return;
        }
        if body.names.iter().any(|(n, _)| n == name) {
            self.errors.push(Error::new(
                *pos,
                format!("`{name}` is already a parameter of `{}`", f.name),
            ));
            return;
        }
        if !matches!(sig.gives, Ty::Int(_) | Ty::Enum(..)) {
            if !sig.gives.unknown() {
                self.errors.push(Error::new(
                    *pos,
                    "an `ensures` is about a result that is a whole number",
                ));
            }
            return;
        }
        body.names.push((name.clone(), sig.gives.clone()));
        self.ensuring = true;
        for e in &f.ensures {
            self.contract(&mut body, e);
        }
        self.ensuring = false;
    }

    /// Checks one contract: it is a `bool`, and is a statement `arith`
    /// knows.
    fn contract(&mut self, body: &mut Body<'a>, e: &Expr) {
        let before = self.errors.len();
        self.condition(body, e);
        if self.errors.len() == before && !self.stated(body, e) {
            self.errors.push(
                Error::new(
                    e.pos(),
                    "a contract is a comparison of whole numbers, joined with `and`, `or`, and `not`",
                )
                .with_fix("write it over the parameters, and the result in an `ensures`"),
            );
        }
    }

    /// Whether `e` is made only of what `arith` knows.
    fn stated(&self, body: &mut Body<'a>, e: &Expr) -> bool {
        match e {
            Expr::Match(m) => match m.form {
                Form::Not => self.stated(body, &m.of),
                Form::And => {
                    self.stated(body, &m.of)
                        && matches!(m.arms[0].body.as_slice(), [Stmt::Expr(r)] if self.stated(body, r))
                }
                Form::Or => {
                    self.stated(body, &m.of)
                        && matches!(m.arms[1].body.as_slice(), [Stmt::Expr(r)] if self.stated(body, r))
                }
                Form::Match => {
                    if self.ensuring
                        && let Expr::Name { name, .. } = &m.of
                        && body
                            .f
                            .and_then(|f| f.result_name.as_ref())
                            .is_some_and(|(rn, _)| rn == name)
                        && let Some((_, ty @ Ty::Enum(..))) =
                            body.names.iter().rev().find(|(n, _)| n == name).cloned()
                    {
                        return m.arms.iter().all(|arm| {
                            let [Stmt::Expr(arm_body)] = arm.body.as_slice() else {
                                return false;
                            };
                            let outer = body.names.len();
                            let mut binds = Vec::new();
                            pattern_binds_ty(self.defs, &ty, &arm.pattern, &mut binds);
                            body.names.extend(binds);
                            let ok = self.stated(body, arm_body);
                            body.names.truncate(outer);
                            ok
                        });
                    }
                    let mut facts = Facts::default();
                    self.said(body, &mut facts, e, true).is_some()
                }
                Form::If { .. } | Form::Try | Form::Fallback | Form::Is => false,
            },
            Expr::Name { name, .. } => {
                name == "true"
                    || name == "false"
                    || body
                        .names
                        .iter()
                        .rev()
                        .find(|(n, _)| n == name)
                        .is_some_and(|(_, ty)| *ty == self.defs.bool_ty())
            }
            _ => {
                let mut facts = Facts::default();
                matches!(e, Expr::Call(_))
                    && (self.said_exact(body, &mut facts, e, true).is_some()
                        || self.said(body, &mut facts, e, true).is_some()
                        || matches!(e, Expr::Call(c) if self.kernel_predicate(c).is_some()))
            }
        }
    }

    /// At a call of a function with contracts, whose arguments are checked:
    /// every `requires` must be proven of the arguments, and every `ensures`
    /// of the arguments and the result is known after.
    pub(super) fn contract_call(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        callee: &Function,
        sig: &Signature,
    ) {
        // A call with an argument for no parameter is reported, and proves nothing.
        let Some(places) = params_of(&sig.params, sig.by_position(), &call.args) else {
            return;
        };
        let args = call.args.iter().map(|a| &a.value).zip(places).collect();
        self.contract_at(body, (call.pos, addr(call), Some(call)), args, callee, sig);
    }

    /// The same where what is called is written as an operator, or as a call:
    /// `at` is where it is, the key of the value it gives, and the call, if it
    /// is one, and `args` are the arguments, each with the place of its
    /// parameter.
    pub(super) fn contract_at(
        &mut self,
        body: &mut Body<'a>,
        (pos, key, call): (Pos, usize, Option<&Call>),
        args: Vec<(&Expr, usize)>,
        callee: &Function,
        sig: &Signature,
    ) {
        if !Self::decided(body)
            || (callee.requires.is_empty() && callee.ensures.is_empty() && !super::is_proof(callee))
        {
            return;
        }
        if body.skip_proofs {
            for &(arg, place) in &args {
                if owed_by(callee, place).is_some() {
                    self.proof_names.insert(addr(arg));
                }
            }
            if callee.ensures.is_empty() && !super::is_proof(callee) {
                return;
            }
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut sums = HashMap::new();
        let mut bool_subst: HashMap<String, (Formula, Formula)> = HashMap::new();
        let mut texts: HashMap<String, String> = HashMap::new();
        let mut paths: HashMap<String, String> = HashMap::new();
        let mut places: HashMap<String, String> = HashMap::new();
        let mut given: HashMap<String, (String, Ty)> = HashMap::new();
        let defaults: Vec<(&Expr, usize)> = callee
            .params
            .iter()
            .enumerate()
            .filter_map(|(k, p)| {
                if k >= sig.params.len()
                    || p.ty.statement.is_some()
                    || args.iter().any(|&(_, place)| place == k)
                {
                    return None;
                }
                p.default.as_ref().map(|d| (d, k))
            })
            .collect();
        for (arg, place, is_default) in args
            .iter()
            .map(|&(a, p)| (a, p, false))
            .chain(defaults.iter().map(|&(d, p)| (d, p, true)))
        {
            let (name, ty) = &sig.params[place];
            // A parameter whose type is a type parameter is what the argument is.
            let ty = &match ty {
                Ty::Param(_) => (self.expr_type(addr(arg)).cloned()).unwrap_or(ty.clone()),
                ty => ty.clone(),
            };
            let arg_text = if is_default && literal_value(arg).is_none() {
                format!("#default@{:x}", addr(arg))
            } else {
                written_expr(arg)
            };
            given.insert(name.clone(), (arg_text, ty.clone()));
            let changed = !is_default && callee.params.get(place).is_some_and(|p| p.mutable);
            if matches!(ty, Ty::Struct(..)) && !self.defs.is_secret_slice(ty) {
                let mut builder = self.builder(body, &mut facts, true);
                builder.in_default = is_default;
                if let Some(path) = builder.path(arg) {
                    if changed {
                        places.insert(format!("old({name})"), path.clone());
                    }
                    places.insert(name.clone(), path);
                }
                texts.insert(name.clone(), written_expr(arg));
                continue;
            }
            if matches!(ty, Ty::List(_) | Ty::Slice(_)) || self.defs.is_secret_slice(ty) {
                let mut builder = self.builder(body, &mut facts, true);
                builder.in_default = is_default;
                if let Some(size) = builder.list_size(arg).filter(|_| !builder.overflow) {
                    sums.insert(format!("{name}.size"), size);
                }
                texts.insert(name.clone(), written_expr(arg));
                continue;
            }
            if matches!(ty, Ty::Text) {
                let mut builder = self.builder(body, &mut facts, true);
                builder.in_default = is_default;
                if let Some(size) = builder.list_size(arg).filter(|_| !builder.overflow) {
                    sums.insert(format!("{name}.size"), size);
                }
                if let Some(path) = builder.path(arg) {
                    paths.insert(name.clone(), path);
                } else if let Expr::Text { text, .. } = arg {
                    // A text written out is a text of its own, with its bytes.
                    facts.fresh += 1;
                    let path = format!("#{}", facts.fresh);
                    facts.literals.push((path.clone(), text.clone()));
                    paths.insert(name.clone(), path);
                }
                texts.insert(name.clone(), written_expr(arg));
                continue;
            }
            if *ty == self.defs.bool_ty() {
                if !is_default {
                    let pair = match (
                        self.said_exact(body, &mut facts, arg, true),
                        self.said_exact(body, &mut facts, arg, false),
                    ) {
                        (Some(t), Some(f)) => (t, f),
                        _ => {
                            facts.fresh += 1;
                            let id = facts.id(Key::Fresh(facts.fresh, 0, 1));
                            (bool_atom(id, true), bool_atom(id, false))
                        }
                    };
                    bool_subst.insert(name.clone(), pair);
                } else if let Expr::Name { name: lit, .. }
                | Expr::Case {
                    name: lit,
                    payload: None,
                    ..
                } = arg
                    && matches!(lit.split('@').next(), Some("true" | "false"))
                {
                    let is_true = lit.split('@').next() == Some("true");
                    let t = if is_true {
                        Formula::And(Vec::new())
                    } else {
                        Formula::Or(Vec::new())
                    };
                    let f = if is_true {
                        Formula::Or(Vec::new())
                    } else {
                        Formula::And(Vec::new())
                    };
                    bool_subst.insert(name.clone(), (t, f));
                }
                texts.insert(name.clone(), written_expr(arg));
                continue;
            }
            if !matches!(ty, Ty::Int(_)) {
                continue;
            }
            let mut builder = self.builder(body, &mut facts, true);
            builder.in_default = is_default;
            let sum = builder.lin(arg).filter(|_| !builder.overflow);
            if let Some(sum) = sum {
                if changed {
                    sums.insert(format!("old({name})"), sum.clone());
                }
                sums.insert(name.clone(), sum);
            }
            let text = written_expr(arg);
            texts.insert(
                name.clone(),
                if text.contains(' ') {
                    format!("({text})")
                } else {
                    text
                },
            );
        }
        let bound: HashSet<String> = callee.params.iter().map(|p| p.name.clone()).collect();
        facts.subst = Some(sums);
        facts.bool_subst = Some(bool_subst);
        facts.subst_bound = Some(bound);
        facts.paths = Some(paths);
        facts.places = Some(places);
        facts.args = Some(given);
        if !body.skip_proofs {
            self.statements_name_no_var(body, &args, callee);
            // A proof written at the call is one of what the parameter owes.
            let mut judged = Vec::new();
            for &(arg, place) in &args {
                if let Some(owed) = owed_by(callee, place) {
                    let name = (callee.params[place].name.as_str(), callee.name.as_str());
                    if self.proof_argument(body, &mut facts, arg, owed, name, &texts) {
                        judged.extend(callee.requires.iter().position(|r| std::ptr::eq(r, owed)));
                    }
                }
            }
            // A proof parameter with no default is always passed, and the call that
            // leaves it out is refused for that, not also for what it owes.
            let left_out: Vec<usize> = (0..callee.params.len())
                .filter(|&k| {
                    callee.params[k].default.is_none() && !args.iter().any(|(_, p)| *p == k)
                })
                .filter_map(|k| {
                    owed_by(callee, k)
                        .and_then(|owed| callee.requires.iter().position(|r| std::ptr::eq(r, owed)))
                })
                .collect();
            for (at, requirement) in callee.requires.iter().enumerate() {
                // A proof that is passed is judged for what it proves alone.
                if left_out.contains(&at) || judged.contains(&at) {
                    continue;
                }
                let said = self.said(body, &mut facts, requirement, true);
                let proved = said
                    .as_ref()
                    .is_some_and(|g| proves(&background(&facts, std::iter::once(g)), g));
                if !proved {
                    let goal = written_contract(&|n| texts.get(n).cloned(), requirement);
                    let note = callee.note(requirement);
                    if said.is_none()
                        && let Some(call) = call
                        && let Some(mut pending) =
                            self.for_the_kernel(requirement, call, &args, &defaults, sig, &goal)
                    {
                        pending.note = note.map(str::to_string);
                        self.kernel_calls.push(pending);
                        continue;
                    }
                    // What a construction cannot prove is said of the field.
                    let field = self
                        .defs
                        .constructions
                        .iter()
                        .flatten()
                        .any(|(f, _)| std::ptr::eq(f, callee));
                    let proof_field = (0..callee.params.len())
                        .find(|&k| owed_by(callee, k).is_some_and(|o| std::ptr::eq(o, requirement)))
                        .filter(|_| field);
                    let error = match (note, proof_field) {
                        (_, Some(k)) => {
                            let of = crate::values::copy_of(&callee.name)
                                .map_or(callee.name.as_str(), |(template, _)| template);
                            Error::new(
                                pos,
                                format!(
                                    "cannot prove `{}` of `{of}`: `{goal}`",
                                    callee.params[k].name
                                ),
                            )
                        }
                        (Some(note), None) => Error::new(pos, note).with_goal(format!("`{goal}`")),
                        (None, None) => Error::new(
                            pos,
                            format!(
                                "cannot prove that `{goal}`, which `{}` requires of its arguments",
                                callee.name
                            ),
                        ),
                    };
                    self.errors.push(error.with_fix(
                        "check the arguments first with an `if`, or state it in a `requires`",
                    ));
                }
            }
        }
        if callee.result_name.is_none() && gives_back(callee) {
            self.given_back(body, &mut facts, (key, &args), callee, sig);
        }
        if let Some((name, _)) = &callee.result_name {
            facts
                .subst_bound
                .as_mut()
                .expect("set above")
                .insert(name.clone());
        }
        if let (Some((name, _)), Ty::Int(t)) = (&callee.result_name, &sig.gives) {
            let id = facts.id(Key::Call(key, t.min(), t.max()));
            let result = Lin {
                terms: BTreeMap::from([(id, 1)]),
                constant: 0,
            };
            facts
                .subst
                .as_mut()
                .expect("set above")
                .insert(name.clone(), result);
            for ensured in &callee.ensures {
                if let Some(said) = self.said(body, &mut facts, ensured, true) {
                    facts.known.push(said);
                }
            }
        }
        if let Some((name, _)) = &callee.result_name
            && sig.gives == self.defs.bool_ty()
            && !callee.ensures.is_empty()
        {
            let id = facts.id(Key::Call(key, 0, 1));
            facts.bool_calls.insert(key, id);
            facts
                .bool_subst
                .as_mut()
                .expect("set above")
                .insert(name.clone(), (bool_atom(id, true), bool_atom(id, false)));
            for ensured in &callee.ensures {
                if matches!(ensured, Expr::Match(m) if matches!(m.form, Form::Match) && !is_order_comparison(m))
                {
                    continue;
                }
                if let Some(said) = self
                    .said_exact(body, &mut facts, ensured, true)
                    .or_else(|| self.said(body, &mut facts, ensured, true))
                {
                    facts.known.push(said);
                }
            }
        }
        if callee.result_name.is_some()
            && matches!(sig.gives, Ty::Enum(..))
            && !callee.ensures.is_empty()
            && call.is_some()
            && let Some(callee_idx) = self.named_calls.get(&key).copied().or_else(|| {
                self.defs
                    .file
                    .functions
                    .iter()
                    .position(|f| std::ptr::eq(f.as_ref(), callee))
            })
            && let Some(subst) = facts.subst.clone()
            && let Some(bound) = facts.subst_bound.clone()
        {
            facts.enum_calls.insert(
                key,
                EnumEnsures {
                    callee: callee_idx,
                    subst,
                    bound,
                },
            );
        }
        // What a proof function proves, it proves of the arguments it was
        // given, which the caller then has.
        if let Some(statement) = callee.result.as_ref().and_then(|t| t.statement.as_deref()) {
            let said = self.said(body, &mut facts, statement, true);
            body.call_proofs.insert(
                key,
                Held {
                    formula: said.clone(),
                    text: written_contract(&|n| texts.get(n).cloned(), statement),
                },
            );
            facts.known.extend(said);
        }
        facts.subst = None;
        facts.bool_subst = None;
        facts.subst_bound = None;
        facts.paths = None;
        facts.places = None;
        facts.args = None;
        body.facts = facts;
    }

    /// After a call of a function that gives back only the one parameter it
    /// marks `mut`, what it ensures is known: the parameter is what the place
    /// passed holds after the call, and `old` of it what the place held
    /// before. A place that is a struct is given a new version, which the
    /// assignment of what the call gives back takes.
    fn given_back(
        &self,
        body: &Body<'a>,
        facts: &mut Facts,
        (key, args): (usize, &[(&Expr, usize)]),
        callee: &Function,
        sig: &Signature,
    ) {
        let mut changed = args.iter().filter(|(_, p)| callee.params[*p].mutable);
        let (Some(&(arg, place)), None) = (changed.next(), changed.next()) else {
            return;
        };
        let name = &callee.params[place].name;
        match &sig.gives {
            Ty::Int(t) => {
                let after = variable(facts.id(Key::Call(key, t.min(), t.max())));
                (facts.subst.as_mut().expect("set above")).insert(name.clone(), after);
            }
            Ty::Struct(..) => {
                let places = facts.places.as_ref().expect("set above");
                let Some(before) = places.get(name).cloned() else {
                    return;
                };
                let mut root = arg;
                while let Expr::Field { of, .. } = root {
                    root = of;
                }
                let Expr::Name { name: held, .. } = root else {
                    return;
                };
                let Some(at) = body.names.iter().rposition(|(n, _)| n == held) else {
                    return;
                };
                let Some((start, rest)) = before.split_once('@') else {
                    return;
                };
                let fields = rest.find('.').map_or("", |dot| &rest[dot..]);
                facts.epoch += 1;
                let version = facts.epoch;
                facts.given_back = Some((at, version));
                let after = format!("{start}@{version}{fields}");
                (facts.places.as_mut().expect("set above")).insert(name.clone(), after);
            }
            _ => return,
        }
        for ensured in &callee.ensures {
            if let Some(said) = self.said(body, facts, ensured, true) {
                facts.known.push(said);
            }
        }
    }

    /// Checks that the argument written for a proof parameter is a proof in
    /// scope of the statement the parameter owes, with the call's arguments put
    /// in, from what that proof says and nothing else.
    fn proof_argument(
        &mut self,
        body: &mut Body<'a>,
        facts: &mut Facts,
        arg: &Expr,
        owed: &Expr,
        (param, callee): (&str, &str),
        texts: &HashMap<String, String>,
    ) -> bool {
        if let Expr::Hole { name, pos } = arg {
            self.proof_names.insert(addr(arg));
            let written = written_contract(&|n| texts.get(n).cloned(), owed);
            self.record_proof_hole(*pos, name, written);
            return true;
        }
        // Ex falso: a value of an enum with no case (`Never`) proves any statement.
        if let Some(prop) = body.expr_props.get(&addr(arg))
            && prop.is_never()
        {
            self.proof_names.insert(addr(arg));
            return true;
        }
        if let Expr::Name { name, .. } = arg
            && body.lookup_prop(name).is_some_and(|p| p.is_never())
        {
            self.proof_names.insert(addr(arg));
            return true;
        }
        // `arith` proves the statement from what is known in scope.
        if let Expr::Name { name, .. } = arg
            && name == "arith"
        {
            self.proof_names.insert(addr(arg));
            return false;
        }
        let (name, pos, held) = match arg {
            Expr::Name { name, pos } => {
                let held = body.proofs.iter().rfind(|(n, _)| n == name);
                let Some((_, held)) = held else {
                    // What is not a proof is the wrong type, which is reported
                    // where the arguments are checked, and a name that is not
                    // defined where it is read.
                    return false;
                };
                (name.as_str(), *pos, held.clone())
            }
            Expr::Call(c) if body.call_proofs.contains_key(&addr(c)) => {
                (c.callee.as_str(), c.pos, body.call_proofs[&addr(c)].clone())
            }
            _ => match body.expr_props.get(&addr(arg)).cloned() {
                Some(super::statements::Prop::Bool { expr, held }) => {
                    let h = held.unwrap_or_else(|| self.held(body, &expr));
                    ("proof", arg.pos(), h)
                }
                _ => return false,
            },
        };
        self.proof_names.insert(addr(arg));
        let written = written_contract(&|n| texts.get(n).cloned(), owed);
        let kept = std::mem::take(&mut facts.known);
        facts.known = held.formula.iter().cloned().collect();
        let goal = self.said(body, facts, owed, true);
        let proved = goal
            .as_ref()
            .is_some_and(|g| proves(&background(facts, std::iter::once(g)), g))
            || written == held.text;
        facts.known = kept;
        if !proved {
            self.errors.push(
                Error::new(
                    pos,
                    format!(
                        "`{name}` proves `{}`, which is not `{written}`, that `{param}` of `{callee}` takes a proof of",
                        held.text
                    ),
                )
                .with_fix("pass a proof of the statement the parameter is of"),
            );
        }
        true
    }

    /// The function a call is of, when it is one the kernel works out for a
    /// `requires`: it returns a `bool`, has no type parameter, and carries no
    /// effect but `alloc`.
    fn kernel_predicate(&self, r: &Call) -> Option<usize> {
        if r.qualifier.is_some() {
            return None;
        }
        let f = self.defs.function(r.name_pos, &r.callee)?;
        let (def, sig) = (&self.defs.file.functions[f], &self.defs.signatures[f]);
        let fits = sig.gives == self.defs.bool_ty()
            && def.generics.is_empty()
            && sig.effects.iter().all(crate::check::Effect::is_alloc)
            && r.args.len() == sig.params.len();
        fits.then_some(f)
    }

    /// A requirement that is a call of a predicate `arith` does not read,
    /// whose arguments are written out whole in the call or are the
    /// parameters of the function that were, is for the kernel to work out.
    fn for_the_kernel(
        &self,
        requirement: &Expr,
        call: &Call,
        args: &[(&Expr, usize)],
        defaults: &[(&Expr, usize)],
        sig: &Signature,
        written: &str,
    ) -> Option<KernelCall> {
        let params = &sig.params;
        let Expr::Call(r) = requirement else {
            return None;
        };
        let f = self.kernel_predicate(r)?;
        let values: Option<Vec<crate::kernel::Value>> = r
            .args
            .iter()
            .map(|a| match &a.value {
                Expr::Name { name, .. } => {
                    let expr = args
                        .iter()
                        .chain(defaults)
                        .find(|&&(_, p)| &params[p].0 == name)
                        .map(|&(e, _)| e)?;
                    literal_value(expr)
                }
                other => literal_value(other),
            })
            .collect();
        Some(KernelCall {
            pos: call.pos,
            predicate: f,
            args: values?,
            written: written.to_string(),
            note: None,
        })
    }

    /// At the end of a body, where `e` is what it gives: every `ensures`
    /// must be proven of it.
    pub(super) fn ensure(&mut self, body: &mut Body<'a>, e: &Expr) {
        if body.skip_proofs || matches!(e, Expr::Hole { .. }) {
            return;
        }
        let Some(f) = body.f else {
            return;
        };
        if f.result_name.is_none() && gives_back(f) {
            return self.ensure_changed(body, f, e);
        }
        if let (Some((name, _)), Ty::Enum(enum_id, enum_args)) =
            (&f.result_name, body.gives.clone())
        {
            if body.gives == self.defs.bool_ty()
                && f.ensures.iter().all(|e| {
                    !matches!(e, Expr::Match(m) if matches!(m.form, Form::Match) && !is_order_comparison(m))
                })
            {
                return self.ensure_bool(body, f, e, name);
            }
            return self.ensure_enum(body, f, e, name, enum_id, &enum_args);
        }
        let (Some((name, _)), Ty::Int(t)) = (&f.result_name, body.gives.clone()) else {
            return;
        };
        if !Self::decided(body) {
            return;
        }
        let at = body.names.len();
        body.names.push((name.clone(), body.gives.clone()));
        let mut facts = std::mem::take(&mut body.facts);
        let mark = facts.mark();
        let mut builder = self.builder(body, &mut facts, true);
        let value = builder.lin(e).filter(|_| !builder.overflow);
        if let Some(value) = value {
            let id = facts.id(Key::Name(at, t.min(), t.max()));
            if let Some(same) = self.equal(body, &mut facts, id, &value) {
                facts.known.push(same);
            }
        }
        for ensured in &f.ensures {
            let said = self.said(body, &mut facts, ensured, true);
            let proved = said
                .as_ref()
                .is_some_and(|g| proves(&background(&facts, std::iter::once(g)), g));
            if !proved {
                let goal = written_contract(&|_| None, ensured);
                self.errors.push(
                    Error::new(
                        e.pos(),
                        format!(
                            "cannot prove that `{goal}`, which `{}` ensures, where `{name}` is `{}`",
                            f.name,
                            written_expr(e)
                        ),
                    )
                    .with_fix("state what is needed in a `requires`, or check it first with an `if`"),
                );
            }
        }
        facts.reset(&mark);
        body.facts = facts;
        body.names.pop();
    }
}

impl<'a> Checker<'a> {
    /// At the end of a body that gives back only the parameters it marks
    /// `mut`, where `e` gives them back: every `ensures` must be proven of
    /// what they hold, and of what they were given, as `old` names it.
    fn ensure_changed(&mut self, body: &mut Body<'a>, f: &'a Function, e: &Expr) {
        if body.skip_proofs || matches!(e, Expr::Hole { .. }) || !Self::decided(body) {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mark = facts.mark();
        for ensured in &f.ensures {
            let said = self.said(body, &mut facts, ensured, true);
            let proved = said
                .as_ref()
                .is_some_and(|g| proves(&background(&facts, std::iter::once(g)), g));
            if !proved {
                let goal = written_contract(&|_| None, ensured);
                self.errors.push(
                    Error::new(
                        e.pos(),
                        format!("cannot prove that `{goal}`, which `{}` ensures", f.name),
                    )
                    .with_fix(
                        "state what is needed in a `requires`, or check it first with an `if`",
                    ),
                );
            }
        }
        facts.reset(&mark);
        body.facts = facts;
    }

    /// At the end of a body that returns `bool`, proves every boolean `ensures`
    /// about the result name `name` against the returned expression `e`.
    fn ensure_bool(&mut self, body: &mut Body<'a>, f: &'a Function, e: &Expr, name: &str) {
        if body.skip_proofs || matches!(e, Expr::Hole { .. }) || !Self::decided(body) {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mark = facts.mark();
        // Translate `e` in the outer scope before pushing `name` so `name`
        // cannot shadow anything referenced in `e`.
        let t_said = self.said(body, &mut facts, e, true);
        let f_said = self.said(body, &mut facts, e, false);
        let t_exact = self.said_exact(body, &mut facts, e, true);
        let f_exact = self.said_exact(body, &mut facts, e, false);
        let at = body.names.len();
        body.names.push((name.to_string(), body.gives.clone()));
        // A local `mut` with the same name as the result must not hide `name`
        // from `said_exact` while proving `f.ensures`.
        let had_mut_result = body.vars.iter().any(|v| v == name);
        let saved_vars = had_mut_result.then(|| {
            let prev = body.vars.clone();
            body.vars.retain(|v| v != name);
            prev
        });
        let id = facts.id(Key::Name(at, 0, 1));
        for t in [t_said, t_exact].into_iter().flatten() {
            let fact = Formula::Or(vec![bool_atom(id, false), t]);
            if !facts.known.contains(&fact) {
                facts.known.push(fact);
            }
        }
        for fl in [f_said, f_exact].into_iter().flatten() {
            let fact = Formula::Or(vec![bool_atom(id, true), fl]);
            if !facts.known.contains(&fact) {
                facts.known.push(fact);
            }
        }
        for ensured in &f.ensures {
            // Goals MUST use `said_exact` only: `said` (`exact = false`) drops
            // unknown conjuncts, which is sound for assumptions but unsound for goals.
            let said = self.said_exact(body, &mut facts, ensured, true);
            let proved = said
                .as_ref()
                .is_some_and(|g| proves(&background(&facts, std::iter::once(g)), g));
            if !proved {
                let goal = written_contract(&|_| None, ensured);
                self.errors.push(
                    Error::new(
                        e.pos(),
                        format!(
                            "cannot prove that `{goal}`, which `{}` ensures, where `{name}` is `{}`",
                            f.name,
                            written_expr(e)
                        ),
                    )
                    .with_fix(
                        "state what is needed in a `requires`, or check it first with an `if`",
                    ),
                );
            }
        }
        facts.reset(&mark);
        body.facts = facts;
        body.names.pop();
        if let Some(prev) = saved_vars {
            body.vars = prev;
        }
    }

    /// At the end of a body that returns an enum, proves every `ensures match`
    /// about the result name against the returned case expression `e`.
    fn ensure_enum(
        &mut self,
        body: &mut Body<'a>,
        f: &'a Function,
        e: &Expr,
        res_name: &str,
        enum_id: usize,
        enum_args: &[Ty],
    ) {
        if body.skip_proofs || matches!(e, Expr::Hole { .. }) || !Self::decided(body) {
            return;
        }
        // Trusted std builtins (such as `__utf8`) supply their own postcondition.
        if super::of_std(f.pos) && matches!(e, Expr::Call(c) if c.callee.starts_with("__")) {
            return;
        }
        let constructed: Option<(&str, Option<&Expr>)> = match e {
            Expr::Case { name, payload, .. } => Some((name.as_str(), payload.as_deref())),
            Expr::Call(c)
                if c.through.is_none()
                    && c.args.len() <= 1
                    && c.args.iter().all(|a| a.name.is_none())
                    && let Some((q, pos)) = &c.qualifier
                    && !body.names.iter().any(|(n, _)| n == q)
                    && self.defs.enum_at(*pos, q) == Some(enum_id) =>
            {
                Some((c.callee.as_str(), c.args.first().map(|a| &a.value)))
            }
            Expr::Field { of, name, .. }
                if self.expr_type(addr(of.as_ref())).is_none()
                    && let Expr::Name { name: q, pos } = of.as_ref()
                    && !body.names.iter().any(|(n, _)| n == q)
                    && self.defs.enum_at(*pos, q) == Some(enum_id) =>
            {
                Some((name.as_str(), None))
            }
            _ => None,
        };
        let mut facts = std::mem::take(&mut body.facts);
        for ensured in &f.ensures {
            let proved = if let Expr::Match(m) = ensured
                && matches!(m.form, Form::Match)
                && matches!(&m.of, Expr::Name { name, .. } if name == res_name)
                && let Some((case_name, payload)) = constructed
                && let Some((arm, case_ty)) = m.arms.iter().find_map(|arm| match &arm.pattern {
                    Pattern::Case { name, .. } if name == case_name => {
                        let k = self.defs.file.enums[enum_id]
                            .cases
                            .iter()
                            .position(|c| c.name == case_name)?;
                        let held = self.defs.cases[enum_id][k]
                            .as_ref()
                            .map(|t| t.subst(enum_args));
                        Some((arm, held))
                    }
                    Pattern::Bind { .. } => Some((arm, None)),
                    _ => None,
                })
                && let [Stmt::Expr(arm_body)] = arm.body.as_slice()
            {
                let mark = facts.mark();
                let outer = body.names.len();
                let mut pairs: Vec<(&str, &Expr, Ty)> = Vec::new();
                let matched = match &arm.pattern {
                    Pattern::Case {
                        inner: Some(inner), ..
                    } => match (payload, case_ty) {
                        (Some(expr), Some(ty)) => match_pattern_expr(inner, expr, &ty, &mut pairs),
                        _ => false,
                    },
                    Pattern::Case { inner: None, .. } => true,
                    Pattern::Bind { name, .. } => {
                        if name != "_" {
                            body.names
                                .push((name.clone(), Ty::Enum(enum_id, enum_args.to_vec())));
                        }
                        true
                    }
                    _ => false,
                };
                let ok = if matched {
                    // Evaluate every payload expression in the outer scope before
                    // pushing any pattern bindings, so an earlier binder cannot
                    // shadow a local referenced in a later tuple element.
                    let bound: Vec<(&str, Ty, Option<Lin>)> = pairs
                        .into_iter()
                        .filter(|(pat_name, _, _)| *pat_name != "_")
                        .map(|(pat_name, val_expr, ty)| {
                            let val_lin = match &ty {
                                Ty::Int(_) => {
                                    let mut builder = self.builder(body, &mut facts, true);
                                    builder.lin(val_expr).filter(|_| !builder.overflow)
                                }
                                Ty::Text | Ty::List(_) | Ty::Slice(_) => {
                                    let mut builder = self.builder(body, &mut facts, true);
                                    builder.list_size(val_expr).filter(|_| !builder.overflow)
                                }
                                _ => None,
                            };
                            (pat_name, ty, val_lin)
                        })
                        .collect();
                    for (pat_name, ty, val_lin) in bound {
                        let at = body.names.len();
                        body.names.push((pat_name.to_string(), ty.clone()));
                        if let Some(val_lin) = val_lin {
                            let id = match &ty {
                                Ty::Int(t) => Some(facts.id(Key::Name(at, t.min(), t.max()))),
                                Ty::Text | Ty::List(_) | Ty::Slice(_) => {
                                    Some(facts.id(Key::Field(format!("{at}.size"), 0, MAX_SIZE)))
                                }
                                _ => None,
                            };
                            if let Some(id) = id
                                && let Some(same) = self.equal(body, &mut facts, id, &val_lin)
                            {
                                facts.known.push(same);
                            }
                        }
                    }
                    let said = self.said(body, &mut facts, arm_body, true);
                    said.as_ref()
                        .is_some_and(|g| proves(&background(&facts, std::iter::once(g)), g))
                } else {
                    false
                };
                body.names.truncate(outer);
                facts.reset(&mark);
                ok
            } else {
                false
            };
            if !proved {
                let goal = written_contract(&|_| None, ensured);
                self.errors.push(
                    Error::new(
                        e.pos(),
                        format!(
                            "cannot prove that `{goal}`, which `{}` ensures, where `{res_name}` is `{}`",
                            f.name,
                            written_expr(e)
                        ),
                    )
                    .with_fix("state what is needed in a `requires`, or check it first with an `if`"),
                );
            }
        }
        body.facts = facts;
    }

    /// Inside a `match` arm whose scrutinee `of` is a call (or immutable local
    /// holding a call) to a function with an `ensures match r { ... }`, adds
    /// the matched arm's postcondition to `body.facts.known`.
    pub(super) fn assume_match_ensures(
        &mut self,
        body: &mut Body<'a>,
        of: &Expr,
        arm_pat: &Pattern,
        outer: usize,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let info = match of {
            Expr::Call(call) => body.facts.enum_calls.get(&addr(call)).cloned(),
            Expr::Name { name, .. } => {
                if body.vars.contains(name) {
                    None
                } else {
                    body.names
                        .iter()
                        .rposition(|(n, _)| n == name)
                        .and_then(|at| {
                            body.facts
                                .enum_names
                                .iter()
                                .rfind(|(k, _)| *k == at)
                                .map(|(_, info)| info.clone())
                        })
                }
            }
            _ => None,
        };
        let Some(info) = info else {
            return;
        };
        let callee = &self.defs.file.functions[info.callee];
        let Some((res_name, _)) = &callee.result_name else {
            return;
        };
        let Pattern::Case {
            name: caller_case,
            inner: caller_inner,
            ..
        } = arm_pat
        else {
            return;
        };
        let mut facts = std::mem::take(&mut body.facts);
        for ensured in &callee.ensures {
            let Expr::Match(em) = ensured else {
                continue;
            };
            if !matches!(em.form, Form::Match)
                || !matches!(&em.of, Expr::Name { name, .. } if name == res_name)
            {
                continue;
            }
            let Some(em_arm) = em.arms.iter().find(|a| match &a.pattern {
                Pattern::Case { name, .. } => name == caller_case,
                Pattern::Bind { .. } => true,
                _ => false,
            }) else {
                continue;
            };
            let [Stmt::Expr(em_body)] = em_arm.body.as_slice() else {
                continue;
            };
            let mut subst = info.subst.clone();
            let mut bound = info.bound.clone();
            if let (
                Pattern::Case {
                    inner: Some(ens_inner),
                    ..
                },
                Some(caller_inner),
            ) = (&em_arm.pattern, caller_inner.as_deref())
            {
                let mut ens_tys = Vec::new();
                pattern_binds_ty(
                    self.defs,
                    &self.defs.signatures[info.callee].gives,
                    &em_arm.pattern,
                    &mut ens_tys,
                );
                for (ens_name, _) in &ens_tys {
                    bound.insert(ens_name.clone());
                }
                let mut pairs = Vec::new();
                match_pattern_pattern(ens_inner, caller_inner, &mut pairs);
                for (ens_name, caller_name) in pairs {
                    if ens_name == "_" {
                        continue;
                    }
                    if caller_name == "_" {
                        if let Some((_, ty)) = ens_tys.iter().find(|(n, _)| n == ens_name) {
                            match ty {
                                Ty::Int(t) => {
                                    facts.fresh += 1;
                                    let id = facts.id(Key::Fresh(facts.fresh, t.min(), t.max()));
                                    subst.insert(ens_name.to_string(), variable(id));
                                }
                                Ty::Text | Ty::List(_) | Ty::Slice(_) => {
                                    facts.fresh += 1;
                                    let id = facts.id(Key::Fresh(facts.fresh, 0, MAX_SIZE));
                                    subst.insert(format!("{ens_name}.size"), variable(id));
                                }
                                _ => {}
                            }
                        }
                        continue;
                    }
                    let Some(caller_at) =
                        (outer..body.names.len()).find(|&at| body.names[at].0 == caller_name)
                    else {
                        continue;
                    };
                    match &body.names[caller_at].1 {
                        Ty::Int(t) => {
                            let id = facts.id(Key::Name(caller_at, t.min(), t.max()));
                            subst.insert(ens_name.to_string(), variable(id));
                        }
                        Ty::Text | Ty::List(_) | Ty::Slice(_) => {
                            let id = facts.id(Key::Field(format!("{caller_at}.size"), 0, MAX_SIZE));
                            subst.insert(format!("{ens_name}.size"), variable(id));
                        }
                        _ => {}
                    }
                }
            }
            facts.subst = Some(subst);
            facts.subst_bound = Some(bound);
            if let Some(said) = self.said(body, &mut facts, em_body, true) {
                facts.known.push(said);
            }
            facts.subst = None;
            facts.subst_bound = None;
        }
        body.facts = facts;
    }

    /// The `arith` formula known to hold when `expr` (of `Result` type)
    /// evaluates to `.ok(...)`.
    pub(super) fn ok_formula_of(&self, body: &Body<'a>, expr: &Expr) -> Option<Formula> {
        match expr {
            Expr::Match(m) => body.facts.ok_matches.get(&addr(m.as_ref())).cloned(),
            Expr::Call(c) => body.facts.ok_calls.get(&addr(c)).cloned(),
            Expr::Name { name, .. } => {
                if body.vars.contains(name) {
                    None
                } else {
                    body.names
                        .iter()
                        .rposition(|(n, _)| n == name)
                        .and_then(|at| {
                            body.facts
                                .ok_names
                                .iter()
                                .rfind(|(k, _)| *k == at)
                                .map(|(_, f)| f.clone())
                        })
                }
            }
            _ => None,
        }
    }

    /// Whether evaluating `expr` can mutate any `mut` variable in scope
    /// (through assignments, destructuring assignments, or `mut` call
    /// arguments inside any nested block or sub-expression).
    fn expr_mutates_var(&self, body: &Body<'a>, expr: &Expr) -> bool {
        let mut found = Vec::new();
        blocks(expr, &mut found);
        if !self.mutated_vars(body, &found).is_empty() {
            return true;
        }
        exprs([expr]).into_iter().any(|sub| {
            matches!(
                sub,
                Expr::Call(call) if call.args.iter().any(|arg| arg.mutable.is_some())
            )
        })
    }

    /// Before `std.test.expect { P }` is spliced by `code`, records `P` as the
    /// `.ok(...)` formula of the call so pre-splice `arith` checking accepts
    /// code that relies on `try expect { P }` (or a `match` `.ok` arm).
    pub(super) fn record_expect_call_ok_fact(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        callee: usize,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let func = &self.defs.file.functions[callee];
        if func.name != "expect" {
            return;
        }
        let in_std_test = self
            .defs
            .resolution
            .modules
            .get(&module_of(func.pos))
            .is_some_and(|m| m.name == "std.test");
        if !in_std_test {
            return;
        }
        let [arg] = call.args.as_slice() else {
            return;
        };
        let Expr::Lambda(l) = &arg.value else {
            return;
        };
        if !l.params.is_empty() {
            return;
        }
        let [Stmt::Expr(pred)] = l.body.as_slice() else {
            return;
        };
        if self.expr_mutates_var(body, pred) {
            body.facts.ok_calls.remove(&addr(call));
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let formula = self.said(body, &mut facts, pred, true);
        body.facts = facts;
        if let Some(f) = formula {
            body.facts.ok_calls.insert(addr(call), f);
        } else {
            body.facts.ok_calls.remove(&addr(call));
        }
    }

    /// For an `if cond { .ok(...) } else { .err(...) }` (or the symmetric
    /// `else { .ok(...) }` form), returns the `arith` formula that holds when
    /// the expression produces `.ok(...)`.
    pub(super) fn if_ok_formula(
        &mut self,
        body: &mut Body<'a>,
        m: &Match,
        otherwise: bool,
    ) -> Option<Formula> {
        if !otherwise
            || m.arms.len() != 2
            || !Self::decided(body)
            || body.contract
            || body.skip_proofs
            || self.expr_mutates_var(body, &m.of)
        {
            return None;
        }
        let is_case = |stmts: &[Stmt], case_name: &str| matches!(stmts, [Stmt::Expr(Expr::Case { name, .. })] if name == case_name);
        let holds = if is_case(&m.arms[0].body, "ok") && is_case(&m.arms[1].body, "err") {
            true
        } else if is_case(&m.arms[0].body, "err") && is_case(&m.arms[1].body, "ok") {
            false
        } else {
            return None;
        };
        let mut facts = std::mem::take(&mut body.facts);
        let formula = self.said(body, &mut facts, &m.of, holds);
        body.facts = facts;
        formula
    }

    /// For a single-arm `match` block (such as an expanded `expect { ... }`
    /// `code` splice) whose tail expression carries a `Result` `.ok(...)`
    /// formula, combines that formula with the arm's unconditional facts and
    /// renames arm-local variables to fresh variables so it remains valid after
    /// the arm's scope ends.
    pub(super) fn block_ok_formula(
        &mut self,
        body: &mut Body<'a>,
        tail: &Expr,
        mark: &Mark,
        outer: usize,
    ) -> Option<Formula> {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return None;
        }
        let ok_f = self.ok_formula_of(body, tail)?;
        let mut list = body.facts.known[mark.known..].to_vec();
        let ok_idx = list.len();
        list.push(ok_f);
        let mut gone: HashMap<usize, Option<usize>> = HashMap::new();
        let mut kept = Vec::new();
        for (idx, f) in list.into_iter().enumerate() {
            let mut ids = Vec::new();
            collect(&f, &mut ids);
            ids.sort_unstable();
            ids.dedup();
            ids.retain(|&i| is_local(&body.facts.keys, i, outer));
            let mut f = Some(f);
            for i in ids {
                let to = *gone.entry(i).or_insert_with(|| match body.facts.keys[i] {
                    Key::Name(_, lo, hi) | Key::Field(_, lo, hi) => {
                        body.facts.fresh += 1;
                        Some(body.facts.id(Key::Fresh(body.facts.fresh, lo, hi)))
                    }
                    _ => None,
                });
                f = f.zip(to).map(|(g, to)| renamed(&g, i, to));
            }
            match f {
                Some(g) => kept.push(g),
                None if idx == ok_idx => return None,
                None => {}
            }
        }
        match kept.len() {
            0 => None,
            1 => kept.into_iter().next(),
            _ => Some(Formula::And(kept)),
        }
    }

    /// Records the `.ok(...)` formula of a `Match` or `if` expression once its
    /// result type is confirmed to be `Result`.
    pub(super) fn record_ok_match(
        &mut self,
        body: &mut Body<'a>,
        m: &Match,
        ty: &Ty,
        formula: Option<Formula>,
    ) {
        if let Some(f) = formula
            && matches!(ty, Ty::Enum(e, _) if *e == self.defs.result)
        {
            body.facts.ok_matches.insert(addr(m), f);
        } else {
            body.facts.ok_matches.remove(&addr(m));
        }
    }

    /// Inside the `.go(...)` arm of `try`/`??` on a `Result`, or the `.ok(...)`
    /// arm of a `match` on a `Result`, assumes the `.ok(...)` `arith` formula
    /// carried by the scrutinee (e.g. from `expect { P }`).
    pub(super) fn assume_ok_fact(
        &mut self,
        body: &mut Body<'a>,
        m: &Match,
        arm_pat: &Pattern,
        of_ty: &Ty,
    ) {
        if !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let Pattern::Case { name, .. } = arm_pat else {
            return;
        };
        let formula = match m.form {
            Form::Try | Form::Fallback if name == "go" => {
                if let Expr::Call(split_call) = &m.of
                    && let [arg] = split_call.args.as_slice()
                    && matches!(
                        self.types.get(&addr(&arg.value)),
                        Some(Ty::Enum(e, _)) if *e == self.defs.result
                    )
                {
                    self.ok_formula_of(body, &arg.value)
                } else {
                    None
                }
            }
            Form::Match if name == "ok" => {
                if matches!(of_ty, Ty::Enum(e, _) if *e == self.defs.result) {
                    self.ok_formula_of(body, &m.of)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(f) = formula {
            let mut facts = std::mem::take(&mut body.facts);
            facts.narrow_from_formula(body, &f);
            facts.known.push(f);
            body.facts = facts;
        }
    }
}

/// Collects `(name, ty)` bindings introduced by `pat` when matching a value of `ty`.
fn pattern_binds_ty(defs: &super::Defs, ty: &Ty, pat: &Pattern, out: &mut Vec<(String, Ty)>) {
    match pat {
        Pattern::Bind { name, .. } if name != "_" => out.push((name.clone(), ty.clone())),
        Pattern::Case {
            name,
            inner: Some(inner),
            ..
        } => {
            if let Ty::Enum(e, args) = ty
                && let Some(k) = defs.file.enums[*e]
                    .cases
                    .iter()
                    .position(|c| c.name == *name)
                && let Some(held) = &defs.cases[*e][k]
            {
                pattern_binds_ty(defs, &held.subst(args), inner, out);
            }
        }
        Pattern::Tuple { items, .. } => {
            if let Ty::Tuple(tys) = ty {
                for (p, t) in items.iter().zip(tys) {
                    pattern_binds_ty(defs, t, p, out);
                }
            }
        }
        _ => {}
    }
}

/// Pairs pattern bindings in `pat` against value expressions in `expr` with `ty`.
/// Returns `false` if `pat` does not structurally match `expr`.
fn match_pattern_expr<'p>(
    pat: &'p Pattern,
    expr: &'p Expr,
    ty: &Ty,
    out: &mut Vec<(&'p str, &'p Expr, Ty)>,
) -> bool {
    match pat {
        Pattern::Bind { name, .. } => {
            out.push((name.as_str(), expr, ty.clone()));
            true
        }
        Pattern::Tuple { items, .. } => {
            if let (Expr::Tuple { items: exprs, .. }, Ty::Tuple(tys)) = (expr, ty)
                && items.len() == exprs.len()
                && items.len() == tys.len()
            {
                items
                    .iter()
                    .zip(exprs)
                    .zip(tys)
                    .all(|((p, e), t)| match_pattern_expr(p, e, t, out))
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Pairs binding names in an `ensures` arm pattern with those in a caller's `match` arm pattern.
fn match_pattern_pattern<'p>(
    ens_pat: &'p Pattern,
    caller_pat: &'p Pattern,
    out: &mut Vec<(&'p str, &'p str)>,
) {
    match (ens_pat, caller_pat) {
        (Pattern::Bind { name: a, .. }, Pattern::Bind { name: b, .. }) => {
            out.push((a.as_str(), b.as_str()));
        }
        (Pattern::Tuple { items: a, .. }, Pattern::Tuple { items: b, .. }) => {
            for (pa, pb) in a.iter().zip(b) {
                match_pattern_pattern(pa, pb, out);
            }
        }
        _ => {}
    }
}

fn named(kind: &str, op: ArithOp) -> String {
    let op = match op {
        ArithOp::Add => "add",
        ArithOp::Sub => "sub",
        ArithOp::Mul => "mul",
        ArithOp::Div => "div",
        ArithOp::Rem => "rem",
        ArithOp::Pow => "pow",
    };
    format!("{kind}_{op}")
}

fn collect(f: &Formula, out: &mut Vec<usize>) {
    match f {
        Formula::Ge(l) => out.extend(l.terms.keys().copied()),
        Formula::And(items) | Formula::Or(items) => {
            for item in items {
                collect(item, out);
            }
        }
    }
}

/// What one way through an `if` or a `match` leaves known.
pub(super) struct Path {
    facts: Vec<Formula>,
    held: Vec<(usize, Option<Lin>)>,
    /// Version at the end of the arm for each assigned `List`/`Slice`/`Text` `mut`.
    versions: Vec<(usize, usize)>,
    /// Path-sensitive narrowed ranges learned during the arm.
    narrowed: Vec<(usize, Option<Int>)>,
}

/// Whether a block never reaches its end, because it ends with a `break` or
/// a `return`, or with an `if` with an `else`, or a `match`, each of whose
/// blocks does.
pub(super) fn ends_in_exit(stmts: &[Stmt]) -> bool {
    match stmts.last() {
        Some(Stmt::Expr(Expr::Break { .. } | Expr::Return { .. })) => true,
        Some(Stmt::Expr(Expr::Match(m))) => match m.form {
            Form::If { otherwise } => otherwise && m.arms.iter().all(|a| ends_in_exit(&a.body)),
            Form::Match | Form::Fallback => m.arms.iter().all(|a| ends_in_exit(&a.body)),
            _ => false,
        },
        _ => false,
    }
}

/// The formula with the variable `from` as the variable `to`.
fn renamed(f: &Formula, from: usize, to: usize) -> Formula {
    match f {
        Formula::Ge(l) => {
            let mut l = l.clone();
            if let Some(k) = l.terms.remove(&from) {
                *l.terms.entry(to).or_insert(0) += k;
            }
            Formula::Ge(l)
        }
        Formula::And(items) => Formula::And(items.iter().map(|f| renamed(f, from, to)).collect()),
        Formula::Or(items) => Formula::Or(items.iter().map(|f| renamed(f, from, to)).collect()),
    }
}

/// Whether a `break` in the statements ends the loop they are the body of:
/// one in a loop or a lambda inside them ends that one.
fn has_break(stmts: &[Stmt]) -> bool {
    fn breaks(e: &Expr) -> bool {
        match e {
            Expr::Break { .. } => true,
            Expr::Loop(_) | Expr::For(_) | Expr::Lambda(_) => false,
            _ => {
                let mut inside = Vec::new();
                super::blocks(e, &mut inside);
                inside.into_iter().any(has_break)
            }
        }
    }
    super::values(stmts).any(breaks)
}

/// Whether the variable `id` stands for a value of a name, or of a field of
/// one, that is defined at or after the place `outer` among the names, and is
/// gone once the block it is in ends.
fn is_local(keys: &[Key], id: usize, outer: usize) -> bool {
    match &keys[id] {
        Key::Name(at, ..) => *at >= outer,
        Key::Field(path, ..) => path
            .split(['.', '@'])
            .next()
            .and_then(|a| a.parse::<usize>().ok())
            .is_none_or(|a| a >= outer),
        Key::Product(text) => {
            let mut rest = text.as_str();
            while let Some(at) = rest.find('v') {
                rest = &rest[at + 1..];
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                if let Ok(inner) = digits.parse::<usize>()
                    && inner != id
                    && is_local(keys, inner, outer)
                {
                    return true;
                }
            }
            false
        }
        Key::Fresh(..) | Key::Call(..) => false,
        Key::Atom(_) => true,
    }
}

impl<'a> Checker<'a> {
    /// The `mut`s, by their place among the names, that the blocks assign,
    /// however deep. Element assignments (`xs[i] = e` and `v.f[i] = e`) are
    /// excluded because they write in place and never change a list's size or
    /// any struct field.
    pub(super) fn assigned_vars(&self, body: &Body<'a>, blocks: &[&[Stmt]]) -> Vec<usize> {
        self.written_vars(body, blocks, false)
    }

    /// The `mut`s, by their place among the names, that the blocks write to,
    /// including element assignments (`xs[i] = e` and `v.f[i] = e`).
    pub(super) fn mutated_vars(&self, body: &Body<'a>, blocks: &[&[Stmt]]) -> Vec<usize> {
        self.written_vars(body, blocks, true)
    }

    fn written_vars(
        &self,
        body: &Body<'a>,
        blocks: &[&[Stmt]],
        include_elements: bool,
    ) -> Vec<usize> {
        let mut names: Vec<&str> = Vec::new();
        for block in blocks {
            for stmt in statements(block) {
                match stmt {
                    Stmt::Define { name, .. } => names.push(name),
                    Stmt::Assign { name, at, .. } if include_elements || at.is_none() => {
                        names.push(name);
                    }
                    Stmt::Assign { .. } => {}
                    Stmt::Destructure { pattern, .. } => {
                        names.extend(pattern_names(pattern).into_iter().map(|(n, _)| n));
                    }
                    Stmt::Expr(_) => {}
                }
            }
        }
        let mut places: Vec<usize> = names
            .into_iter()
            .filter(|n| body.vars.iter().any(|v| v == n))
            .filter_map(|n| body.names.iter().rposition(|(m, _)| m == n))
            .collect();
        places.sort_unstable();
        places.dedup();
        places
    }

    /// A round of a loop begins: each `mut` the loop assigns holds what it
    /// held when the round began, which is nothing but the range of its type.
    pub(super) fn begin_round(&mut self, body: &mut Body<'a>, assigned: &[usize]) {
        if !Self::decided(body) {
            return;
        }
        for &at in assigned {
            body.facts.bump(at);
            let Ty::Int(t) = body.names[at].1 else {
                continue;
            };
            let held = body.facts.fresh_int(t);
            body.facts.held.push((at, held));
        }
    }

    /// Gives the counter at `at`, which an invariant names, a number of its
    /// own, wide enough to hold the one after the greatest the counter has.
    /// Gives the variable of the counter, that of the new number, and the
    /// type to put back.
    fn another_number(
        &mut self,
        body: &mut Body<'a>,
        facts: &mut Facts,
        at: usize,
    ) -> Option<(usize, usize, Ty)> {
        let Ty::Int(t) = body.names[at].1.clone() else {
            return None;
        };
        let wide = Int::between(-(1i128 << 100), 1i128 << 100)?;
        let real = facts.id(Key::Name(at, t.min(), t.max()));
        let own = facts.id(Key::Name(at, wide.min(), wide.max()));
        let held = std::mem::replace(&mut body.names[at].1, Ty::Int(wide));
        Some((real, own, held))
    }

    /// What each invariant of `l` says, where the names are as they are now.
    /// None for one that `arith` does not read.
    fn read_invariants(
        &mut self,
        body: &mut Body<'a>,
        facts: &mut Facts,
        l: &Loop,
    ) -> Vec<Option<Formula>> {
        l.invariants
            .iter()
            .map(|e| self.said(body, facts, e, true))
            .collect()
    }

    /// Reports each invariant of `l` that `arith` cannot prove from the facts
    /// it has, at the invariant or at `pos`.
    fn refuse_unproven(
        &mut self,
        facts: &Facts,
        l: &Loop,
        said: Vec<Option<Formula>>,
        when: &str,
        pos: Option<Pos>,
    ) {
        for (e, goal) in l.invariants.iter().zip(said) {
            let used = background(facts, goal.iter());
            if goal.as_ref().is_some_and(|g| proves(&used, g)) {
                continue;
            }
            self.errors.push(
                Error::new(
                    pos.unwrap_or_else(|| e.pos()),
                    format!(
                        "cannot prove that the invariant `{}` holds {when}",
                        written_contract(&|_| None, e)
                    ),
                )
                .with_fix(
                    "state an invariant that holds at the start and that each pass keeps, \
                     or give `arith` the facts it needs with an `if` or a `requires`",
                ),
            );
        }
    }

    /// Before the first pass of a `loop` that has invariants, with the counter
    /// of a range, if it has one, the last name: `arith` must prove that each
    /// invariant holds, with the counter as the first end of the range.
    pub(super) fn invariants_before(&mut self, body: &mut Body<'a>, l: &Loop, r: Option<&Range>) {
        if l.invariants.is_empty() || !Self::decided(body) || body.contract || body.skip_proofs {
            return;
        }
        let mark = body.facts.mark();
        let mut facts = std::mem::take(&mut body.facts);
        let mut held = None;
        let mut when = "before the first pass".to_string();
        let ready = match r {
            None => true,
            Some(r) => {
                let at = body.names.len() - 1;
                when = format!(
                    "before the first pass, where `{}` is `{}`",
                    r.name,
                    written_expr(&r.from)
                );
                match self.another_number(body, &mut facts, at) {
                    Some((_, own, was)) => {
                        held = Some((at, was));
                        let from = {
                            let mut builder = self.builder(body, &mut facts, false);
                            let from = builder.lin(&r.from);
                            if builder.overflow { None } else { from }
                        };
                        match from.and_then(|from| self.equal(body, &mut facts, own, &from)) {
                            Some(tie) => {
                                facts.known.push(tie);
                                true
                            }
                            None => false,
                        }
                    }
                    None => false,
                }
            }
        };
        if ready {
            let said = self.read_invariants(body, &mut facts, l);
            self.refuse_unproven(&facts, l, said, &when, None);
        }
        if let Some((at, was)) = held {
            body.names[at].1 = was;
        }
        facts.reset(&mark);
        body.facts = facts;
    }

    /// Notes that each invariant of `l` holds at the start of a pass, where
    /// the vars the loop assigns hold what they held when it began.
    pub(super) fn assume_invariants(&mut self, body: &mut Body<'a>, l: &Loop) {
        if l.invariants.is_empty() || !Self::decided(body) {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        for said in self
            .read_invariants(body, &mut facts, l)
            .into_iter()
            .flatten()
        {
            facts.known.push(said);
        }
        body.facts = facts;
    }

    /// At the end of a pass of a `loop` that has invariants, which the next
    /// pass starts with: `arith` must prove that each holds, with the counter
    /// of a range, if it has one, as one more than it is, from the facts of
    /// the start of the pass.
    pub(super) fn invariants_after_pass(
        &mut self,
        body: &mut Body<'a>,
        l: &Loop,
        r: Option<&Range>,
    ) {
        if l.invariants.is_empty()
            || !Self::decided(body)
            || body.contract
            || body.skip_proofs
            || ends_in_exit(&l.body)
        {
            return;
        }
        let mark = body.facts.mark();
        let mut facts = std::mem::take(&mut body.facts);
        let mut held = None;
        let mut when = "after a pass".to_string();
        let ready = match r {
            None => true,
            Some(r) => {
                when = format!("after a pass, where `{}` is one more", r.name);
                match body.names.iter().rposition(|(n, _)| n == &r.name) {
                    Some(at) => match self.another_number(body, &mut facts, at) {
                        Some((real, own, was)) => {
                            held = Some((at, was));
                            let mut next = Lin {
                                terms: BTreeMap::from([(real, 1)]),
                                constant: 1,
                            };
                            next.constant = 1;
                            match self.equal(body, &mut facts, own, &next) {
                                Some(tie) => {
                                    facts.known.push(tie);
                                    true
                                }
                                None => false,
                            }
                        }
                        None => false,
                    },
                    None => false,
                }
            }
        };
        if ready {
            let said = self.read_invariants(body, &mut facts, l);
            self.refuse_unproven(&facts, l, said, &when, Some(l.end));
        }
        if let Some((at, was)) = held {
            body.names[at].1 = was;
        }
        facts.reset(&mark);
        body.facts = facts;
    }

    /// After a `loop` that has invariants and that no `break` ends, which has
    /// run every pass: each invariant holds, with the counter of a range, if
    /// it has one, as the greater of its two ends. The vars the loop assigned
    /// are each one value now, which the invariants say something of.
    pub(super) fn invariants_after_loop(
        &mut self,
        body: &mut Body<'a>,
        l: &Loop,
        r: Option<&Range>,
        assigned: &[usize],
    ) {
        if l.invariants.is_empty() || !Self::decided(body) || has_break(&l.body) {
            return;
        }
        for &at in assigned {
            let Ty::Int(t) = &body.names[at].1 else {
                continue;
            };
            body.facts.fresh += 1;
            let key = Key::Fresh(body.facts.fresh, t.min(), t.max());
            let id = body.facts.id(key);
            let held = Lin {
                terms: BTreeMap::from([(id, 1)]),
                constant: 0,
            };
            body.facts.held.push((at, Some(held)));
        }
        let mut facts = std::mem::take(&mut body.facts);
        let Some(r) = r else {
            for said in self
                .read_invariants(body, &mut facts, l)
                .into_iter()
                .flatten()
            {
                facts.known.push(said);
            }
            body.facts = facts;
            return;
        };
        let Some(wide) = Int::between(-(1i128 << 100), 1i128 << 100) else {
            body.facts = facts;
            return;
        };
        let at = body.names.len();
        body.names.push((r.name.clone(), Ty::Int(wide)));
        let id = facts.id(Key::Name(at, wide.min(), wide.max()));
        let own = Lin {
            terms: BTreeMap::from([(id, 1)]),
            constant: 0,
        };
        let (from, to) = {
            let mut builder = self.builder(body, &mut facts, false);
            let (from, to) = (builder.lin(&r.from), builder.lin(&r.to));
            if builder.overflow {
                (None, None)
            } else {
                (from, to)
            }
        };
        if let (Some(from), Some(to)) = (from, to)
            && let (Some(over_from), Some(over_to), Some(is_from), Some(is_to)) = (
                self.sum(body, &mut facts, &own, &from, 0),
                self.sum(body, &mut facts, &own, &to, 0),
                self.equal(body, &mut facts, id, &from),
                self.equal(body, &mut facts, id, &to),
            )
        {
            // The number is a variable of its own from here on, and not the
            // variable of the name that is gone.
            facts.fresh += 1;
            let key = Key::Fresh(facts.fresh, wide.min(), wide.max());
            let number = facts.id(key);
            let said = self.read_invariants(body, &mut facts, l);
            let ties = [over_from, over_to, Formula::Or(vec![is_from, is_to])];
            for f in said.into_iter().flatten().chain(ties) {
                facts.known.push(renamed(&f, id, number));
            }
        }
        body.names.pop();
        body.facts = facts;
    }

    /// The `mut`s that are tracked, among `assigned`, are no longer known.
    /// A `mut` of a whole number is given a fresh variable of its type's range
    /// so facts learned about it afterwards (such as an `if` condition) hold
    /// until it is next assigned.
    pub(super) fn forget(&mut self, body: &mut Body<'a>, assigned: &[usize]) {
        let decided = Self::decided(body);
        for &at in assigned {
            body.facts.bump(at);
            if decided && let Some((_, Ty::Int(t))) = body.names.get(at) {
                let held = body.facts.fresh_int(*t);
                body.facts.held.push((at, held));
            } else if body.facts.holds(at).is_some() {
                body.facts.held.push((at, None));
            }
        }
    }

    /// Every `mut` is no longer known. Outer `mut`s entering a lambda are
    /// cleared to `None` (not a fresh variable) because sibling lambdas or
    /// effect handlers may mutate them across calls.
    pub(super) fn forget_all(&mut self, body: &mut Body<'a>) {
        let mut tracked: Vec<usize> = body.facts.held.iter().map(|(at, _)| *at).collect();
        tracked.extend(
            body.vars
                .iter()
                .filter_map(|v| body.names.iter().rposition(|(n, _)| n == v)),
        );
        tracked.sort_unstable();
        tracked.dedup();
        for at in tracked {
            body.facts.bump(at);
            if body.facts.holds(at).is_some() {
                body.facts.held.push((at, None));
            }
        }
    }

    /// The sum `value` stands for, with every part it knows nothing of a
    /// variable of its own, or none when a number grew too large.
    fn value_of(&mut self, body: &mut Body<'a>, value: &Expr) -> Option<Lin> {
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let sum = builder.lin(value).filter(|_| !builder.overflow);
        body.facts = facts;
        sum
    }

    /// The `mut` at `at`, tracked, is given `value`.
    pub(super) fn assign(&mut self, body: &mut Body<'a>, at: usize, value: &Expr) {
        if !Self::decided(body) {
            return;
        }
        match body.names[at].1 {
            Ty::Int(t) => {
                let eff = self.effective_range(body, value, t);
                let narrowed = (eff != t && t.holds(eff)).then_some(eff);
                let sum = self
                    .value_of(body, value)
                    .or_else(|| body.facts.fresh_int(t));
                body.facts.held.push((at, sum));
                if narrowed.is_some()
                    || (!body.facts.narrowed.is_empty() && body.facts.narrowed_range(at).is_some())
                {
                    body.facts.narrowed.push((at, narrowed));
                }
            }
            Ty::List(_) | Ty::Slice(_) | Ty::Text => self.give_list(body, at, value),
            _ => body.facts.bump(at),
        }
    }

    /// A field of the `mut` at `at` is given `value`, where `fields` are the
    /// fields written after the name and `field` is the type of the one
    /// assigned, when it is not an item of an array. Nothing known of its
    /// fields before is known after, but that a field that is a whole number
    /// holds `value`.
    pub(super) fn assign_field(
        &mut self,
        body: &mut Body<'a>,
        at: usize,
        fields: &[(String, Pos)],
        (field, value): (Option<&Ty>, &Expr),
    ) {
        if !Self::decided(body) {
            return;
        }
        let held = match field {
            Some(Ty::Int(t)) if !fields.is_empty() => self.value_of(body, value).map(|v| (*t, v)),
            _ => None,
        };
        body.facts.bump(at);
        let Some((t, value)) = held else {
            return;
        };
        let names: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
        let path = format!("{}.{}", root(body, &body.facts, at), names.join("."));
        let mut facts = std::mem::take(&mut body.facts);
        let id = facts.id(Key::Field(path, t.min(), t.max()));
        if let Some(same) = self.equal(body, &mut facts, id, &value) {
            facts.known.push(same);
        }
        body.facts = facts;
    }

    /// Each parameter marked `mut` that is a whole number is a `mut` that
    /// starts as what the caller passes.
    pub(super) fn hold_changed(&mut self, body: &mut Body<'a>, f: &Function) {
        if !Self::decided(body) {
            return;
        }
        for (at, p) in f.params.iter().enumerate() {
            if let (true, Some((_, Ty::Int(t)))) = (p.mutable, body.names.get(at)) {
                let id = body.facts.id(Key::Name(at, t.min(), t.max()));
                let held = Lin {
                    terms: BTreeMap::from([(id, 1)]),
                    constant: 0,
                };
                body.facts.held.push((at, Some(held)));
            }
        }
    }

    /// The `mut` defined last is given `value`.
    pub(super) fn track_var(&mut self, body: &mut Body<'a>, value: &Expr) {
        if !Self::decided(body) || body.contract {
            return;
        }
        let at = body.names.len() - 1;
        let t = match body.names[at].1 {
            Ty::Int(t) => t,
            Ty::List(_) | Ty::Slice(_) | Ty::Text => return self.give_list(body, at, value),
            _ => return body.facts.bump(at),
        };
        let eff = self.effective_range(body, value, t);
        let narrowed = (eff != t && t.holds(eff)).then_some(eff);
        let sum = self
            .value_of(body, value)
            .or_else(|| body.facts.fresh_int(t));
        body.facts.held.push((at, sum));
        if narrowed.is_some() {
            body.facts.narrowed.push((at, narrowed));
        }
    }

    /// What an arm of an `if` or a `match` leaves known at its end, where
    /// `mark` is how much was known before it, and `assigned` is what the
    /// arms assign.
    pub(super) fn leave_arm(&self, body: &Body<'a>, mark: &Mark, assigned: &[usize]) -> Path {
        Path {
            facts: body.facts.known[mark.known..].to_vec(),
            held: assigned
                .iter()
                .filter_map(|&at| body.facts.holds(at).map(|v| (at, v.clone())))
                .collect(),
            versions: assigned
                .iter()
                .filter(|&&at| matches!(body.names[at].1, Ty::List(_) | Ty::Slice(_) | Ty::Text))
                .map(|&at| (at, body.facts.versions.get(&at).copied().unwrap_or(0)))
                .collect(),
            narrowed: if body.facts.narrowed.len() == mark.narrowed {
                Vec::new()
            } else {
                body.facts.narrowed[mark.narrowed..].to_vec()
            },
        }
    }

    /// After an `if` or a `match`, whose arms that reach their end left the
    /// `paths`, and whose names began at `outer`: what is so is what is so of
    /// one of the paths. `excluded` is whether an arm never reaches its end.
    pub(super) fn join(
        &mut self,
        body: &mut Body<'a>,
        outer: usize,
        paths: Vec<Path>,
        assigned: &[usize],
        excluded: bool,
    ) {
        if !Self::decided(body) {
            return;
        }
        for &at in assigned {
            body.facts.bump(at);
        }
        if paths.is_empty() {
            return;
        }
        let mut facts = std::mem::take(&mut body.facts);
        if paths.len() == 1 {
            if !paths[0].narrowed.is_empty() {
                let mut seen = HashSet::new();
                for &(at, range) in paths[0].narrowed.iter().rev() {
                    if at < outer
                        && !assigned.contains(&at)
                        && seen.insert(at)
                        && (range.is_some()
                            || (!facts.narrowed.is_empty() && facts.narrowed_range(at).is_some()))
                    {
                        facts.narrowed.push((at, range));
                    }
                }
            }
        } else if !paths[0].narrowed.is_empty() {
            let mut seen = HashSet::new();
            for &(at, _) in paths[0].narrowed.iter().rev() {
                if at >= outer || assigned.contains(&at) || !seen.insert(at) {
                    continue;
                }
                let mut joined: Option<Int> = None;
                let mut all_narrow = true;
                for path in &paths {
                    let Some(r) = path
                        .narrowed
                        .iter()
                        .rev()
                        .find(|(k, _)| *k == at)
                        .and_then(|(_, r)| *r)
                    else {
                        all_narrow = false;
                        break;
                    };
                    joined = match joined {
                        Some(prev) => prev.hull(r),
                        None => Some(r),
                    };
                    if joined.is_none() {
                        all_narrow = false;
                        break;
                    }
                }
                if all_narrow
                    && let Some(hull) = joined
                    && let Ty::Int(declared) = body.names[at].1
                {
                    let current = facts.narrowed_range(at).unwrap_or(declared);
                    if hull != current && current.holds(hull) {
                        facts.narrowed.push((at, Some(hull)));
                    }
                }
            }
        }
        let mut ands: Vec<Vec<Formula>> = paths.iter().map(|p| p.facts.clone()).collect();
        let mut changed = excluded;
        for &at in assigned {
            if excluded && matches!(body.names[at].1, Ty::List(_) | Ty::Slice(_) | Ty::Text) {
                let after_v = facts.versions.get(&at).copied().unwrap_or(0);
                let after_id = facts.id(Key::Field(format!("{at}@{after_v}.size"), 0, MAX_SIZE));
                let mut linked = false;
                for (and, path) in ands.iter_mut().zip(&paths) {
                    if let Some(&(_, arm_v)) = path.versions.iter().find(|(k, _)| *k == at) {
                        let arm_id =
                            facts.id(Key::Field(format!("{at}@{arm_v}.size"), 0, MAX_SIZE));
                        let arm_lin = variable(arm_id);
                        if let Some(same) = self.equal(body, &mut facts, after_id, &arm_lin) {
                            and.push(same);
                            linked = true;
                        }
                    }
                }
                if linked {
                    changed = true;
                }
                continue;
            }
            let Ty::Int(t) = body.names[at].1 else {
                continue;
            };
            let before = facts.holds(at).cloned().unwrap_or(None);
            let values: Vec<Option<Lin>> = paths
                .iter()
                .map(
                    |p| match p.held.iter().find(|(k, _)| *k == at).map(|(_, v)| v) {
                        Some(v) => v.clone(),
                        None => before.clone(),
                    },
                )
                .collect();
            if values.iter().all(|v| *v == before) {
                continue;
            }
            changed = true;
            if values.iter().any(Option::is_none) {
                let held = facts.fresh_int(t);
                facts.held.push((at, held));
                continue;
            }
            facts.fresh += 1;
            let id = facts.id(Key::Fresh(facts.fresh, t.min(), t.max()));
            for (and, value) in ands.iter_mut().zip(&values) {
                let value = value.as_ref().expect("every path gives a sum");
                if let Some(same) = self.equal(body, &mut facts, id, value) {
                    and.push(same);
                }
            }
            facts.held.push((
                at,
                Some(Lin {
                    terms: BTreeMap::from([(id, 1)]),
                    constant: 0,
                }),
            ));
        }
        if changed {
            // A value bound in an arm is gone after it, but what the arm knew
            // of it may tie what is still in scope. Each is a variable of its
            // own from here on, with the range of its type, so a fact about
            // it says that some such value was so, and a name bound later at
            // its place is not taken for it. A product or an atom of one is
            // forgotten, as it has no range to give a variable.
            let mut gone: HashMap<usize, Option<usize>> = HashMap::new();
            for and in &mut ands {
                let mut kept = Vec::new();
                for f in and.drain(..) {
                    let mut ids = Vec::new();
                    collect(&f, &mut ids);
                    ids.sort_unstable();
                    ids.dedup();
                    ids.retain(|&i| is_local(&facts.keys, i, outer));
                    let mut f = Some(f);
                    for i in ids {
                        let to = *gone.entry(i).or_insert_with(|| match facts.keys[i] {
                            Key::Name(_, lo, hi) | Key::Field(_, lo, hi) => {
                                facts.fresh += 1;
                                Some(facts.id(Key::Fresh(facts.fresh, lo, hi)))
                            }
                            _ => None,
                        });
                        f = f.zip(to).map(|(g, to)| renamed(&g, i, to));
                    }
                    kept.extend(f);
                }
                *and = kept;
            }
            if !ands.iter().any(Vec::is_empty) {
                let mut sides: Vec<Formula> = ands.into_iter().map(Formula::And).collect();
                facts.known.push(if sides.len() == 1 {
                    sides.remove(0)
                } else {
                    Formula::Or(sides)
                });
            }
        }
        body.facts = facts;
    }

    /// The sums of the parts of the measure `parts`, now, as exact numbers:
    /// no part is asked to fit a type. A name in `args`, a parameter, stands
    /// for the argument written beside it, so the measure at a call is worked
    /// out from the arguments. None where a part has no sum.
    pub(super) fn measure_of(
        &mut self,
        body: &mut Body<'a>,
        parts: &[Expr],
        args: &[(&str, &Expr)],
    ) -> Option<Vec<Lin>> {
        if !Self::decided(body) || body.contract {
            return None;
        }
        let mut facts = std::mem::take(&mut body.facts);
        let mut sums = HashMap::new();
        for (name, arg) in args {
            let list = matches!(
                self.expr_type(addr(*arg)),
                Some(Ty::List(_) | Ty::Slice(_) | Ty::Text)
            );
            let mut builder = self.builder(body, &mut facts, true);
            let sum = if list {
                builder.list_size(arg)
            } else {
                builder.lin(arg)
            };
            if let Some(sum) = sum.filter(|_| !builder.overflow) {
                sums.insert(
                    if list {
                        format!("{name}.size")
                    } else {
                        name.to_string()
                    },
                    sum,
                );
            }
        }
        if !args.is_empty() {
            facts.subst = Some(sums);
            facts.subst_bound = Some(args.iter().map(|(name, _)| (*name).to_string()).collect());
        }
        let mut found = Vec::new();
        for part in parts {
            let mut builder = self.builder(body, &mut facts, true);
            let sum = builder.lin(part).filter(|_| !builder.overflow);
            found.push(sum);
        }
        facts.subst = None;
        facts.subst_bound = None;
        body.facts = facts;
        found.into_iter().collect()
    }

    /// Proves that the measure `after` is not below zero in every part, and
    /// smaller than `before` in the order of a dictionary: at the first part
    /// where they differ it is smaller, and the parts before it are equal.
    /// `Err` is the goal that could not be proven, and the measure written.
    pub(super) fn decreased_by(
        &mut self,
        body: &mut Body<'a>,
        parts: &[Expr],
        before: &[Lin],
        after: &[Lin],
    ) -> Result<(), Unproven> {
        if !Self::decided(body) || body.contract {
            return Ok(());
        }
        let written = parts
            .iter()
            .map(written_expr)
            .collect::<Vec<_>>()
            .join(", ");
        let mut facts = std::mem::take(&mut body.facts);
        let mut builder = self.builder(body, &mut facts, true);
        let mut firsts = Vec::new();
        let mut equal = Vec::new();
        for (b, a) in before.iter().zip(after) {
            let mut less = builder.combine(b, -1, a);
            less.constant = less.constant.saturating_sub(1);
            let mut at_most = equal.clone();
            at_most.push(Formula::Ge(less));
            firsts.push(Formula::And(at_most));
            equal.push(Formula::Ge(builder.combine(b, -1, a)));
            equal.push(Formula::Ge(builder.combine(a, -1, b)));
        }
        let overflowed = builder.overflow;
        let smaller = Formula::Or(firsts);
        let mut goals = vec![(Unproven::Smaller(written.clone()), smaller)];
        for a in after {
            goals.push((
                Unproven::NotBelowZero(written.clone()),
                Formula::Ge(a.clone()),
            ));
        }
        let used = background(&facts, goals.iter().map(|(_, g)| g));
        body.facts = facts;
        if overflowed {
            return Err(Unproven::Smaller(written));
        }
        for (what, goal) in goals {
            if !proves(&used, &goal) {
                return Err(what);
            }
        }
        Ok(())
    }

    /// At the end of a round of a loop that has the measure `e`, which was
    /// `start` when the round began: `arith` must prove that `e` is smaller,
    /// and is not below zero.
    pub(super) fn decreased(&mut self, body: &mut Body<'a>, l: &Loop, e: &Expr, start: &[Lin]) {
        if body.skip_proofs || !Self::decided(body) || body.contract || ends_in_exit(&l.body) {
            return;
        }
        let parts = std::slice::from_ref(e);
        let outcome = match self.measure_of(body, parts, &[]) {
            Some(end) => self.decreased_by(body, parts, start, &end),
            None => Err(Unproven::Smaller(written_expr(e))),
        };
        let goal = match outcome {
            Ok(()) => return,
            Err(Unproven::Smaller(e)) => format!("`{e}` is smaller than when the round began"),
            Err(Unproven::NotBelowZero(e)) => {
                format!("`{e}` is not below zero where the round ends")
            }
        };
        self.errors.push(
            Error::new(
                l.end,
                format!("cannot prove that {goal}, so this `loop` may not end"),
            )
            .with_fix(
                "make each round that goes on make the measure smaller, or check what it \
                 needs first with an `if`",
            ),
        );
    }
}

/// The goal of a measure that `arith` could not prove, with the measure as
/// written.
pub(super) enum Unproven {
    /// It is not smaller than before.
    Smaller(String),
    /// It may be below zero.
    NotBelowZero(String),
}

/// Maximum number of nodes in a formula passed to `arith` while proving a
/// property, bounding solver work on deeply nested boolean expressions.
const MAX_PROPERTY_FORMULA: usize = 256;

fn formula_size(f: &Formula) -> usize {
    match f {
        Formula::Ge(_) => 1,
        Formula::And(items) | Formula::Or(items) => {
            1 + items.iter().map(formula_size).sum::<usize>()
        }
    }
}

/// Whether `e` contains a `return` or `try` outside any nested lambda, which
/// could exit the enclosing property function with `.err(...)`.
fn contains_exit(e: &Expr) -> bool {
    fn stmts_exit(stmts: &[Stmt]) -> bool {
        stmts.iter().any(|s| match s {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } | Stmt::Expr(value) => {
                contains_exit(value)
            }
            Stmt::Assign { at, value, .. } => {
                at.as_deref()
                    .is_some_and(|(a, b)| contains_exit(a) || contains_exit(b))
                    || contains_exit(value)
            }
        })
    }
    fn loop_exit(l: &Loop) -> bool {
        l.range
            .as_ref()
            .is_some_and(|r| contains_exit(&r.from) || contains_exit(&r.to))
            || l.over.as_ref().is_some_and(|o| contains_exit(&o.value))
            || l.decreases.as_ref().is_some_and(contains_exit)
            || l.invariants.iter().any(contains_exit)
            || stmts_exit(&l.body)
    }
    match e {
        Expr::Return { .. } => true,
        Expr::Match(m) if matches!(m.form, Form::Try) => true,
        Expr::Lambda(_) => false,
        Expr::Unbuilt { .. }
        | Expr::Hole { .. }
        | Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Name { .. }
        | Expr::Break { .. } => false,
        Expr::Interp { parts, .. } => parts.iter().any(|p| match p {
            crate::parser::Part::Expr(e) => contains_exit(e),
            crate::parser::Part::Text(_) => false,
        }),
        Expr::Call(c) => {
            c.through.as_deref().is_some_and(contains_exit)
                || c.type_args.iter().any(contains_exit)
                || c.args.iter().any(|a| contains_exit(&a.value))
        }
        Expr::Field { of, .. } => contains_exit(of),
        Expr::Case { payload, .. } => payload.as_deref().is_some_and(contains_exit),
        Expr::Match(m) => contains_exit(&m.of) || m.arms.iter().any(|a| stmts_exit(&a.body)),
        Expr::Arith { left, right, .. } => contains_exit(left) || contains_exit(right),
        Expr::Tuple { items, .. } | Expr::List { items, .. } => items.iter().any(contains_exit),
        Expr::Index { of, index, .. } => contains_exit(of) || contains_exit(index),
        Expr::Slice { of, from, to, .. } => {
            contains_exit(of)
                || from.as_deref().is_some_and(contains_exit)
                || to.as_deref().is_some_and(contains_exit)
        }
        Expr::Loop(l) => loop_exit(l),
        Expr::For(f) => loop_exit(&f.round),
    }
}

/// Whether `stmts` contains any `mut` binding, assignment, or `mut` call
/// argument anywhere in its AST. Refusing properties with mutation ensures
/// field and variable facts in `prove_property` can never become stale.
fn contains_mutation(stmts: &[Stmt]) -> bool {
    fn pat_mut(p: &Pattern) -> bool {
        match p {
            Pattern::Bind { var, .. } => var.is_some(),
            Pattern::Case { inner, .. } => inner.as_deref().is_some_and(pat_mut),
            Pattern::Tuple { items, .. } | Pattern::List { items, .. } => items.iter().any(pat_mut),
            Pattern::Number { .. } | Pattern::Text { .. } | Pattern::Code { .. } => false,
        }
    }
    fn loop_mut(l: &Loop) -> bool {
        l.range
            .as_ref()
            .is_some_and(|r| expr_mut(&r.from) || expr_mut(&r.to))
            || l.over.as_ref().is_some_and(|o| expr_mut(&o.value))
            || l.decreases.as_ref().is_some_and(expr_mut)
            || l.invariants.iter().any(expr_mut)
            || contains_mutation(&l.body)
    }
    fn expr_mut(e: &Expr) -> bool {
        match e {
            Expr::Unbuilt { .. }
            | Expr::Hole { .. }
            | Expr::Text { .. }
            | Expr::Number { .. }
            | Expr::Float { .. }
            | Expr::Name { .. }
            | Expr::Break { .. } => false,
            Expr::Interp { parts, .. } => parts.iter().any(|p| match p {
                crate::parser::Part::Expr(e) => expr_mut(e),
                crate::parser::Part::Text(_) => false,
            }),
            Expr::Call(c) => {
                c.through.as_deref().is_some_and(expr_mut)
                    || c.type_args.iter().any(expr_mut)
                    || c.args
                        .iter()
                        .any(|a| a.mutable.is_some() || expr_mut(&a.value))
            }
            Expr::Field { of, .. } => expr_mut(of),
            Expr::Case { payload, .. } => payload.as_deref().is_some_and(expr_mut),
            Expr::Match(m) => {
                expr_mut(&m.of)
                    || m.arms
                        .iter()
                        .any(|a| pat_mut(&a.pattern) || contains_mutation(&a.body))
            }
            Expr::Arith { left, right, .. } => expr_mut(left) || expr_mut(right),
            Expr::Tuple { items, .. } | Expr::List { items, .. } => items.iter().any(expr_mut),
            Expr::Lambda(l) => l.mutable.iter().any(|m| *m) || contains_mutation(&l.body),
            Expr::Index { of, index, .. } => expr_mut(of) || expr_mut(index),
            Expr::Slice { of, from, to, .. } => {
                expr_mut(of)
                    || from.as_deref().is_some_and(expr_mut)
                    || to.as_deref().is_some_and(expr_mut)
            }
            Expr::Loop(l) => loop_mut(l),
            Expr::For(f) => loop_mut(&f.round),
            Expr::Return { value, .. } => value.as_deref().is_some_and(expr_mut),
        }
    }
    stmts.iter().any(|s| match s {
        Stmt::Define { var, value, .. } => *var || expr_mut(value),
        Stmt::Destructure { pattern, value, .. } => pat_mut(pattern) || expr_mut(value),
        Stmt::Assign { .. } => true,
        Stmt::Expr(e) => expr_mut(e),
    })
}

impl<'a> Checker<'a> {
    /// Tries to prove that a typed-parameter property `f` returns `.ok(())`
    /// for every value of its parameter types.
    ///
    /// Only effect-free, mutation-free properties (no `diverge`, `alloc`,
    /// `console`, `fs`, `mut`, etc.) are proved, and `f` must already have
    /// passed type, ownership, effect, termination, and arithmetic checking
    /// without errors.
    pub(super) fn prove_property(&mut self, f: usize) -> bool {
        let defs = self.defs;
        let (def, sig) = (&defs.file.functions[f], &defs.signatures[f]);
        if !def.effects.is_empty()
            || !sig.effects.is_empty()
            || !def.generics.is_empty()
            || def.params.is_empty()
            || def.params.iter().any(|p| p.mutable)
            || contains_mutation(&def.body)
        {
            return false;
        }
        let mut body = Body {
            f: Some(def),
            default: None,
            scope: &sig.scope,
            listed: Vec::new(),
            extra: Vec::new(),
            unknown_effect: false,
            missing: Vec::new(),
            missing_at: Vec::new(),
            used: Vec::new(),
            names: sig.params.clone(),
            params: sig.params.len(),
            vars: Vec::new(),
            numbers: Numbers::Off,
            decided: HashMap::new(),
            facts: Facts::default(),
            tails: Vec::new(),
            gives: sig.gives.clone(),
            contract: false,
            loops: 0,
            outer_loops: 0,
            returns: sig.gives.clone(),
            returned: None,
            lambdas: 0,
            kept: 0,
            proofs: Vec::new(),
            call_proofs: HashMap::new(),
            props: Vec::new(),
            expr_props: HashMap::new(),
            parts: Vec::new(),
            has_hole: false,
            skip_proofs: false,
            comptime_names: Vec::new(),
            const_ints: Vec::new(),
            comptime_known: crate::hash::Set::default(),
            in_code: 0,
            is_code_fn: false,
            owner: None,
        };
        let mut ok_names = Vec::new();
        self.prove_property_block(&mut body, &def.body, &mut ok_names)
    }

    /// Proves a boolean statement `goal` from `body.facts` using `arith`,
    /// reporting an error at `pos` when `arith` cannot prove it.
    pub(super) fn prove_bool_with_arith(&mut self, body: &mut Body<'a>, pos: Pos, goal: &Expr) {
        if body.skip_proofs {
            return;
        }
        let was_contract = std::mem::replace(&mut body.contract, true);
        let errors_before = self.errors.len();
        self.condition(body, goal);
        self.errors.truncate(errors_before);
        body.contract = was_contract;
        let mut facts = std::mem::take(&mut body.facts);
        let mark = facts.mark();
        let said = self.said(body, &mut facts, goal, true);
        let ok = match said {
            Some(formula) => {
                let mut known = facts.known.clone();
                for (id, key) in facts.keys.iter().enumerate() {
                    if let Some((lo, hi)) = key.range() {
                        known.push(at_least_zero(Lin {
                            terms: BTreeMap::from([(id, 1)]),
                            constant: -lo,
                        }));
                        known.push(at_least_zero(Lin {
                            terms: BTreeMap::from([(id, -1)]),
                            constant: hi,
                        }));
                    }
                }
                proves(&known, &formula)
            }
            None => false,
        };
        facts.reset(&mark);
        body.facts = facts;
        if !ok {
            let written = written_contract(&super::statements::clean_name, goal);
            self.errors
                .push(Error::new(pos, format!("cannot prove that `{written}`")));
        }
    }
}

/// Whether `given` alone (plus the type ranges of variables in `body.facts`)
/// proves `owed`.
pub(super) fn arith_proves_from(body: &Body, given: &Formula, owed: &Formula) -> bool {
    let mut known = vec![given.clone()];
    for (id, key) in body.facts.keys.iter().enumerate() {
        if let Some((lo, hi)) = key.range() {
            known.push(at_least_zero(Lin {
                terms: BTreeMap::from([(id, 1)]),
                constant: -lo,
            }));
            known.push(at_least_zero(Lin {
                terms: BTreeMap::from([(id, -1)]),
                constant: hi,
            }));
        }
    }
    proves(&known, owed)
}

impl<'a> Checker<'a> {
    /// Whether `arith` proves `cond == holds` from the facts currently in `body`.
    fn proves_property_cond(&mut self, body: &mut Body<'a>, cond: &Expr, holds: bool) -> bool {
        let mut facts = std::mem::take(&mut body.facts);
        let mark = facts.mark();
        let goal = self.said_exact(body, &mut facts, cond, holds);
        let proved = match goal {
            Some(goal) if formula_size(&goal) <= MAX_PROPERTY_FORMULA => {
                let bg = background(&facts, std::iter::once(&goal));
                proves(&bg, &goal)
            }
            _ => false,
        };
        facts.reset(&mark);
        body.facts = facts;
        proved
    }

    /// Assumes `cond == holds` in `body`, preferring exact translation (which
    /// also models `bool` bindings and `bool` equality) and falling back to
    /// `said`.
    fn assume_property_cond(&mut self, body: &mut Body<'a>, cond: &Expr, holds: bool) {
        let mut facts = std::mem::take(&mut body.facts);
        let formula = self
            .said_exact(body, &mut facts, cond, holds)
            .filter(|f| formula_size(f) <= MAX_PROPERTY_FORMULA)
            .or_else(|| self.said(body, &mut facts, cond, holds));
        if let Some(f) = formula {
            facts.known.push(f);
        }
        body.facts = facts;
    }

    /// Records what a newly pushed non-`mut` binding (the last entry in
    /// `body.names`) was given.
    fn bind_property_value(
        &mut self,
        body: &mut Body<'a>,
        value: &'a Expr,
        ok_names: &mut Vec<usize>,
    ) {
        let at = body.names.len() - 1;
        let ty = body.names[at].1.clone();
        if ty == self.defs.bool_ty() {
            let mut facts = std::mem::take(&mut body.facts);
            let t = self.said_exact(body, &mut facts, value, true);
            let f = self.said_exact(body, &mut facts, value, false);
            if let (Some(t), Some(f)) = (t, f)
                && formula_size(&t) <= MAX_PROPERTY_FORMULA
                && formula_size(&f) <= MAX_PROPERTY_FORMULA
            {
                facts.bool_defs.push((at, t, f));
            }
            body.facts = facts;
        } else if ty == body.gives {
            if self.prove_property_ok(body, value, ok_names) {
                ok_names.push(at);
            }
        } else {
            self.assume_binding(body, value);
        }
    }

    /// Whether every execution of `stmts` (producing `Result[(), Failed]`) is
    /// proved to return `.ok(())`.
    fn prove_property_block(
        &mut self,
        body: &mut Body<'a>,
        stmts: &'a [Stmt],
        ok_names: &mut Vec<usize>,
    ) -> bool {
        let Some((last, before)) = stmts.split_last() else {
            return false;
        };
        let outer_names = body.names.len();
        let outer_vars = body.vars.len();
        let outer_ok = ok_names.len();
        let mark = body.facts.mark();
        let mut ok = true;
        for stmt in before {
            match stmt {
                Stmt::Define {
                    name, value, var, ..
                } => {
                    if contains_exit(value) {
                        ok = false;
                        break;
                    }
                    let ty = self.expr_type(addr(value)).cloned().unwrap_or(Ty::Unknown);
                    body.names.push((name.clone(), ty));
                    if *var {
                        body.vars.push(name.clone());
                    } else {
                        self.bind_property_value(body, value, ok_names);
                    }
                }
                Stmt::Destructure { pattern, value, .. } => {
                    if contains_exit(value) {
                        ok = false;
                        break;
                    }
                    let (Pattern::Tuple { items, .. }, Some(Ty::Tuple(tys))) =
                        (pattern, self.expr_type(addr(value)).cloned())
                    else {
                        ok = false;
                        break;
                    };
                    if items.len() != tys.len() {
                        ok = false;
                        break;
                    }
                    for (pat, ty) in items.iter().zip(tys) {
                        let Pattern::Bind { name, var, .. } = pat else {
                            ok = false;
                            break;
                        };
                        body.names.push((name.clone(), ty));
                        if var.is_some() {
                            body.vars.push(name.clone());
                        }
                    }
                    if !ok {
                        break;
                    }
                }
                Stmt::Assign { at, value, .. } => {
                    if at
                        .as_deref()
                        .is_some_and(|(a, b)| contains_exit(a) || contains_exit(b))
                        || contains_exit(value)
                    {
                        ok = false;
                        break;
                    }
                }
                Stmt::Expr(e) => {
                    if let Expr::Match(m) = e
                        && matches!(m.form, Form::Try)
                        && let Expr::Call(c) = &m.of
                        && c.args.len() == 1
                    {
                        if !self.prove_property_ok(body, &c.args[0].value, ok_names) {
                            ok = false;
                            break;
                        }
                    } else if contains_exit(e) {
                        ok = false;
                        break;
                    }
                }
            }
        }
        if ok {
            ok = match last {
                Stmt::Expr(e) => self.prove_property_ok(body, e, ok_names),
                _ => false,
            };
        }
        body.names.truncate(outer_names);
        body.vars.truncate(outer_vars);
        ok_names.truncate(outer_ok);
        body.facts.reset(&mark);
        ok
    }

    /// Whether expression `e` (of type `Result[(), Failed]`) is proved to
    /// evaluate to `.ok(())` without exiting with `.err(...)`.
    fn prove_property_ok(
        &mut self,
        body: &mut Body<'a>,
        e: &'a Expr,
        ok_names: &mut Vec<usize>,
    ) -> bool {
        match e {
            Expr::Case { name, payload, .. } if name == "ok" => {
                payload.as_deref().is_none_or(|p| !contains_exit(p))
            }
            Expr::Return { value: Some(v), .. } => self.prove_property_ok(body, v, ok_names),
            Expr::Name { name, .. } => body
                .names
                .iter()
                .rposition(|(n, _)| n == name)
                .is_some_and(|at| !body.vars.contains(name) && ok_names.contains(&at)),
            Expr::Match(m) if matches!(m.form, Form::If { otherwise: true }) => {
                if contains_exit(&m.of) || m.arms.len() != 2 {
                    return false;
                }
                if self.proves_property_cond(body, &m.of, true) {
                    return self.prove_property_block(body, &m.arms[0].body, ok_names);
                }
                if self.proves_property_cond(body, &m.of, false) {
                    return self.prove_property_block(body, &m.arms[1].body, ok_names);
                }
                let mark = body.facts.mark();
                self.assume_property_cond(body, &m.of, true);
                let then_ok = self.prove_property_block(body, &m.arms[0].body, ok_names);
                body.facts.reset(&mark);
                if !then_ok {
                    return false;
                }
                self.assume_property_cond(body, &m.of, false);
                let else_ok = self.prove_property_block(body, &m.arms[1].body, ok_names);
                body.facts.reset(&mark);
                else_ok
            }
            Expr::Match(m) if matches!(m.form, Form::Match) => {
                if contains_exit(&m.of) {
                    return false;
                }
                if let [arm] = m.arms.as_slice()
                    && let Pattern::Bind {
                        name, var: None, ..
                    } = &arm.pattern
                {
                    let outer_names = body.names.len();
                    let outer_ok = ok_names.len();
                    let mark = body.facts.mark();
                    let ty = self.expr_type(addr(&m.of)).cloned().unwrap_or(Ty::Unknown);
                    body.names.push((name.clone(), ty));
                    self.bind_property_value(body, &m.of, ok_names);
                    let ok = self.prove_property_block(body, &arm.body, ok_names);
                    body.names.truncate(outer_names);
                    ok_names.truncate(outer_ok);
                    body.facts.reset(&mark);
                    return ok;
                }
                if self.expr_type(addr(&m.of)) == Some(&self.defs.bool_ty()) {
                    let mut saw_true = false;
                    let mut saw_false = false;
                    for arm in &m.arms {
                        let mark = body.facts.mark();
                        let outer_names = body.names.len();
                        let ok = match &arm.pattern {
                            Pattern::Case {
                                name, inner: None, ..
                            } if name == "true" => {
                                saw_true = true;
                                if self.proves_property_cond(body, &m.of, false) {
                                    true
                                } else {
                                    self.assume_property_cond(body, &m.of, true);
                                    self.prove_property_block(body, &arm.body, ok_names)
                                }
                            }
                            Pattern::Case {
                                name, inner: None, ..
                            } if name == "false" => {
                                saw_false = true;
                                if self.proves_property_cond(body, &m.of, true) {
                                    true
                                } else {
                                    self.assume_property_cond(body, &m.of, false);
                                    self.prove_property_block(body, &arm.body, ok_names)
                                }
                            }
                            Pattern::Bind {
                                name, var: None, ..
                            } => {
                                if saw_true && !saw_false {
                                    self.assume_property_cond(body, &m.of, false);
                                } else if saw_false && !saw_true {
                                    self.assume_property_cond(body, &m.of, true);
                                }
                                body.names.push((name.clone(), self.defs.bool_ty()));
                                self.prove_property_block(body, &arm.body, ok_names)
                            }
                            _ => false,
                        };
                        body.names.truncate(outer_names);
                        body.facts.reset(&mark);
                        if !ok {
                            return false;
                        }
                    }
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}
