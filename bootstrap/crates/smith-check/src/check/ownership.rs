//! Ownership: which types have `Copy` and `Discard`, and the check that a
//! value without `Copy` is used at most once, that a parameter marked `take`
//! owns its argument, and that a lent value is never kept.
//!
//! The check reads the body of a function after the rest of the checker is
//! done with it, in the order the body runs, and carries the places that
//! have been given away. It reads the type of every expression from what the
//! checker recorded, so it holds no types of its own.
//!
//! Nothing is known of a type parameter but what its bounds say, so it has
//! `Copy` and `Discard` only where a bound asks. A function has `Copy` for
//! now.

use std::borrow::Cow;

use super::*;
use crate::parser::Param;

/// Stands for `Copy` in `Defs::withouts`, where each trait is named by its
/// place among the file's traits and `Copy`, which the prelude does not
/// define, has none.
pub(super) const COPY: usize = usize::MAX;
/// Stands for `Discard`, in the same way.
pub(super) const DISCARD: usize = usize::MAX - 1;

/// The slot name used internally for a binding or pattern name: `_` without
/// `mut` binds no name, so each `_` gets a slot of its own by position so
/// later `_`s neither overwrite its drop nor collide in lowering.
pub(super) fn discard_slot(name: &str, pos: Pos, var: bool) -> Cow<'_, str> {
    if name == "_" && !var {
        Cow::Owned(format!("_@{}:{}", pos.line, pos.col))
    } else {
        Cow::Borrowed(name)
    }
}

/// Whether an internal slot name stands for `_`.
fn is_discard(name: &str) -> bool {
    name.starts_with("_@")
}

/// Whether a type has `Copy` among the type parameters of `scope`.
pub(super) fn has_copy(defs: &Defs, scope: &Scope, ty: &Ty) -> bool {
    has_cached((defs, scope), COPY, ty).is_ok()
}

/// Whether a type has `Discard` among the type parameters of `scope`.
pub(super) fn has_discard(defs: &Defs, scope: &Scope, ty: &Ty) -> bool {
    has_cached((defs, scope), DISCARD, ty).is_ok()
}

fn has_cached(ctx: (&Defs, &Scope), which: usize, ty: &Ty) -> Result<(), Option<usize>> {
    let mut open = Vec::new();
    let mut local = Map::default();
    let mut hit_cycle = false;
    has(ctx, which, ty, &mut open, &mut local, &mut hit_cycle)
}

/// Whether a type has the trait `which`, `COPY` or `DISCARD`: when no
/// `without` takes it from the type, each of its parts has it, and each type
/// parameter in it has it by a bound of `scope`. When it has not, `Err`
/// gives the first type parameter that lacks it, if that is why.
fn has(
    (defs, scope): (&Defs, &Scope),
    which: usize,
    ty: &Ty,
    open: &mut Vec<Ty>,
    local: &mut Map<Ty, Result<(), Option<usize>>>,
    hit_cycle: &mut bool,
) -> Result<(), Option<usize>> {
    let ground = ty.is_ground();
    if ground {
        if let Some(&cached) = defs.ownership_cache.borrow().get(&(which, ty.clone())) {
            return cached;
        }
    } else if let Some(&cached) = local.get(ty) {
        return cached;
    }
    let parts: Vec<Ty> = match ty {
        Ty::Param(i) => {
            let flags = if which == COPY {
                &scope.copy
            } else {
                &scope.discard
            };
            return if flags.get(*i).copied().unwrap_or(true) {
                Ok(())
            } else {
                Err(Some(*i))
            };
        }
        Ty::Struct(s, _) if defs.withouts.contains(&(which, Def::Struct(*s))) => return Err(None),
        Ty::Enum(e, _) if defs.withouts.contains(&(which, Def::Enum(*e))) => return Err(None),
        Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
        Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
            .map(|t| t.subst(args))
            .collect(),
        // A list is never copied unasked, whatever its elements are.
        Ty::List(_) if which == COPY => return Err(None),
        // A zero-length array or zero-element matrix holds no values, so it
        // satisfies both Copy and Discard regardless of its element type
        // (for example `[0]T` phantom fields such as `Task[T].gives`).
        Ty::Array(_, 0) => return Ok(()),
        Ty::Matrix(_, dims) if dims.contains(&0) => return Ok(()),
        Ty::Tuple(items)
        | Ty::List(items)
        | Ty::Array(items, _)
        | Ty::Matrix(items, _)
        | Ty::DynArray(items, _) => items.clone(),
        _ => return Ok(()),
    };
    // A type that holds itself, which is reported elsewhere, has what its
    // other parts have.
    if open.contains(ty) {
        *hit_cycle = true;
        return Ok(());
    }
    open.push(ty.clone());
    let mut child_cycle = false;
    let mut all = Ok(());
    for t in &parts {
        match has((defs, scope), which, t, open, local, &mut child_cycle) {
            Err(Some(i)) => {
                all = Err(Some(i));
                break;
            }
            Err(None) => all = Err(None),
            Ok(()) => {}
        }
    }
    open.pop();
    if child_cycle && !open.is_empty() {
        *hit_cycle = true;
    } else if ground {
        defs.ownership_cache
            .borrow_mut()
            .insert((which, ty.clone()), all);
    } else {
        local.insert(ty.clone(), all);
    }
    all
}

/// Whether a value of the type may be duplicated.
pub(super) fn copies(defs: &Defs, scope: &Scope, ty: &Ty) -> bool {
    has_cached((defs, scope), COPY, ty).is_ok()
}

/// The type parameter, if there is one, that a type lacks `which` because of.
fn lacking(defs: &Defs, scope: &Scope, which: usize, ty: &Ty) -> Option<usize> {
    has_cached((defs, scope), which, ty).err().flatten()
}

/// Whether a value of the type may be dropped.
pub(crate) fn discards(defs: &Defs, scope: &Scope, ty: &Ty) -> bool {
    undiscardable(defs, scope, ty).is_none()
}

/// Why a type has no `Discard`: `None` when it has it, and otherwise the type
/// parameter that lacks it, if that is why.
fn undiscardable(defs: &Defs, scope: &Scope, ty: &Ty) -> Option<Option<usize>> {
    has_cached((defs, scope), DISCARD, ty).err()
}

/// What follows `what is dropped, as nothing takes it`: which type cannot be
/// dropped, and the fix.
fn why_dropped(defs: &Defs, scope: &Scope, ty: &Ty, cause: Option<usize>) -> (String, String) {
    match cause {
        Some(p) => {
            let param = &scope.names[p];
            (
                format!(", and `{param}` has no `Discard`"),
                format!("write `{param}: Discard`"),
            )
        }
        None => (
            format!(
                ", and a `{}` cannot be dropped, as it has no `Discard`",
                defs.text(ty, scope)
            ),
            "give it to a function that takes it, or return it".to_string(),
        ),
    }
}

/// A name, and the fields after it that are read from it.
type Path = (String, Vec<String>);

/// A value the function owns and has not taken on some path, whose type has
/// no `Discard`, because of a type parameter or a `without`.
#[derive(Clone, Debug)]
struct Held {
    name: String,
    /// The fields after the name that the value is a part by: none for the
    /// whole of what the name holds, and the parts left when others were taken.
    fields: Vec<String>,
    pos: Pos,
    ty: Ty,
}

/// What is known at one point of the body: which places have been given
/// away, and where, and which values may not have been used yet. A path in
/// `gone` is a place whose value is gone, whole or in part.
#[derive(Clone, Debug, Default)]
struct Moved {
    gone: Vec<(Path, Pos)>,
    held: Vec<Held>,
    /// The names, on this path, that own a value that may hold a child task
    /// and have not handed it on.
    own: Vec<Own>,
    /// Names holding a slice (or a value that may contain one) borrowed from a
    /// `List` place: `(holder_name, borrowed_path)`.
    borrows: Vec<(String, Path)>,
    /// Borrows whose source `List` place was mutated or moved:
    /// `(holder_name, borrowed_path, mutated_at)`.
    invalidated: Vec<(String, Path, Pos)>,
}

/// A name that owns a value that may hold a child task, and where it was
/// bound, and how deep in the blocks it is.
#[derive(Clone, Debug)]
struct Own {
    name: String,
    pos: Pos,
    depth: usize,
    /// The fields of what it owns that were handed on, each as the names of
    /// the fields from the name, which it does not drop.
    handed: Vec<Vec<String>>,
}

impl PartialEq for Own {
    fn eq(&self, other: &Own) -> bool {
        (&self.name, self.pos, self.depth) == (&other.name, other.pos, other.depth)
    }
}

/// A value that is dropped: the part of a name that is `part` fields from it,
/// or the whole of it, but for the fields of that part in `except`, which were
/// handed on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Dropped {
    pub(super) name: String,
    pub(super) part: Vec<String>,
    pub(super) except: Vec<Vec<String>>,
}

impl Dropped {
    fn whole(o: &Own) -> Dropped {
        Dropped {
            name: o.name.clone(),
            part: Vec::new(),
            except: o.handed.clone(),
        }
    }
}

/// What a name owns where paths meet that another path handed on or kept, and
/// this one did not, as what it must drop where it ends.
fn extras(moved: &Moved, kept: &[Own]) -> Vec<Dropped> {
    let mut all = Vec::new();
    for o in &moved.own {
        match kept.iter().find(|k| *k == o) {
            None => all.push(Dropped::whole(o)),
            Some(k) => {
                for part in &k.handed {
                    if o.handed.contains(part) {
                        continue;
                    }
                    let inside = o
                        .handed
                        .iter()
                        .filter(|h| h.starts_with(part))
                        .map(|h| h[part.len()..].to_vec())
                        .collect();
                    all.push(Dropped {
                        name: o.name.clone(),
                        part: part.clone(),
                        except: inside,
                    });
                }
            }
        }
    }
    all
}

/// A place in the function where names are dropped, by the address of the
/// statement, arm, loop, or expression it is written at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Site {
    /// Once the last statement of a block has run: the names that die with it.
    After(usize),
    /// Once the value of an assignment is made, before the name takes it: the
    /// value the name held.
    Replace(usize),
    /// Where a `break` or a `return` leaves, once its value is made.
    Leave(usize),
    /// At the end of an arm of a `match`.
    Arm(usize),
    /// Where a loop over a range ends because the range does.
    Done(usize),
    /// At the end of a round of `loop x in take xs` whose body is empty, where
    /// the element ends.
    Round(usize),
    /// After a call, where the task may be asked to end and the function leaves
    /// at once: what the function owns and has not handed on.
    Cancel(usize),
    /// At the start of the work of a child, by the address of its lambda, where
    /// the task is asked to end before it ran: what the lambda was given and
    /// would have given away.
    Start(usize),
}

/// Where the values that may hold a child task are dropped, which the
/// lowering reads, as it knows which of them do.
#[derive(Clone, Debug, Default)]
pub(super) struct Drops {
    /// What is dropped at a site.
    pub(super) at: HashMap<Site, Vec<Dropped>>,
    /// The expressions whose value is made and then dropped, by address.
    pub(super) temps: HashSet<usize>,
    /// The loops over a value that is made where the loop is written, by
    /// address, which holds it in a name of its own while it runs.
    pub(super) held: HashSet<usize>,
    /// The `match` expressions whose scrutinee is consumed (so `Pattern::List`
    /// arms free the outer list's backing buffer after loading its elements).
    pub(super) consumed_matches: HashSet<usize>,
    /// The struct update calls whose base expression is consumed (moved or
    /// temporary), so overridden non-`Copy` fields of the base must be dropped.
    pub(super) consumed_updates: HashSet<usize>,
    /// Mixed-ownership `match`/`if` expressions under `Flow::Lend` (where some
    /// arms borrow an outer place and others yield a newly-owned value): maps
    /// `addr(m)` to `(owned_arm_addrs, drop_here)`.
    pub(super) mixed_match_temps: HashMap<usize, (HashSet<usize>, bool)>,
}

/// Ownership classification of non-diverging arms of a `match`/`if` under `Flow::Lend`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchOwnership {
    /// Every non-diverging arm borrows an outer place.
    Borrowed,
    /// Every non-diverging arm yields a newly-owned value.
    AllOwned,
    /// Some non-diverging arms borrow an outer place and others yield a newly-owned value.
    Mixed,
}

/// The name a loop over a value that is not a name keeps it in.
pub(super) fn held_name(l: &Loop) -> String {
    format!("<over {}>", addr(l))
}

/// The name a `loop x in take xs` uses for the elements of `xs` not yet given,
/// which are dropped or closed on `break`, `return`, or cancellation.
pub(super) fn rest_name(l: &Loop) -> String {
    format!("<rest {}>", addr(l))
}

/// Whether a pattern binds a name.
fn binds_name(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Bind { .. } => true,
        Pattern::Case { inner, .. } => inner.as_deref().is_some_and(binds_name),
        Pattern::Tuple { items, .. } | Pattern::List { items, .. } => items.iter().any(binds_name),
        Pattern::Code { body, .. } => !code::pattern_run_names(body).is_empty(),
        Pattern::Number { .. } | Pattern::Text { .. } => false,
    }
}

/// The names that own on every one of the paths.
fn intersection<'m>(states: impl Iterator<Item = &'m Moved>) -> Vec<Own> {
    let mut all: Option<Vec<Own>> = None;
    for moved in states {
        all = Some(match all {
            None => moved.own.clone(),
            Some(mut kept) => {
                kept.retain(|o| moved.own.contains(o));
                for o in &mut kept {
                    if let Some(other) = moved.own.iter().find(|m| *m == &*o) {
                        for part in &other.handed {
                            if !o.handed.contains(part) {
                                o.handed.push(part.clone());
                            }
                        }
                    }
                }
                kept
            }
        });
    }
    all.unwrap_or_default()
}

/// Whether a value of the type may hold owned memory (`List`), a child task,
/// or a handle, which a type parameter may be given.
fn may_hold(defs: &Defs, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
    let parts: Vec<Ty> = match ty {
        Ty::Param(_) | Ty::List(_) => return true,
        Ty::Struct(s, _)
            if Some(*s) == defs.task
                || Some(*s) == defs.gpu_buffer
                || Some(*s) == defs.gpu_half_buffer
                || Some(*s) == defs.gpu_mesh =>
        {
            return true;
        }
        Ty::Struct(s, _) if defs.handles.iter().any(|(h, _)| h == s) => return true,
        Ty::Struct(s, _) if defs.files.iter().any(|(h, _)| h == s) => return true,
        Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
        Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
            .map(|t| t.subst(args))
            .collect(),
        Ty::Tuple(items) | Ty::Array(items, _) | Ty::Matrix(items, _) | Ty::DynArray(items, _) => {
            items.clone()
        }
        _ => return false,
    };
    if seen.contains(ty) {
        return false;
    }
    seen.push(ty.clone());
    let any = parts.iter().any(|t| may_hold(defs, t, seen));
    seen.pop();
    any
}

/// Whether a value of the type concretely holds owned heap memory (`List`) or a
/// task/resource handle, excluding uninstantiated type parameters `Ty::Param`.
fn holds_concrete_owned(defs: &Defs, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
    let parts: Vec<Ty> = match ty {
        Ty::Param(_) => return false,
        Ty::List(_) => return true,
        Ty::Struct(s, _)
            if Some(*s) == defs.task
                || Some(*s) == defs.gpu_buffer
                || Some(*s) == defs.gpu_half_buffer
                || Some(*s) == defs.gpu_mesh =>
        {
            return true;
        }
        Ty::Struct(s, _) if defs.handles.iter().any(|(h, _)| h == s) => return true,
        Ty::Struct(s, _) if defs.files.iter().any(|(h, _)| h == s) => return true,
        Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
        Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
            .map(|t| t.subst(args))
            .collect(),
        Ty::Tuple(items) | Ty::Array(items, _) | Ty::Matrix(items, _) | Ty::DynArray(items, _) => {
            items.clone()
        }
        _ => return false,
    };
    if seen.contains(ty) {
        return false;
    }
    seen.push(ty.clone());
    let any = parts.iter().any(|t| holds_concrete_owned(defs, t, seen));
    seen.pop();
    any
}

/// The effects whose handles a value of the type holds: `Net` for a connection,
/// a listener, or a socket, and `Fs` for a `ReadFile` or a `WriteFile`.
fn handle_effects(defs: &Defs, ty: &Ty) -> Vec<&'static str> {
    fn walk(defs: &Defs, ty: &Ty, seen: &mut Vec<Ty>, found: &mut Vec<&'static str>) {
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if defs.handles.iter().any(|(h, _)| h == s) => {
                if !found.contains(&"Net") {
                    found.push("Net");
                }
                return;
            }
            Ty::Struct(s, _) if defs.files.iter().any(|(h, _)| h == s) => {
                if !found.contains(&"Fs") {
                    found.push("Fs");
                }
                return;
            }
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
                .map(|t| t.subst(args))
                .collect(),
            Ty::Tuple(items)
            | Ty::List(items)
            | Ty::Array(items, _)
            | Ty::Matrix(items, _)
            | Ty::DynArray(items, _) => items.clone(),
            _ => return,
        };
        if seen.contains(ty) {
            return;
        }
        seen.push(ty.clone());
        parts.iter().for_each(|t| walk(defs, t, seen, found));
        seen.pop();
    }
    let mut found = Vec::new();
    walk(defs, ty, &mut Vec::new(), &mut found);
    found
}

/// Whether a value of the type holds a handle of `net`, which a type parameter
/// does not say.
fn holds_handle(defs: &Defs, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
    if defs.handles.is_empty() && defs.files.is_empty() {
        return false;
    }
    match ty {
        Ty::Struct(s, _) if defs.handles.iter().any(|(h, _)| h == s) => return true,
        Ty::Struct(s, _) if defs.files.iter().any(|(h, _)| h == s) => return true,
        Ty::Struct(s, args) if args.is_empty() => {
            if seen.contains(ty) {
                return false;
            }
            seen.push(ty.clone());
            let any = defs.fields[*s].iter().any(|t| holds_handle(defs, t, seen));
            seen.pop();
            return any;
        }
        Ty::Enum(e, args) if args.is_empty() => {
            if seen.contains(ty) {
                return false;
            }
            seen.push(ty.clone());
            let any = defs.cases[*e]
                .iter()
                .flatten()
                .any(|t| holds_handle(defs, t, seen));
            seen.pop();
            return any;
        }
        Ty::Tuple(items)
        | Ty::List(items)
        | Ty::Array(items, _)
        | Ty::Matrix(items, _)
        | Ty::DynArray(items, _) => {
            if seen.contains(ty) {
                return false;
            }
            seen.push(ty.clone());
            let any = items.iter().any(|t| holds_handle(defs, t, seen));
            seen.pop();
            return any;
        }
        Ty::Struct(..) | Ty::Enum(..) => {}
        _ => return false,
    }
    if seen.contains(ty) {
        return false;
    }
    let parts: Vec<Ty> = match ty {
        Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
        Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
            .map(|t| t.subst(args))
            .collect(),
        _ => unreachable!("matched"),
    };
    seen.push(ty.clone());
    let any = parts.iter().any(|t| holds_handle(defs, t, seen));
    seen.pop();
    any
}

/// What a lambda that is being read defines or takes as a parameter, and the
/// names it gives away that it did not.
#[derive(Default)]
struct Frame {
    /// What was held where the lambda began, which its `return` does not drop.
    outer: Vec<(String, Pos)>,
    own: HashSet<String>,
    gives: Vec<(String, Pos, Option<Ty>)>,
    /// The names that are gone where each `return` of the lambda leaves it.
    leaves: Vec<Vec<String>>,
    /// How deep in the blocks the lambda's own names begin.
    depth: usize,
}

/// Whether the parameter that receives a lambda owns it.
#[derive(Clone, Copy, PartialEq)]
enum Kept {
    /// It is marked `take`, so the function is called once.
    Taken,
    /// It lends the function, so the function may be called any number of
    /// times.
    Lent,
    /// It is the body of a handler, or the work of a child, which runs exactly
    /// once, so what it gives away is given and not dropped.
    Called,
}

/// What lends a value, if it is lent: the function, or the lambda, whose
/// parameter it is.
type Lent = Option<String>;

/// What evaluating an expression yields: whether it is lent, and which `List`
/// places any `Slice` (or value holding one) inside it borrows from.
#[derive(Clone, Debug, Default)]
struct Eval {
    lent: Lent,
    borrows: Vec<Path>,
}

impl Eval {
    fn none() -> Self {
        Self::default()
    }
}

/// Appends any borrowed paths in `from` not already present in `into`.
fn merge_borrows(into: &mut Vec<Path>, from: Vec<Path>) {
    for path in from {
        if !into.contains(&path) {
            into.push(path);
        }
    }
}

/// Whether a value of the type may hold a borrowed `Slice` or `str` pointing
/// into a `List`'s buffer.
fn may_hold_borrow(defs: &Defs, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
    let parts: Vec<Ty> = match ty {
        Ty::Slice(_) | Ty::Text | Ty::Param(_) | Ty::Fn(_) => return true,
        Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
        Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
            .map(|t| t.subst(args))
            .collect(),
        Ty::Tuple(items)
        | Ty::List(items)
        | Ty::Array(items, _)
        | Ty::Matrix(items, _)
        | Ty::DynArray(items, _) => items.clone(),
        _ => return false,
    };
    if seen.contains(ty) {
        return false;
    }
    seen.push(ty.clone());
    let any = parts.iter().any(|t| may_hold_borrow(defs, t, seen));
    seen.pop();
    any
}

/// The states of the paths that reach one point, or `None` where no path
/// does, as after a `break`.
type State = Option<Moved>;

/// Where a value goes when it is given away.
#[derive(Clone, Copy)]
enum Flow<'e> {
    /// It is only looked at.
    Lend,
    /// It is given a name, which owns it unless it was lent.
    Bind,
    /// It becomes part of a bigger value, which is stored.
    Stored,
    /// It is the result of the function or the lambda.
    Returned,
    /// It is the argument of a parameter marked `take` of the function.
    Taken(&'e str),
    /// It is the list taken by `loop x in take xs`.
    LoopTake,
    /// It is a `SplitKeys` taken by a `for` loop.
    ForTake,
}

/// An active loop being checked, for `break` exits and `loop x in take xs`
/// remaining-element checks.
struct BreakFrame {
    depth: usize,
    exits: Vec<(Moved, usize)>,
    /// For `loop x in take xs` whose element type has no `Discard`: the written
    /// list place (if any) and the element type.
    undiscardable: Option<(Option<String>, Ty)>,
    /// For a borrowing `loop`: the synthetic `held` key and whether it borrows
    /// a `List` of owned elements (as opposed to a slice).
    held_borrow: Option<(String, bool)>,
}

/// The most rounds a loop's body is read, which is far more than it needs.
const ROUNDS: usize = 1000;

/// Whether two states know the same: the same places gone, the same values
/// held, and the same active and invalidated borrows.
fn same(a: &State, b: &State) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let held = |x: &Moved, y: &Moved| {
                x.held.iter().all(|h| {
                    (y.held.iter())
                        .any(|g| g.name == h.name && g.pos == h.pos && g.fields == h.fields)
                })
            };
            let gone = |x: &Moved, y: &Moved| {
                x.gone
                    .iter()
                    .all(|(p, _)| y.gone.iter().any(|(q, _)| p == q))
            };
            let borrows = |x: &Moved, y: &Moved| {
                x.borrows
                    .iter()
                    .all(|(h, p)| y.borrows.iter().any(|(h2, p2)| h == h2 && p == p2))
            };
            let invalidated = |x: &Moved, y: &Moved| {
                x.invalidated
                    .iter()
                    .all(|(h, p, _)| y.invalidated.iter().any(|(h2, p2, _)| h == h2 && p == p2))
            };
            held(a, b)
                && held(b, a)
                && gone(a, b)
                && gone(b, a)
                && borrows(a, b)
                && borrows(b, a)
                && invalidated(a, b)
                && invalidated(b, a)
                && a.own == b.own
                && (a.own.iter().zip(&b.own)).all(|(x, y)| x.handed == y.handed)
        }
        _ => false,
    }
}

/// The state where two paths meet: a place is gone if it is gone on either.
fn join(a: State, b: State) -> State {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(mut a), Some(b)) => {
            a.own.retain(|o| b.own.contains(o));
            for o in &mut a.own {
                if let Some(other) = b.own.iter().find(|m| *m == &*o) {
                    for part in &other.handed {
                        if !o.handed.contains(part) {
                            o.handed.push(part.clone());
                        }
                    }
                }
            }
            for (path, at) in b.gone {
                if !a.gone.iter().any(|(p, _)| *p == path) {
                    a.gone.push((path, at));
                }
            }
            for h in b.held {
                if !a
                    .held
                    .iter()
                    .any(|g| g.name == h.name && g.pos == h.pos && g.fields == h.fields)
                {
                    a.held.push(h);
                }
            }
            for (holder, path) in b.borrows {
                if !a.borrows.iter().any(|(h, p)| *h == holder && *p == path) {
                    a.borrows.push((holder, path));
                }
            }
            for (holder, path, at) in b.invalidated {
                if !a
                    .invalidated
                    .iter()
                    .any(|(h, p, _)| *h == holder && *p == path)
                {
                    a.invalidated.push((holder, path, at));
                }
            }
            Some(a)
        }
    }
}

struct Walk<'a> {
    defs: &'a Defs<'a>,
    types: &'a HashMap<usize, Ty>,
    wrapped: &'a HashMap<usize, (Ty, usize)>,
    call_trait_calls: &'a Map<usize, Ty>,
    device_calls: &'a Set<usize>,
    top_value_names: &'a Map<usize, usize>,
    f: &'a Function,
    scope: &'a Scope,
    errors: &'a mut Vec<Error>,
    /// The places already reported, so that the second look at a loop's body
    /// does not report a mistake twice.
    reported: HashSet<Pos>,
    /// The names that are lent, each with what lends it, for as long as they
    /// mean what they did when they were bound.
    lent: HashMap<String, String>,
    /// The states at each `break` of the loops being read, innermost last,
    /// each with the address of the `break`, and how deep the loop's block is.
    breaks: Vec<BreakFrame>,
    /// The lambdas being read, innermost last.
    inside: Vec<Frame>,
    /// The names that were used after they were given away.
    reused: HashSet<String>,
    /// For a name bound to a lambda that reads names of its function, the names
    /// it holds, which it lends for as long as it can be called.
    holding: HashMap<String, Vec<String>>,
    /// The lambda whose call reads the names it holds.
    via: Option<String>,
    /// Where the values that may hold a child are dropped.
    drops: &'a mut Drops,
    /// How deep in the blocks, the arms, and the lambdas the walk is.
    depth: usize,
    /// Where each name that owned a value that may hold a child was bound,
    /// for the names a `mut` is assigned to again.
    bound: HashMap<String, (Pos, usize)>,
    /// The names bound to a value that holds a handle of `net`, with the type as
    /// it is written, which the exit of a task that is asked to end closes.
    handles: HashMap<String, (String, Vec<&'static str>)>,
    /// The name a loop's element stands for, which what is read of the element
    /// is read of.
    alias: HashMap<String, String>,
    /// Whether the expression read next is a part of a value that is made.
    projecting: bool,
    /// The names that can be used where the walk is, with how deep each is
    /// bound, so that a name that is bound again, as a `mut` is, keeps the
    /// place it was bound at.
    visible: Vec<(String, usize)>,
    /// The names that were given on through the element of a loop over them.
    consumed: HashSet<String>,
    /// The name the loop read next is given, where it begins, to the loop.
    consume: Option<String>,
    /// The parameters marked `mut`, which the function gives back and does
    /// not give away.
    changed: HashSet<String>,
    /// The places of the expressions that give back what a parameter marked
    /// `mut` holds: what the function gives, and what a call that changes a
    /// value is passed.
    given_back: HashSet<usize>,
    /// The calls that give away an argument not written `take`, each with
    /// where each such argument is.
    unmarked: Vec<(Call, Vec<Pos>)>,
    /// The place of each call in `unmarked`, with where it is in it.
    marking: HashMap<usize, usize>,
    /// Active `for` loops' consumed `SplitKeys` places: `(place_path, slot_name, lambda_depth)`.
    for_split_keys: Vec<Vec<(Path, String, usize)>>,
    /// Address of the tail `Expr::Match` nested inside a mixed-ownership outer
    /// `Expr::Match` arm (so its owned flag propagates up instead of dropping
    /// here, without being stolen by any non-tail `if`/`match` in the same arm).
    propagating_mixed_expr: Option<usize>,
}

/// The places of the expressions of `f` that give back a value a parameter
/// marked `mut` holds: the end of the body and each `return` of a function
/// that has one, and each argument passed `mut`.
fn given_back(f: &Function) -> HashSet<usize> {
    let mut all = Vec::new();
    for value in values(&f.body) {
        walk(value, &mut all);
    }
    let mut given = Vec::new();
    let changes = f.params.iter().any(|p| p.mutable);
    if changes && let Some(Stmt::Expr(last)) = f.body.last() {
        given.push(last);
    }
    for e in &all {
        match e {
            Expr::Return { value: Some(v), .. } if changes => given.push(v),
            Expr::Call(call) => {
                given.extend(
                    (call.args.iter())
                        .filter(|a| a.given_back)
                        .map(|a| &a.value),
                );
            }
            _ => {}
        }
    }
    let mut out = HashSet::new();
    for e in given {
        out.insert(addr(e));
        if let Expr::Tuple { items, .. } = e {
            out.extend(items.iter().map(addr));
        }
    }
    out
}

/// Checks the body of `f`. Mistakes go in `errors`, but for the calls that
/// give away an argument not written `take`, which it gives, each with where
/// each such argument is.
#[allow(clippy::too_many_arguments)]
pub(super) fn check(
    defs: &Defs,
    types: &HashMap<usize, Ty>,
    wrapped: &HashMap<usize, (Ty, usize)>,
    call_trait_calls: &Map<usize, Ty>,
    device_calls: &Set<usize>,
    top_value_names: &Map<usize, usize>,
    (f, scope, params): (&Function, &Scope, &[(String, Ty)]),
    errors: &mut Vec<Error>,
    drops: &mut Drops,
) -> Vec<(Call, Vec<Pos>)> {
    let mut walk = Walk {
        defs,
        types,
        wrapped,
        call_trait_calls,
        device_calls,
        top_value_names,
        f,
        scope,
        errors,
        reported: HashSet::new(),
        lent: (f.params.iter().filter(|p| !p.take))
            .map(|p| (p.name.clone(), format!("`{}`", f.name)))
            .collect(),
        breaks: Vec::new(),
        inside: Vec::new(),
        reused: HashSet::new(),
        holding: HashMap::new(),
        via: None,
        drops,
        depth: 0,
        bound: HashMap::new(),
        handles: HashMap::new(),
        alias: HashMap::new(),
        projecting: false,
        visible: f.params.iter().map(|p| (p.name.clone(), 0)).collect(),
        consumed: HashSet::new(),
        consume: None,
        changed: (f.params.iter().filter(|p| p.mutable))
            .map(|p| p.name.clone())
            .collect(),
        given_back: given_back(f),
        unmarked: Vec::new(),
        marking: HashMap::new(),
        for_split_keys: Vec::new(),
        propagating_mixed_expr: None,
    };
    let flow = if f.result.is_some() || crate::parser::value_name(&f.name).is_some() {
        Flow::Returned
    } else {
        Flow::Lend
    };
    let mut st = Some(Moved::default());
    for p in f.params.iter().filter(|p| p.take || p.mutable) {
        if let Some((_, ty)) = params.iter().find(|(n, _)| *n == p.name) {
            if p.take {
                walk.own(&mut st, &p.name, p.pos, ty);
            } else {
                walk.track(&mut st, &p.name, p.pos, ty);
            }
        }
    }
    walk.block(&mut st, &f.body, flow);
    // What the function owns that it did not hand on ends with it.
    let dying = walk.dying(&mut st, 0);
    if let Some(last) = f.body.last() {
        walk.record(Site::After(addr(last)), dying);
    }
    walk.dropped(&st);
    walk.unmarked
}

fn written((name, fields): &Path) -> String {
    std::iter::once(name.as_str())
        .chain(fields.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(".")
}

/// Whether one path is the other or a part of it.
fn overlap(a: &Path, b: &Path) -> bool {
    a.0 == b.0 && a.1.iter().zip(&b.1).all(|(x, y)| x == y)
}

impl<'a> Walk<'a> {
    /// The name and fields an expression reads, if it reads a place. A name
    /// that is no value, as the enum in `Pet.none` is not, is no place.
    fn place(&self, e: &Expr) -> Option<Path> {
        match e {
            Expr::Name { name, .. } => (self.types.contains_key(&addr(e))
                && !self.top_value_names.contains_key(&addr(e)))
            .then(|| (name.clone(), Vec::new())),
            Expr::Field { of, name, .. } => {
                let (root, mut fields) = self.place(of)?;
                fields.push(name.clone());
                Some((root, fields))
            }
            _ => None,
        }
    }

    /// The root place borrowed when slicing `e`. Walks through field accesses
    /// and indexing (`xss[0]`, `boxes[0].xs`), dropping projections below any
    /// index so the borrow attaches to the indexed container place, and clears
    /// projections when `path.0` is an aliased loop element.
    fn borrow_place(&self, e: &Expr) -> Option<Path> {
        fn go(walk: &Walk<'_>, e: &Expr) -> Option<(Path, bool)> {
            match e {
                Expr::Name { name, .. } => (walk.types.contains_key(&addr(e))
                    && !walk.top_value_names.contains_key(&addr(e)))
                .then(|| ((name.clone(), Vec::new()), false)),
                Expr::Field { of, name, .. } => {
                    let (mut path, indexed) = go(walk, of)?;
                    if !indexed {
                        path.1.push(name.clone());
                    }
                    Some((path, indexed))
                }
                Expr::Index { of, .. } => {
                    let (path, _) = go(walk, of)?;
                    Some((path, true))
                }
                _ => None,
            }
        }
        let (mut path, _) = go(self, e)?;
        if let Some(root) = self.alias.get(&path.0) {
            path = (root.clone(), Vec::new());
        }
        Some(path)
    }

    /// Whether an expression is a name that holds a value, or a field or an
    /// item of one, which a call gives away and does not make.
    fn written_place(&self, e: &Expr) -> bool {
        match e {
            Expr::Name { .. } => {
                self.types.contains_key(&addr(e)) && !self.top_value_names.contains_key(&addr(e))
            }
            Expr::Field { of, .. } | Expr::Index { of, .. } => self.written_place(of),
            _ => false,
        }
    }

    /// The parameter of the function that a path is, if it is of a function
    /// type.
    fn fn_param(&self, path: &Path) -> Option<&'a Param> {
        let f: &'a Function = self.f;
        let own = path.1.is_empty() && self.inside.iter().all(|fr| !fr.own.contains(&path.0));
        (own.then(|| f.params.iter().find(|p| p.name == path.0 && p.ty.function))).flatten()
    }

    fn copies(&self, e: &Expr) -> bool {
        (self.types.get(&addr(e))).is_none_or(|ty| copies(self.defs, self.scope, ty))
    }

    /// The type an expression gives after any implicit single-step enum
    /// wrapping, or its unwrapped type otherwise.
    fn value_type(&self, e: &Expr) -> Option<&'a Ty> {
        self.wrapped
            .get(&addr(e))
            .map(|(ty, _)| ty)
            .or_else(|| self.types.get(&addr(e)))
    }

    /// Whether a value of the type may hold a child task.
    fn holds(&self, ty: &Ty) -> bool {
        may_hold(self.defs, ty, &mut Vec::new())
    }

    /// Notes that the names own values that may hold a child task, which they
    /// drop where they end if they have not handed them on.
    fn record(&mut self, site: Site, items: Vec<Dropped>) {
        if items.is_empty() {
            return;
        }
        let list = self.drops.at.entry(site).or_default();
        for item in items {
            if !list.contains(&item) {
                list.push(item);
            }
        }
    }

    /// Leaves the block, the arm, or the lambda the walk is in: the names bound
    /// in it can be used no more.
    fn leave(&mut self) {
        self.depth -= 1;
        let depth = self.depth;
        self.visible.retain(|(_, d)| *d <= depth);
    }

    /// Takes the names that own a value and are at least `depth` deep out of
    /// the state, as they end.
    fn dying(&mut self, st: &mut State, depth: usize) -> Vec<Dropped> {
        let mut dropped = Vec::new();
        if let Some(moved) = st {
            moved.own.retain(|o| {
                let dies = o.depth >= depth;
                if dies {
                    dropped.push(Dropped::whole(o));
                }
                !dies
            });
        }
        dropped
    }

    /// Notes that a name was bound to a value that may hold a child task, and
    /// owns it unless it is lent.
    fn track(&mut self, st: &mut State, name: &str, pos: Pos, ty: &Ty) {
        if self.lent.contains_key(name) || !self.holds(ty) {
            return;
        }
        if holds_handle(self.defs, ty, &mut Vec::new()) {
            self.handles.insert(
                name.to_string(),
                (
                    self.defs.text(ty, self.scope),
                    handle_effects(self.defs, ty),
                ),
            );
        } else {
            self.handles.remove(name);
        }
        // A name that is bound again keeps the place it was first bound at.
        let outer = (self.visible.iter())
            .find(|(n, depth)| n == name && *depth < self.depth)
            .and_then(|_| self.bound.get(name).copied());
        let (pos, depth) = outer.unwrap_or((pos, self.depth));
        self.bound.insert(name.to_string(), (pos, depth));
        if let Some(moved) = st {
            moved.own.retain(|o| o.name != name);
            moved.own.push(Own {
                name: name.to_string(),
                pos,
                depth,
                handed: Vec::new(),
            });
        }
    }

    /// Notes that a value was bound that must be taken, if its type has no
    /// `Discard`.
    fn own(&mut self, st: &mut State, name: &str, pos: Pos, ty: &Ty) {
        self.track(st, name, pos, ty);
        if self.lent.contains_key(name) || undiscardable(self.defs, self.scope, ty).is_none() {
            return;
        }
        if let Some(moved) = st {
            let held = Held {
                name: name.to_string(),
                fields: Vec::new(),
                pos,
                ty: ty.clone(),
            };
            moved.held.retain(|h| h.name != name);
            moved.held.push(held);
        }
    }

    /// Reports each value that may be dropped where `st` is, as the function
    /// ends there, or as the lambda that returns does, which drops only what
    /// it holds itself.
    fn dropped(&mut self, st: &State) {
        let Some(moved) = st else {
            return;
        };
        let outer = self.inside.last().map(|f| f.outer.clone());
        for h in &moved.held {
            if outer
                .as_ref()
                .is_some_and(|o| o.iter().any(|(n, p)| *n == h.name && *p == h.pos))
            {
                continue;
            }
            let Some(cause) = undiscardable(self.defs, self.scope, &h.ty) else {
                continue;
            };
            let (why, fix) = why_dropped(self.defs, self.scope, &h.ty, cause);
            let place = written(&(h.name.clone(), h.fields.clone()));
            // `_ =` is no name, so it says what it was written to do.
            let message = if is_discard(&h.name) && h.fields.is_empty() {
                let ty = self.defs.text(&h.ty, self.scope);
                format!("`_ =` throws this `{ty}` away{why}")
            } else {
                format!("`{place}` is dropped here, as nothing takes it{why}")
            };
            if let Some(error) = self.error(h.pos, message) {
                error.fix = Some(fix);
            }
        }
    }

    /// Reports a value that nothing uses, as the result of a call that is
    /// a statement of its own is, when its type has no `Discard`.
    fn temporary(&mut self, e: &Expr) {
        let made = matches!(
            e,
            Expr::Call(_) | Expr::Tuple { .. } | Expr::List { .. } | Expr::Case { .. }
        ) || self.wrapped.contains_key(&addr(e));
        if !made {
            return;
        }
        let Some(ty) = self.value_type(e) else {
            return;
        };
        let Some(cause) = undiscardable(self.defs, self.scope, ty) else {
            return;
        };
        let (why, fix) = why_dropped(self.defs, self.scope, ty, cause);
        let message = format!("this value is dropped, as nothing takes it{why}");
        if let Some(error) = self.error(e.pos(), message) {
            error.fix = Some(fix);
        }
    }

    /// Whether a value that is read by fields is made where it is read, as
    /// the result of a call or an owned `if`/`match`, and so is bound to no name.
    fn made_root(&self, e: &Expr) -> bool {
        match e {
            Expr::Field { of, .. } => self.made_root(of),
            Expr::Match(m) => matches!(
                self.classify_match_ownership(m),
                Some(MatchOwnership::AllOwned | MatchOwnership::Mixed)
            ),
            e => matches!(
                e,
                Expr::Call(_) | Expr::Tuple { .. } | Expr::List { .. } | Expr::Case { .. }
            ),
        }
    }

    /// Classifies whether the non-diverging arms of `m` borrow outer places,
    /// all yield newly-owned values, or mix both. Returns `None` when every arm
    /// diverges.
    fn classify_match_ownership(&self, m: &Match) -> Option<MatchOwnership> {
        let mut has_owned = false;
        let mut has_borrowed = false;
        for arm in &m.arms {
            match arm.body.last() {
                Some(Stmt::Expr(tail)) => match self.classify_expr_ownership(tail) {
                    None => {}
                    Some(MatchOwnership::AllOwned) => has_owned = true,
                    Some(MatchOwnership::Borrowed) => has_borrowed = true,
                    Some(MatchOwnership::Mixed) => {
                        has_owned = true;
                        has_borrowed = true;
                    }
                },
                _ => has_borrowed = true,
            }
        }
        match (has_owned, has_borrowed) {
            (false, false) => None,
            (true, false) => Some(MatchOwnership::AllOwned),
            (false, true) => Some(MatchOwnership::Borrowed),
            (true, true) => Some(MatchOwnership::Mixed),
        }
    }

    fn classify_expr_ownership(&self, e: &Expr) -> Option<MatchOwnership> {
        match e {
            Expr::Return { .. } | Expr::Break { .. } => None,
            Expr::Match(inner) => self.classify_match_ownership(inner),
            Expr::Call(_) | Expr::Tuple { .. } | Expr::List { .. } | Expr::Case { .. } => {
                Some(MatchOwnership::AllOwned)
            }
            Expr::Field { of, .. } => {
                if let Some((root, _)) = self.place(e) {
                    if self.visible.iter().any(|(n, _)| *n == root)
                        || self.f.params.iter().any(|p| p.name == root)
                    {
                        Some(MatchOwnership::Borrowed)
                    } else {
                        Some(MatchOwnership::AllOwned)
                    }
                } else {
                    self.classify_expr_ownership(of)
                }
            }
            Expr::Name { .. } => {
                if let Some((root, _)) = self.place(e)
                    && !self.visible.iter().any(|(n, _)| *n == root)
                    && !self.f.params.iter().any(|p| p.name == root)
                {
                    Some(MatchOwnership::AllOwned)
                } else {
                    Some(MatchOwnership::Borrowed)
                }
            }
            _ => Some(MatchOwnership::Borrowed),
        }
    }

    fn check_temp_discard(&mut self, e: &Expr) {
        if let Some(ty) = self.value_type(e)
            && let Some(cause) = undiscardable(self.defs, self.scope, ty)
        {
            let (why, fix) = why_dropped(self.defs, self.scope, ty, cause);
            let message = format!("this value is dropped, as nothing takes it{why}");
            if let Some(error) = self.error(e.pos(), message) {
                error.fix = Some(fix);
            }
        }
    }

    /// Reports each other field of the value `of`, which is not bound to a name,
    /// that has no `Discard`, as the field `name` is taken and what is left of
    /// the value is dropped.
    fn left_of_field(&mut self, of: &Expr, name: &str) {
        let Some(Ty::Struct(s, args)) = self.types.get(&addr(of)).cloned() else {
            return;
        };
        let fields = &self.defs.file.structs[s].fields;
        let taken = fields
            .iter()
            .zip(&self.defs.fields[s])
            .find(|(f, _)| f.name == name)
            .map(|(_, t)| t.subst(&args));
        // A field that is duplicated is read and not taken, so the whole of
        // the value is dropped, as one that only a lend reads is.
        if taken.is_none_or(|t| copies(self.defs, self.scope, &t)) {
            let whole = Ty::Struct(s, args);
            if let Some(cause) = undiscardable(self.defs, self.scope, &whole) {
                let (why, fix) = why_dropped(self.defs, self.scope, &whole, cause);
                let message = format!("this value is dropped, as nothing takes it{why}");
                if let Some(error) = self.error(of.pos(), message) {
                    error.fix = Some(fix);
                }
            }
            return;
        }
        for (f, t) in fields.iter().zip(&self.defs.fields[s]) {
            if f.name == name {
                continue;
            }
            let t = t.subst(&args);
            let Some(cause) = undiscardable(self.defs, self.scope, &t) else {
                continue;
            };
            let (why, fix) = why_dropped(self.defs, self.scope, &t, cause);
            let message = format!(
                "this value is dropped, as nothing takes its field `{}`{why}",
                f.name
            );
            if let Some(error) = self.error(of.pos(), message) {
                error.fix = Some(fix);
            }
        }
    }

    /// Notes each name a pattern binds to a part of a value of type `ty`.
    fn own_pattern(&mut self, st: &mut State, pattern: &Pattern, ty: &Ty) {
        match (pattern, ty) {
            (Pattern::Bind { name, pos, var }, ty) => {
                let key = discard_slot(name, *pos, var.is_some());
                self.own(st, &key, *pos, ty);
            }
            (
                Pattern::Case {
                    name,
                    inner: Some(inner),
                    ..
                },
                Ty::Enum(e, args),
            ) => {
                if let Some(c) = self.defs.case_of(*e, name)
                    && let Some(held) = self.defs.cases[*e][c].as_ref()
                {
                    self.own_pattern(st, inner, &held.subst(args));
                }
            }
            (Pattern::Tuple { items, .. }, Ty::Tuple(tys)) => {
                for (p, t) in items.iter().zip(tys) {
                    self.own_pattern(st, p, t);
                }
            }
            (Pattern::List { items, .. }, Ty::List(of)) => {
                for p in items {
                    self.own_pattern(st, p, &of[0]);
                }
            }
            _ => {}
        }
    }

    /// Notes that `holder` holds slices (or values containing slices) borrowed
    /// from each `List` place in `borrows`.
    fn record_borrows(st: &mut State, holder: &str, borrows: &[Path]) {
        let Some(moved) = st else {
            return;
        };
        for path in borrows {
            if !moved.borrows.iter().any(|(h, p)| h == holder && p == path) {
                moved.borrows.push((holder.to_string(), path.clone()));
            }
        }
    }

    /// Propagates `borrows` to each name bound by `pattern` whose type may hold
    /// a borrowed slice or text.
    fn borrow_pattern(&self, st: &mut State, pattern: &Pattern, ty: &Ty, borrows: &[Path]) {
        if borrows.is_empty() {
            return;
        }
        match (pattern, ty) {
            (Pattern::Bind { name, pos, var }, ty) => {
                if may_hold_borrow(self.defs, ty, &mut Vec::new()) {
                    let key = discard_slot(name, *pos, var.is_some());
                    Self::record_borrows(st, &key, borrows);
                }
            }
            (
                Pattern::Case {
                    name,
                    inner: Some(inner),
                    ..
                },
                Ty::Enum(e, args),
            ) => {
                if let Some(c) = self.defs.case_of(*e, name)
                    && let Some(held) = self.defs.cases[*e][c].as_ref()
                {
                    self.borrow_pattern(st, inner, &held.subst(args), borrows);
                }
            }
            (Pattern::Tuple { items, .. }, Ty::Tuple(tys)) => {
                for (p, t) in items.iter().zip(tys) {
                    self.borrow_pattern(st, p, t, borrows);
                }
            }
            (Pattern::List { items, .. }, Ty::List(of) | Ty::Slice(of)) => {
                for p in items {
                    self.borrow_pattern(st, p, &of[0], borrows);
                }
            }
            _ => {}
        }
    }

    /// Marks every active borrow whose source path overlaps `changed` as
    /// invalidated at `at`.
    fn invalidate_borrows_in(moved: &mut Moved, changed: &Path, at: Pos) {
        let affected: Vec<(String, Path)> = moved
            .borrows
            .iter()
            .filter(|(_, p)| overlap(p, changed))
            .cloned()
            .collect();
        for (holder, borrowed) in affected {
            if !moved
                .invalidated
                .iter()
                .any(|(h, p, _)| *h == holder && *p == borrowed)
            {
                moved.invalidated.push((holder, borrowed, at));
            }
        }
    }

    /// Marks every active borrow overlapping `changed` as invalidated at `at`.
    fn invalidate_borrows(st: &mut State, changed: &Path, at: Pos) {
        if let Some(moved) = st {
            Self::invalidate_borrows_in(moved, changed, at);
        }
    }

    /// Refuses returning a slice derived from a lent or `mut` list.
    fn check_returned_borrows(&mut self, pos: Pos, borrows: &[Path]) {
        for borrowed in borrows {
            if let Some(by) = self.lent.get(&borrowed.0).cloned() {
                let whole = if borrowed.1.is_empty() {
                    format!("`{}` is lent to {by}", borrowed.0)
                } else {
                    format!(
                        "`{}` is a part of `{}`, which is lent to {by}",
                        written(borrowed),
                        borrowed.0
                    )
                };
                if let Some(error) = self.error(
                    pos,
                    format!("{whole}, and a slice of a lent list cannot be returned"),
                ) && by != "this `loop`"
                {
                    let fix = if by.starts_with("this lambda") {
                        format!(
                            "write `take` before the type of `{}` in the function type",
                            borrowed.0
                        )
                    } else {
                        format!("write `take` before the type of `{}`", borrowed.0)
                    };
                    error.fix = Some(fix);
                }
            } else if self.changed.contains(&borrowed.0) {
                let whole = if borrowed.1.is_empty() {
                    format!("`{}` is marked `mut`", borrowed.0)
                } else {
                    format!(
                        "`{}` is a part of `{}`, which is marked `mut`",
                        written(borrowed),
                        borrowed.0
                    )
                };
                let f = written_name(&self.f.name);
                self.error(
                    pos,
                    format!(
                        "{whole}, so `{f}` gives it back when it returns, and a slice of it cannot be returned"
                    ),
                );
            }
        }
    }

    /// What is left of `h` to take when its part at `fields` is taken: each
    /// other field, along the way to it, whose type has no `Discard`.
    fn leftover(&self, h: &Held, fields: &[String]) -> Vec<Held> {
        let mut left = Vec::new();
        let mut at = h.fields.clone();
        let mut ty = h.ty.clone();
        for field in &fields[h.fields.len()..] {
            let Ty::Struct(s, args) = &ty else {
                break;
            };
            let names = &self.defs.file.structs[*s].fields;
            let mut inner = None;
            for (f, t) in names.iter().zip(&self.defs.fields[*s]) {
                let t = t.subst(args);
                if f.name == *field {
                    inner = Some(t);
                } else if undiscardable(self.defs, self.scope, &t).is_some() {
                    let mut of = at.clone();
                    of.push(f.name.clone());
                    left.push(Held {
                        name: h.name.clone(),
                        fields: of,
                        pos: h.pos,
                        ty: t,
                    });
                }
            }
            let Some(inner) = inner else {
                break;
            };
            at.push(field.clone());
            ty = inner;
        }
        left
    }

    fn error(&mut self, pos: Pos, message: String) -> Option<&mut Error> {
        if !self.reported.insert(pos) {
            return None;
        }

        self.errors.push(Error::new(pos, message));
        self.errors.last_mut()
    }

    /// Reads a place. Whether the value was lent and which `List` places it
    /// borrows from is what it gives.
    fn read(&mut self, st: &mut State, e: &Expr, path: Path, flow: Flow) -> Eval {
        let Some(moved) = st else {
            return Eval::none();
        };
        let lent = self.lent.get(&path.0).cloned();
        let expr_may_borrow = self
            .value_type(e)
            .is_none_or(|ty| may_hold_borrow(self.defs, ty, &mut Vec::new()));
        let borrows: Vec<Path> = if expr_may_borrow {
            moved
                .borrows
                .iter()
                .filter(|(holder, _)| *holder == path.0)
                .map(|(_, p)| p.clone())
                .collect()
        } else {
            Vec::new()
        };
        if let Some((_, borrowed, at)) = moved
            .invalidated
            .iter()
            .find(|(holder, _, _)| *holder == path.0)
            .cloned()
        {
            let holder = (self.via.as_ref())
                .map(|f| format!(", and `{f}` holds it"))
                .unwrap_or_default();
            let message = format!(
                "`{}` is used here, after `{}` that it borrows was changed or given away at {}:{}{holder}",
                written(&path),
                written(&borrowed),
                at.line,
                at.col
            );
            self.error(e.pos(), message);
            return Eval { lent, borrows };
        }
        let Some(moved) = st else {
            return Eval { lent, borrows };
        };
        // A value that is read to be given on is the one it is given to that
        // drops it, so a name that holds a child hands it on.
        // A field of a child is read to act on the child, as `join` does with
        // its number, so that reads it too.
        let of_child = matches!(e, Expr::Field { of, .. }
            if matches!(self.types.get(&addr(&**of)), Some(Ty::Struct(s, _)) if Some(*s) == self.defs.task));
        let holds_value = of_child
            || self
                .value_type(e)
                .is_some_and(|ty| !copies(self.defs, self.scope, ty) && self.holds(ty));
        if holds_value
            && (!matches!(flow, Flow::Lend) || of_child || self.given_back.contains(&addr(e)))
        {
            let aliased = self.alias.contains_key(&path.0);
            let root = self.alias.get(&path.0).unwrap_or(&path.0).clone();
            if aliased {
                self.consumed.insert(root.clone());
            }
            if path.1.is_empty() || of_child || aliased {
                moved.own.retain(|o| o.name != root && o.name != path.0);
            } else if let Some(o) = moved.own.iter_mut().find(|o| o.name == root) {
                // A field that is given on is not dropped with the rest.
                let covered = o.handed.iter().any(|h| path.1.starts_with(h));
                if !covered {
                    o.handed.retain(|h| !h.starts_with(&path.1));
                    o.handed.push(path.1.clone());
                }
            }
        }
        // A value is taken where a value without `Copy` would be given away:
        // looking at it, lending it, and reading a part of it take nothing.
        // A part that has no `Discard` is taken, and each other part of what
        // holds it that has none is left to be taken.
        let part = (!path.1.is_empty() && !matches!(flow, Flow::Lend))
            .then(|| self.types.get(&addr(e)))
            .flatten()
            .is_some_and(|ty| undiscardable(self.defs, self.scope, ty).is_some());
        if !matches!(flow, Flow::Lend) && path.1.is_empty() {
            moved.held.retain(|h| h.name != path.0);
        }
        if part && !moved.gone.iter().any(|(p, _)| overlap(p, &path)) {
            let mut parts = Vec::new();
            moved.held.retain(|h| {
                let covers = h.name == path.0 && path.1.starts_with(&h.fields);
                if covers {
                    parts.push(h.clone());
                }
                !covers
            });
            for h in parts {
                moved.held.extend(self.leftover(&h, &path.1));
            }
        }
        if let Some((_, at)) = moved.gone.iter().find(|(p, _)| overlap(p, &path)) {
            let holder = (self.via.as_ref())
                .map(|f| format!(", and `{f}` holds it"))
                .unwrap_or_default();
            let message = format!(
                "`{}` is used here, after it was given away at {}:{}{holder}",
                written(&path),
                at.line,
                at.col
            );
            let ty = self.types.get(&addr(e));
            let blame = ty.and_then(|ty| lacking(self.defs, self.scope, COPY, ty));
            let duplicable = match ty {
                Some(Ty::List(of)) => copies(self.defs, self.scope, &of[0]),
                _ => false,
            };
            let fix = match blame {
                Some(p) => Some(format!("write `{}: Copy`", self.scope.names[p])),
                None if duplicable => Some(format!(
                    "write `copy({})` where two lists are meant",
                    written(&path)
                )),
                None => None,
            };
            self.reused.insert(path.0.clone());
            if let Some(error) = self.error(e.pos(), message) {
                error.fix = fix;
            }
            return Eval { lent, borrows };
        }
        // A parameter marked `mut` is given back when the function returns,
        // so it is not given away, nor is a part of it that has no `Copy`.
        if self.changed.contains(&path.0)
            && !matches!(flow, Flow::Lend)
            && !self.given_back.contains(&addr(e))
            && !self.copies(e)
        {
            let what = match flow {
                Flow::Bind => "bound to another name".to_string(),
                Flow::Returned => "returned".to_string(),
                Flow::Stored => "stored".to_string(),
                Flow::Taken(callee) => format!("passed to the `take` parameter of `{callee}`"),
                Flow::LoopTake => "taken by `loop`".to_string(),
                Flow::ForTake => "taken by `for`".to_string(),
                Flow::Lend => unreachable!("checked"),
            };
            let whole = if path.1.is_empty() {
                format!("`{}` is marked `mut`", path.0)
            } else {
                format!(
                    "`{}` is a part of `{}`, which is marked `mut`",
                    written(&path),
                    path.0
                )
            };
            let f = written_name(&self.f.name);
            self.error(
                e.pos(),
                format!("{whole}, so `{f}` gives it back when it returns, and it cannot be {what}"),
            );
            return Eval { lent, borrows };
        }
        // A function that is called once has no `Copy`. A lent function has,
        // but it is not given to a parameter that takes its function.
        let function = self.fn_param(&path);
        let once = function.is_some_and(|p| p.take);
        let lent_function = function.is_some_and(|p| !p.take) && matches!(flow, Flow::Taken(_));
        if once && matches!(flow, Flow::Lend) {
            let message = format!(
                "`{}` is given to a parameter that may call it more than once, and it can be called once",
                path.0
            );
            if let Some(moved) = st {
                moved.held.retain(|h| h.name != path.0);
            }
            if let Some(error) = self.error(e.pos(), message) {
                error.fix =
                    Some("write `take` before the function type of that parameter".to_string());
            }
            return Eval { lent, borrows };
        }
        if !once && !lent_function && self.copies(e) {
            return Eval { lent, borrows };
        }
        // A lambda gives away what it did not define or take, and the
        // lambda is spent by its call, which the parameter it is passed to
        // must say.
        if lent.is_none()
            && !matches!(flow, Flow::Lend)
            && let Some(frame) = self.inside.last_mut()
            && !frame.own.contains(&path.0)
        {
            frame
                .gives
                .push((path.0.clone(), e.pos(), self.types.get(&addr(e)).cloned()));
        }
        match flow {
            Flow::Lend => {}
            Flow::Bind if lent.is_some() => {}
            Flow::Bind => {
                Self::invalidate_borrows_in(moved, &path, e.pos());
                moved.gone.push((path, e.pos()));
            }
            _ if lent.is_some() => {
                let by = lent.clone().unwrap_or_default();
                let what = match flow {
                    Flow::Returned => "returned".to_string(),
                    Flow::Stored => "stored".to_string(),
                    Flow::Taken(callee) => {
                        format!("passed to the `take` parameter of `{callee}`")
                    }
                    Flow::LoopTake => "taken by `loop`".to_string(),
                    Flow::ForTake => "taken by `for`".to_string(),
                    Flow::Lend | Flow::Bind => unreachable!("handled above"),
                };
                let whole = if path.1.is_empty() {
                    format!("`{}` is lent to {by}", path.0)
                } else {
                    format!(
                        "`{}` is a part of `{}`, which is lent to {by}",
                        written(&path),
                        path.0
                    )
                };
                let fix = if by.starts_with("this lambda") {
                    format!(
                        "write `take` before the type of `{}` in the function type",
                        path.0
                    )
                } else {
                    format!("write `take` before the type of `{}`", path.0)
                };
                if let Some(error) = self.error(
                    e.pos(),
                    format!("{whole}, and a lent value cannot be {what}"),
                ) && by != "this `loop`"
                {
                    error.fix = Some(fix);
                }
            }
            _ => {
                Self::invalidate_borrows_in(moved, &path, e.pos());
                moved.gone.push((path, e.pos()));
            }
        }
        Eval { lent, borrows }
    }

    /// Reads an expression, whose value goes where `flow` says. It gives
    /// whether the value is lent and which `List` places it borrows from.
    fn eval(&mut self, st: &mut State, e: &Expr, flow: Flow) -> Eval {
        if st.is_none() {
            return Eval::none();
        }
        if let Some(path) = self.place(e) {
            // A lambda that is bound and stored or returned by its name gives away
            // the values it holds, as one that is stored or returned where it is
            // written does.
            if matches!(e, Expr::Name { .. })
                && !matches!(flow, Flow::Lend | Flow::Bind)
                && let Some(held) = self.holding.get(&path.0).cloned()
            {
                for name in held {
                    let all: Vec<&Expr> = {
                        let mut all = Vec::new();
                        for value in values(&self.f.body) {
                            super::walk(value, &mut all);
                        }
                        all
                    };
                    let read = all
                        .into_iter()
                        .find(|e| matches!(e, Expr::Name { name: n, .. } if *n == name));
                    if let Some(read) = read {
                        self.read(st, read, (name, Vec::new()), flow);
                    }
                }
            }
            let out = self.read(st, e, path, flow);
            if matches!(flow, Flow::Returned) {
                self.check_returned_borrows(e.pos(), &out.borrows);
            }
            return out;
        }
        let projected = std::mem::take(&mut self.projecting);
        // A value that is made and only looked at is dropped.
        if matches!(flow, Flow::Lend) {
            self.temporary(e);
            let made = matches!(
                e,
                Expr::Call(_) | Expr::Tuple { .. } | Expr::List { .. } | Expr::Case { .. }
            );
            if made && !projected && self.types.get(&addr(e)).is_some_and(|ty| self.holds(ty)) {
                self.drops.temps.insert(addr(e));
            }
        }
        let out = match e {
            Expr::Text { .. }
            | Expr::Number { .. }
            | Expr::Float { .. }
            | Expr::Unbuilt { .. }
            | Expr::Hole { .. } => Eval::none(),
            Expr::Interp { parts, .. } => {
                for part in parts {
                    if let Part::Expr(value) = part {
                        self.eval(st, value, Flow::Lend);
                    }
                }
                Eval::none()
            }
            Expr::Name { .. } => Eval::none(),
            Expr::Field { of, name, .. } => {
                let made = self.made_root(of);
                let is_list_size =
                    name == "size" && matches!(self.types.get(&addr(&**of)), Some(Ty::List(_)));
                let read_only = is_list_size
                    || (!projected && made && (self.copies(e) || matches!(flow, Flow::Lend)));
                if !read_only {
                    self.projecting = true;
                }
                let inner = self.eval(
                    st,
                    of,
                    if read_only || matches!(**of, Expr::Field { .. }) {
                        Flow::Lend
                    } else {
                        Flow::Stored
                    },
                );
                self.projecting = false;
                if made {
                    self.left_of_field(of, name);
                }
                let borrows = if self
                    .value_type(e)
                    .is_none_or(|ty| may_hold_borrow(self.defs, ty, &mut Vec::new()))
                {
                    inner.borrows
                } else {
                    Vec::new()
                };
                Eval {
                    lent: inner.lent,
                    borrows,
                }
            }
            Expr::Call(call) => {
                // A call of a lambda that holds names reads them, so they are
                // not given away while it can still be called.
                if call.qualifier.is_none()
                    && let Some(held) = self.holding.get(&call.callee).cloned()
                {
                    self.via = Some(call.callee.clone());
                    for name in held {
                        let read = Expr::Name {
                            name: name.clone(),
                            pos: call.name_pos,
                        };
                        self.read(st, &read, (name, Vec::new()), Flow::Lend);
                    }
                    self.via = None;
                }
                let arg_borrows = self.call(st, call);
                let borrows = if !arg_borrows.is_empty()
                    && self
                        .value_type(e)
                        .is_none_or(|ty| may_hold_borrow(self.defs, ty, &mut Vec::new()))
                {
                    arg_borrows
                } else {
                    Vec::new()
                };
                Eval {
                    lent: None,
                    borrows,
                }
            }
            Expr::Case { payload, .. } => {
                let borrows = if let Some(payload) = payload {
                    self.eval(st, payload, Flow::Stored).borrows
                } else {
                    Vec::new()
                };
                Eval {
                    lent: None,
                    borrows,
                }
            }
            Expr::Match(m) => {
                let propagate = self.propagating_mixed_expr == Some(addr(e));
                if propagate {
                    self.propagating_mixed_expr = None;
                }
                let kind = if matches!(flow, Flow::Lend)
                    && self.value_type(e).is_some_and(|ty| self.holds(ty))
                {
                    self.classify_match_ownership(m)
                } else {
                    None
                };
                match kind {
                    Some(MatchOwnership::AllOwned) => {
                        let mut owned_arms = HashSet::new();
                        let out = self.matching(st, m, Flow::Bind, Some((&mut owned_arms, true)));
                        if !projected {
                            if out.lent.is_none() {
                                if !propagate {
                                    self.check_temp_discard(e);
                                    self.drops.temps.insert(addr(e));
                                }
                            } else if !owned_arms.is_empty() {
                                if !propagate {
                                    self.check_temp_discard(e);
                                }
                                self.drops
                                    .mixed_match_temps
                                    .insert(addr(m), (owned_arms, !propagate));
                            }
                        }
                        out
                    }
                    Some(MatchOwnership::Mixed) => {
                        let mut owned_arms = HashSet::new();
                        let out = self.matching(st, m, Flow::Lend, Some((&mut owned_arms, false)));
                        if !projected {
                            if !propagate {
                                self.check_temp_discard(e);
                            }
                            self.drops
                                .mixed_match_temps
                                .insert(addr(m), (owned_arms, !propagate));
                        }
                        out
                    }
                    _ => self.matching(st, m, flow, None),
                }
            }
            Expr::Arith { left, right, .. } => {
                self.eval(st, left, Flow::Lend);
                self.eval(st, right, Flow::Lend);
                Eval::none()
            }
            Expr::Tuple { items, .. } | Expr::List { items, .. } => {
                let mut borrows = Vec::new();
                for item in items {
                    let res = self.eval(st, item, Flow::Stored);
                    merge_borrows(&mut borrows, res.borrows);
                }
                Eval {
                    lent: None,
                    borrows,
                }
            }
            Expr::Index { of, index, pos } => {
                if self
                    .types
                    .get(&addr(&**of))
                    .is_some_and(|ty| self.defs.is_split_keys(ty))
                {
                    self.eval(st, index, Flow::Lend);
                    let slot = self.place(of).and_then(|path| {
                        self.for_split_keys
                            .last()
                            .and_then(|keys| keys.iter().find(|(p, _, _)| *p == path))
                            .map(|(_, s, depth)| (s.clone(), *depth))
                    });
                    if let Some((slot, for_lambda_depth)) = slot {
                        if let Some(moved) = st {
                            let slot_path = (slot.clone(), Vec::new());
                            if let Some((_, at)) =
                                moved.gone.iter().find(|(p, _)| overlap(p, &slot_path))
                            {
                                let message = format!(
                                    "`{}` is used here, after it was given away at {}:{}",
                                    written_expr(e),
                                    at.line,
                                    at.col
                                );
                                self.reused.insert(slot);
                                self.error(*pos, message);
                            } else if !matches!(flow, Flow::Lend) {
                                if self.inside.len() > for_lambda_depth {
                                    let name = written_expr(e);
                                    if for_lambda_depth > 0 {
                                        self.inside[for_lambda_depth - 1].own.insert(name.clone());
                                    }
                                    if let Some(frame) = self.inside.last_mut() {
                                        frame.gives.push((
                                            name,
                                            *pos,
                                            self.types.get(&addr(e)).cloned(),
                                        ));
                                    }
                                }
                                moved.gone.push((slot_path, *pos));
                            }
                        }
                    } else {
                        self.eval(st, of, flow);
                    }
                    return Eval::none();
                }
                let inner = self.eval(st, of, Flow::Lend);
                self.eval(st, index, Flow::Lend);
                self.indexed(*pos, of, index);
                let borrows = if !inner.borrows.is_empty()
                    && self
                        .value_type(e)
                        .is_none_or(|ty| may_hold_borrow(self.defs, ty, &mut Vec::new()))
                {
                    inner.borrows
                } else {
                    Vec::new()
                };
                let temp_container = self.borrow_place(of).is_none()
                    && self
                        .types
                        .get(&addr(&**of))
                        .is_some_and(|ty| self.holds(ty));
                let lent = if temp_container {
                    Some("a temporary container".to_string())
                } else {
                    inner.lent.or_else(|| {
                        matches!(
                            self.types.get(&addr(&**of)),
                            Some(
                                Ty::List(_)
                                    | Ty::Slice(_)
                                    | Ty::Array(..)
                                    | Ty::Matrix(..)
                                    | Ty::DynArray(..)
                            )
                        )
                        .then(|| "this container".to_string())
                    })
                };
                Eval { lent, borrows }
            }
            Expr::Slice { of, from, to, .. } => {
                self.projecting = true;
                let mut inner = self.eval(st, of, Flow::Lend);
                self.projecting = false;
                for end in [from, to].into_iter().flatten() {
                    self.eval(st, end, Flow::Lend);
                }
                let is_array = matches!(
                    self.types.get(&addr(&**of)),
                    Some(Ty::Array(..) | Ty::Matrix(..))
                );
                if (matches!(self.types.get(&addr(&**of)), Some(Ty::List(_)))
                    || (is_array && !self.copies(e)))
                    && let Some(path) = self.borrow_place(of)
                {
                    merge_borrows(&mut inner.borrows, vec![path]);
                }
                let lent = if is_array && !self.copies(e) {
                    let temp_container = self.borrow_place(of).is_none()
                        && self
                            .types
                            .get(&addr(&**of))
                            .is_some_and(|ty| self.holds(ty));
                    if temp_container {
                        Some("a temporary container".to_string())
                    } else {
                        inner.lent.or_else(|| Some("this container".to_string()))
                    }
                } else {
                    None
                };
                Eval {
                    lent,
                    borrows: inner.borrows,
                }
            }
            Expr::Lambda(l) => {
                self.lambda(st, l, &[], (Kept::Lent, false));
                // A lambda that is stored or returned takes the values of what it
                // reads, as a value that is stored or returned does, so a value
                // without `Copy` is given away and one that is lent is refused.
                let mut borrows = Vec::new();
                if let Some(s) = self.defs.env_of(l) {
                    if !matches!(flow, Flow::Bind) {
                        let mut all = Vec::new();
                        for value in values(&l.body) {
                            super::walk(value, &mut all);
                        }
                        for field in &self.defs.file.structs[s].fields {
                            let read = all.iter().find(
                                |e| matches!(e, Expr::Name { name, .. } if *name == field.name),
                            );
                            if let Some(read) = read {
                                let res =
                                    self.read(st, read, (field.name.clone(), Vec::new()), flow);
                                merge_borrows(&mut borrows, res.borrows);
                            }
                        }
                    } else if let Some(moved) = st.as_ref() {
                        for field in &self.defs.file.structs[s].fields {
                            let field_borrows: Vec<Path> = moved
                                .borrows
                                .iter()
                                .filter(|(holder, _)| *holder == field.name)
                                .map(|(_, p)| p.clone())
                                .collect();
                            merge_borrows(&mut borrows, field_borrows);
                        }
                    }
                }
                Eval {
                    lent: None,
                    borrows,
                }
            }
            Expr::Loop(l) => {
                self.looping(st, l);
                Eval::none()
            }
            // The elements of a `for` have `Copy`, so each is only looked at.
            Expr::For(f) => {
                self.for_expr(st, f);
                Eval::none()
            }
            Expr::Break { pos } => {
                // Leaving a `loop x in take xs` early drops the elements not yet
                // given, which is refused when the element type has no `Discard`.
                if let Some((target, elem_ty)) =
                    self.breaks.last().and_then(|f| f.undiscardable.clone())
                {
                    let desc = self.defs.describe(&elem_ty, self.scope);
                    let of = match target {
                        Some(name) => format!("the elements of `{name}` after this one"),
                        None => "the remaining elements of this list".to_string(),
                    };
                    self.error(
                        *pos,
                        format!(
                            "{of} would be dropped, and {desc} cannot be dropped, as it has no `Discard`"
                        ),
                    );
                }
                // What the loop's block owns ends where it is left.
                let inside = self.breaks.last().map(|f| f.depth);
                if let Some(depth) = inside {
                    let dying = self.dying(st, depth);
                    self.record(Site::Leave(addr(e)), dying);
                }
                if let Some((held, over_owned_list)) =
                    self.breaks.last().and_then(|f| f.held_borrow.clone())
                {
                    self.check_held_borrow(st, &held, over_owned_list);
                }
                if let (Some(moved), Some(frame)) = (st.take(), self.breaks.last_mut()) {
                    frame.exits.push((moved, addr(e)));
                }
                Eval::none()
            }
            // A `return` ends the path where it is, as the function or the
            // lambda gives its value to its caller and no line after it runs.
            // The value goes where the result of the function or the lambda
            // goes, so a lent value is not returned and a value without
            // `Copy` is given away, as the last expression gives it away.
            Expr::Return { pos, value } => {
                if let Some(value) = value {
                    self.eval(st, value, Flow::Returned);
                }
                // What the function or the lambda owns ends where it returns.
                let base = self.inside.last().map_or(0, |f| f.depth);
                // Leaving any enclosing `loop x in take xs` of this function or
                // lambda drops its remaining elements.
                let leaving: Vec<(Option<String>, Ty)> = self
                    .breaks
                    .iter()
                    .rev()
                    .take_while(|f| f.depth >= base)
                    .filter_map(|f| f.undiscardable.clone())
                    .collect();
                for (target, elem_ty) in leaving {
                    let desc = self.defs.describe(&elem_ty, self.scope);
                    let of = match target {
                        Some(name) => format!("the elements of `{name}` after this one"),
                        None => "the remaining elements of this list".to_string(),
                    };
                    self.error(
                        *pos,
                        format!(
                            "{of} would be dropped, and {desc} cannot be dropped, as it has no `Discard`"
                        ),
                    );
                }
                let held_borrows: Vec<(String, bool)> = self
                    .breaks
                    .iter()
                    .rev()
                    .take_while(|f| f.depth >= base)
                    .filter_map(|f| f.held_borrow.clone())
                    .collect();
                for (held, over_owned_list) in held_borrows {
                    self.check_held_borrow(st, &held, over_owned_list);
                }
                let dying = self.dying(st, base);
                self.record(Site::Leave(addr(e)), dying);
                self.dropped(st);
                if let (Some(moved), Some(frame)) = (st.as_ref(), self.inside.last_mut()) {
                    frame
                        .leaves
                        .push(moved.gone.iter().map(|(p, _)| p.0.clone()).collect());
                }
                *st = None;
                Eval::none()
            }
        };
        if !projected
            && !matches!(flow, Flow::Lend)
            && matches!(
                e,
                Expr::Index { .. } | Expr::Field { .. } | Expr::Slice { .. }
            )
            && !self.copies(e)
        {
            if out.lent.as_deref() == Some("a temporary container") {
                if let Some(error) = self.error(
                    e.pos(),
                    "this element is lent from a temporary container, which is dropped at the end of this statement".to_string(),
                ) {
                    error.fix = Some("bind the container to a name first".to_string());
                }
            } else if !matches!(flow, Flow::Bind)
                && self
                    .types
                    .get(&addr(e))
                    .is_some_and(|ty| holds_concrete_owned(self.defs, ty, &mut Vec::new()))
                && let Some(by) = out.lent.as_deref()
            {
                let what = match flow {
                    Flow::Returned => "returned".to_string(),
                    Flow::Stored => "stored".to_string(),
                    Flow::Taken(callee) => {
                        format!("passed to the `take` parameter of `{callee}`")
                    }
                    Flow::LoopTake => "taken by `loop`".to_string(),
                    Flow::ForTake => "taken by `for`".to_string(),
                    Flow::Lend | Flow::Bind => unreachable!("checked"),
                };
                self.error(
                    e.pos(),
                    format!("this element is lent from {by}, so it cannot be {what}"),
                );
            }
        }
        if matches!(flow, Flow::Returned) {
            self.check_returned_borrows(e.pos(), &out.borrows);
        }
        out
    }

    /// The statements of a block, whose last gives the value that goes where
    /// `flow` says. It gives whether that value is lent and what it borrows.
    fn block(&mut self, st: &mut State, stmts: &[Stmt], flow: Flow) -> Eval {
        self.depth += 1;
        let out = self.statements(st, stmts, flow);
        // What the block owns ends with it.
        let dying = self.dying(st, self.depth);
        if let Some(last) = stmts.last() {
            self.record(Site::After(addr(last)), dying);
        }
        self.leave();
        out
    }

    fn statements(&mut self, st: &mut State, stmts: &[Stmt], flow: Flow) -> Eval {
        let mut out = Eval::none();
        for (i, stmt) in stmts.iter().enumerate() {
            let last = i + 1 == stmts.len();
            match stmt {
                Stmt::Define {
                    name,
                    value,
                    pos,
                    var,
                    ..
                } => {
                    let reassigning = !*var && self.visible.iter().any(|(n, _)| n == name);
                    let replacing = !*var && self.changed.remove(name);
                    let res = self.eval(
                        st,
                        value,
                        if reassigning {
                            Flow::Stored
                        } else {
                            Flow::Bind
                        },
                    );
                    if replacing {
                        self.changed.insert(name.clone());
                    }
                    if reassigning {
                        Self::invalidate_borrows(st, &(name.clone(), Vec::new()), *pos);
                    }
                    if let Expr::Lambda(lambda) = value
                        && let Some(s) = self.defs.env_of(lambda)
                    {
                        let held = (self.defs.file.structs[s].fields.iter())
                            .map(|f| f.name.clone())
                            .collect();
                        self.holding.insert(name.clone(), held);
                    }
                    // A name bound to such a lambda holds what it holds.
                    if let Expr::Name { name: from, .. } = value
                        && let Some(held) = self.holding.get(from).cloned()
                    {
                        self.holding.insert(name.clone(), held);
                    }
                    let key = discard_slot(name, *pos, *var);
                    // A `mut` that is bound again drops the value it held, if
                    // it did not hand it on.
                    let old = (st.as_ref())
                        .and_then(|m| m.own.iter().find(|o| o.name == *key))
                        .map(Dropped::whole);
                    if let Some(old) = old {
                        self.record(Site::Replace(addr(stmt)), vec![old]);
                    }
                    self.bind(st, &key, res.lent);
                    Self::record_borrows(st, &key, &res.borrows);
                    if let Some(ty) = self.value_type(value) {
                        self.own(st, &key, *pos, &ty.clone());
                    }
                }
                Stmt::Assign {
                    name,
                    fields,
                    value,
                    at,
                    pos,
                    ..
                } => {
                    let replacing = fields.is_empty() && at.is_none() && self.changed.remove(name);
                    let assigned = self.eval(st, value, Flow::Stored);
                    if replacing {
                        self.changed.insert(name.clone());
                    }
                    if let Some(element) = at {
                        self.eval(st, &element.1, Flow::Lend);
                        self.projecting = true;
                        self.eval(st, &element.0, Flow::Lend);
                        self.projecting = false;
                        let target_path = self.place(&element.0).unwrap_or_else(|| {
                            (name.clone(), fields.iter().map(|f| f.0.clone()).collect())
                        });
                        Self::invalidate_borrows(st, &target_path, *pos);
                        Self::record_borrows(st, name, &assigned.borrows);
                    } else {
                        let path: Path =
                            (name.clone(), fields.iter().map(|f| f.0.clone()).collect());
                        Self::invalidate_borrows(st, &path, *pos);
                        if fields.is_empty()
                            && let Some(moved) = st
                        {
                            moved.borrows.retain(|(h, _)| h != name);
                            moved.invalidated.retain(|(h, _, _)| h != name);
                        }
                        Self::record_borrows(st, name, &assigned.borrows);
                    }
                    // An element of a list is written where the list is, which
                    // a lent list shares with what lent it.
                    if let Some(element) = at
                        && matches!(self.types.get(&addr(&element.0)), Some(Ty::List(_)))
                        && let Some(by) = self.lent.get(name).cloned()
                        && let Some(error) = self.error(
                            element.0.pos(),
                            format!("`{name}` is lent to {by}, and an element of a lent list cannot be assigned"),
                        )
                    {
                        error.fix = Some(format!("write `take` before the type of `{name}`"));
                    }
                    // The element an assignment replaces is dropped.
                    if let Some(element) = at
                        && let Some(Ty::List(of)) = self.types.get(&addr(&element.0)).cloned()
                        && has_cached((self.defs, self.scope), DISCARD, &of[0]).is_err()
                    {
                        let ty = self.defs.describe(&of[0], self.scope);
                        self.error(
                            element.0.pos(),
                            format!("assigning an element of `{name}` drops the one it held, and {ty} cannot be dropped"),
                        );
                    }
                    // The value a name held is dropped where another takes its
                    // place, unless it was handed on, and the name owns the new.
                    if let (
                        Stmt::Assign {
                            fields, at: None, ..
                        },
                        Some(ty),
                    ) = (stmt, self.value_type(value).cloned())
                        && fields.is_empty()
                        && self.holds(&ty)
                        && !self.lent.contains_key(name)
                        && let Some(moved) = st
                    {
                        if let Some(o) = moved.own.iter_mut().find(|o| o.name == *name) {
                            let old = Dropped::whole(o);
                            o.handed.clear();
                            self.record(Site::Replace(addr(stmt)), vec![old]);
                        } else if let Some(&(pos, depth)) = self.bound.get(name) {
                            moved.own.push(Own {
                                name: name.clone(),
                                pos,
                                depth,
                                handed: Vec::new(),
                            });
                        }
                    }
                    // The value a field held is dropped where another takes its
                    // place, unless it was handed on, and the field owns the new.
                    if let (
                        Stmt::Assign {
                            fields, at: None, ..
                        },
                        Some(ty),
                    ) = (stmt, self.value_type(value).cloned())
                        && !fields.is_empty()
                        && self.holds(&ty)
                        && !self.lent.contains_key(name)
                        && let Some(moved) = st
                        && let Some(o) = moved.own.iter_mut().find(|o| o.name == *name)
                    {
                        let part: Vec<String> = fields.iter().map(|f| f.0.clone()).collect();
                        if !o.handed.iter().any(|h| part.starts_with(h) && *h != part) {
                            let inside = (o.handed.iter())
                                .filter(|h| h.starts_with(&part))
                                .map(|h| h[part.len()..].to_vec())
                                .collect();
                            let old = Dropped {
                                name: name.clone(),
                                part: part.clone(),
                                except: inside,
                            };
                            o.handed.retain(|h| !h.starts_with(&part));
                            self.record(Site::Replace(addr(stmt)), vec![old]);
                        }
                    }
                    if at.is_none()
                        && let Some(moved) = st
                    {
                        let path: Path =
                            (name.clone(), fields.iter().map(|f| f.0.clone()).collect());
                        // The value a field held is dropped by the assignment,
                        // unless it was taken.
                        let kept = !moved.gone.iter().any(|(p, _)| overlap(p, &path));
                        let old = self.value_type(value).cloned();
                        let cause = old.and_then(|ty| {
                            let cause = undiscardable(self.defs, self.scope, &ty)?;
                            Some((ty, cause))
                        });
                        if let (true, Some((ty, cause)), Some(at)) = (kept, cause, fields.last()) {
                            let (why, fix) = why_dropped(self.defs, self.scope, &ty, cause);
                            let message = format!(
                                "`{}` is dropped here, as the assignment replaces it and nothing takes it{why}",
                                written(&path)
                            );
                            if let Some(error) = self.error(at.1, message) {
                                error.fix = Some(fix);
                            }
                        }
                        let Some(moved) = st else {
                            continue;
                        };
                        // A part that was taken and is assigned again is
                        // there to be taken again.
                        let retaken = moved.gone.iter().any(|(p, _)| *p == path);
                        if let (true, Some(ty), Some(at)) =
                            (retaken, self.value_type(value), fields.last())
                            && undiscardable(self.defs, self.scope, ty).is_some()
                        {
                            moved.held.push(Held {
                                name: path.0.clone(),
                                fields: path.1.clone(),
                                pos: at.1,
                                ty: ty.clone(),
                            });
                        }
                        moved
                            .gone
                            .retain(|(p, _)| !(path.0 == p.0 && p.1.starts_with(&path.1)));
                    }
                }
                Stmt::Destructure { pattern, value, .. } => {
                    let res = self.eval(st, value, Flow::Bind);
                    self.bind_pattern(st, pattern, &res.lent);
                    if let Some(ty) = self.value_type(value) {
                        let ty = ty.clone();
                        self.own_pattern(st, pattern, &ty);
                        self.borrow_pattern(st, pattern, &ty, &res.borrows);
                    }
                }
                Stmt::Expr(value) => {
                    out = self.eval(st, value, if last { flow } else { Flow::Lend });
                }
            }
        }
        out
    }

    /// Gives a name a new value, which is gone nowhere.
    fn bind(&mut self, st: &mut State, name: &str, lent: Lent) {
        if !self.visible.iter().any(|(n, _)| n == name) {
            self.visible.push((name.to_string(), self.depth));
        }
        if let Some(frame) = self.inside.last_mut() {
            frame.own.insert(name.to_string());
        }
        // Every value the name may hold is dropped, as paths that met may
        // hold different ones.
        let old: Vec<Held> = (st.as_ref())
            .map(|m| m.held.iter().filter(|h| h.name == name).cloned().collect())
            .unwrap_or_default();
        if !old.is_empty() {
            self.dropped(&Some(Moved {
                held: old,
                ..Moved::default()
            }));
        }
        if let Some(moved) = st {
            moved.gone.retain(|(p, _)| p.0 != name);
            moved.held.retain(|h| h.name != name);
            moved.borrows.retain(|(h, _)| h != name);
            moved.invalidated.retain(|(h, _, _)| h != name);
        }
        match lent {
            Some(by) => {
                self.lent.insert(name.to_string(), by);
            }
            None => {
                self.lent.remove(name);
            }
        }
    }

    fn bind_pattern(&mut self, st: &mut State, pattern: &Pattern, lent: &Lent) {
        match pattern {
            Pattern::Bind { name, pos, var } => {
                let key = discard_slot(name, *pos, var.is_some());
                self.bind(st, &key, lent.clone());
            }
            Pattern::Case { inner, .. } => {
                if let Some(inner) = inner {
                    self.bind_pattern(st, inner, lent);
                }
            }
            Pattern::Tuple { items, .. } | Pattern::List { items, .. } => {
                for item in items {
                    self.bind_pattern(st, item, lent);
                }
            }
            Pattern::Number { .. } | Pattern::Text { .. } | Pattern::Code { .. } => {}
        }
    }

    /// Whether a pattern, matched against a value of type `ty`, names a part
    /// that has no `Copy`.
    fn binds_part(&self, pattern: &Pattern, ty: &Ty) -> bool {
        match (pattern, ty) {
            (Pattern::Bind { .. }, ty) => !copies(self.defs, self.scope, ty),
            (
                Pattern::Case {
                    name,
                    inner: Some(inner),
                    ..
                },
                Ty::Enum(e, args),
            ) => match self.defs.case_of(*e, name) {
                Some(c) => (self.defs.cases[*e][c].as_ref())
                    .is_some_and(|held| self.binds_part(inner, &held.subst(args))),
                None => false,
            },
            (Pattern::Tuple { items, .. }, Ty::Tuple(tys)) => {
                items.iter().zip(tys).any(|(p, t)| self.binds_part(p, t))
            }
            (Pattern::List { items, .. }, Ty::List(of)) => {
                items.iter().any(|p| self.binds_part(p, &of[0]))
            }
            _ => false,
        }
    }

    fn matching(
        &mut self,
        st: &mut State,
        m: &Match,
        flow: Flow,
        mut mixed_owned: Option<(&mut HashSet<usize>, bool)>,
    ) -> Eval {
        let part = !matches!(m.form, Form::Is)
            && (self.types.get(&addr(&m.of))).is_some_and(|ty| {
                let ty = ty.clone();
                m.arms.iter().any(|arm| self.binds_part(&arm.pattern, &ty))
            });
        // A name a pattern binds owns the part it is bound to, so a value
        // that is matched with one is given to the arms.
        let binds =
            !matches!(m.form, Form::Is) && m.arms.iter().any(|arm| binds_name(&arm.pattern));
        let scrutinee = if part {
            Flow::Bind
        } else if binds && self.place(&m.of).is_none() {
            Flow::Stored
        } else {
            Flow::Lend
        };
        let scrutinee_res = self.eval(st, &m.of, scrutinee);
        let consumed = part && scrutinee_res.lent.is_none();
        if consumed {
            self.drops.consumed_matches.insert(addr(m));
            if let (Some(path), Some(moved)) = (self.place(&m.of), st.as_mut()) {
                let root = self.alias.get(&path.0).unwrap_or(&path.0).clone();
                moved.own.retain(|o| o.name != root && o.name != path.0);
            }
        } else if scrutinee_res.lent.is_none()
            && self.place(&m.of).is_none()
            && self
                .types
                .get(&addr(&m.of))
                .is_some_and(|ty| self.holds(ty))
        {
            self.drops.temps.insert(addr(&m.of));
        }
        let start = st.take();
        let mut end: State = None;
        let mut lent = None;
        let mut borrows = Vec::new();
        let mut ends: Vec<(&Arm, State)> = Vec::new();
        for arm in &m.arms {
            let (arm_flow, arm_is_owned, arm_mixed_tail) = match &mixed_owned {
                Some((_, true)) => (Flow::Bind, true, None),
                Some((_, false)) => match arm.body.last() {
                    Some(Stmt::Expr(tail)) => match self.classify_expr_ownership(tail) {
                        Some(MatchOwnership::AllOwned) => (Flow::Bind, true, None),
                        Some(MatchOwnership::Mixed) => (
                            Flow::Lend,
                            false,
                            matches!(tail, Expr::Match(_)).then(|| addr(tail)),
                        ),
                        _ => (Flow::Lend, false, None),
                    },
                    _ => (Flow::Lend, false, None),
                },
                None => (flow, false, None),
            };
            let mut arm_st = start.clone();
            self.depth += 1;
            self.bind_pattern(&mut arm_st, &arm.pattern, &scrutinee_res.lent);
            if let Some(ty) = self.types.get(&addr(&m.of)) {
                let ty = ty.clone();
                if consumed {
                    self.own_pattern(&mut arm_st, &arm.pattern, &ty);
                }
                self.borrow_pattern(&mut arm_st, &arm.pattern, &ty, &scrutinee_res.borrows);
            }
            let prev_prop = std::mem::replace(&mut self.propagating_mixed_expr, arm_mixed_tail);
            let arm_res = self.block(&mut arm_st, &arm.body, arm_flow);
            self.propagating_mixed_expr = prev_prop;
            if let Some((owned_arms, _)) = mixed_owned.as_mut()
                && arm_is_owned
                && arm_res.lent.is_none()
                && arm_st.is_some()
            {
                owned_arms.insert(addr(arm));
            }
            lent = lent.or(arm_res.lent);
            merge_borrows(&mut borrows, arm_res.borrows);
            // What the pattern bound ends with the arm.
            let dying = self.dying(&mut arm_st, self.depth);
            self.leave();
            self.record(Site::Arm(addr(arm)), dying);
            ends.push((arm, arm_st));
        }
        // What an arm still owns that another handed on, it drops where it
        // ends, so that every path leaves with the same names owning.
        let kept: Vec<Own> = intersection(ends.iter().filter_map(|(_, st)| st.as_ref()));
        for (arm, arm_st) in ends {
            if let Some(moved) = &arm_st {
                self.record(Site::Arm(addr(arm)), extras(moved, &kept));
            }
            end = join(end, arm_st);
        }
        // A `match` with no arm, or an `if` with no `else`, runs no block
        // for the value that matches nothing.
        if m.arms.is_empty() {
            end = start;
        }
        *st = end;
        Eval { lent, borrows }
    }

    fn for_expr(&mut self, st: &mut State, f: &crate::parser::For) {
        let mut nested_for_indices: HashSet<usize> = HashSet::new();
        for e in exprs(values(&f.round.body)) {
            if let Expr::For(inner) = e {
                for ie in exprs(values(&inner.round.body)) {
                    if matches!(ie, Expr::Index { .. }) {
                        nested_for_indices.insert(addr(ie));
                    }
                }
            }
        }
        let for_lambda_depth = self.inside.len();
        let mut consumed: Vec<(Path, String, usize)> = Vec::new();
        for e in exprs(values(&f.round.body)) {
            if let Expr::Index { of, .. } = e
                && !nested_for_indices.contains(&addr(e))
                && self
                    .types
                    .get(&addr(&**of))
                    .is_some_and(|ty| self.defs.is_split_keys(ty))
                && let Some(path) = self.place(of)
                && self.visible.iter().any(|(n, _)| *n == path.0)
                && !consumed.iter().any(|(p, _, _)| *p == path)
            {
                self.eval(st, of, Flow::ForTake);
                let slot = format!(
                    "__split_key_{}_{}",
                    self.for_split_keys.len(),
                    written(&path)
                );
                consumed.push((path, slot, for_lambda_depth));
            }
        }
        self.for_split_keys.push(consumed);
        self.looping_with(st, &f.round, true);
        self.for_split_keys.pop();
    }

    fn looping(&mut self, st: &mut State, l: &Loop) {
        self.looping_with(st, l, false);
    }

    fn looping_with(&mut self, st: &mut State, l: &Loop, is_for_round: bool) {
        let (entry, saved) = (st.clone(), self.drops.clone());
        let root = l.over.as_ref().and_then(|over| {
            over.take.is_none().then(|| match self.place(&over.value) {
                Some(path) => self.alias.get(&path.0).cloned().unwrap_or(path.0),
                None => held_name(l),
            })
        });
        if let Some(root) = &root {
            self.consumed.remove(root);
        }
        self.looping_once(st, l, is_for_round);
        // A loop over a list that gives an element on may have given on some
        // of the others in an earlier round, so it owns none of them, wherever
        // in the block it is dropped. The loop is read again with the list
        // given on where it begins.
        if let Some(root) = root
            && self.consumed.contains(&root)
        {
            *self.drops = saved;
            *st = entry;
            self.consume = Some(root);
            self.looping_once(st, l, is_for_round);
        }
    }

    fn looping_once(&mut self, st: &mut State, l: &Loop, is_for_round: bool) {
        if let Some(range) = &l.range {
            self.eval(st, &range.from, Flow::Lend);
            self.eval(st, &range.to, Flow::Lend);
        }
        let taking = l.over.as_ref().is_some_and(|o| o.take.is_some());
        let mut over_borrows = Vec::new();
        let mut over_owned_list = false;
        if let Some(over) = &l.over {
            if over.take.is_some() {
                self.eval(st, &over.value, Flow::LoopTake);
            } else {
                let made = self.place(&over.value).is_none()
                    && (self.types.get(&addr(&over.value))).is_some_and(|ty| self.holds(ty));
                over_borrows = self
                    .eval(
                        st,
                        &over.value,
                        if made { Flow::Stored } else { Flow::Lend },
                    )
                    .borrows;
                if let Some(path) = self.borrow_place(&over.value)
                    && let Some(Ty::List(of)) = self.types.get(&addr(&over.value))
                    && self.holds(&of[0])
                {
                    if !over_borrows.contains(&path) {
                        over_borrows.push(path);
                    }
                    over_owned_list = true;
                }
            }
        }
        if let Some(measure) = &l.decreases {
            self.eval(st, measure, Flow::Lend);
        }
        for invariant in &l.invariants {
            self.eval(st, invariant, Flow::Lend);
        }
        // The elements stay in the list, so the block is lent each one, unless
        // `take` gives the loop ownership of the list and each round ownership
        // of its element.
        let element = "this `loop`";
        // A loop over a value that is made where it is written holds it in a
        // name of its own until the loop ends, and what the block reads of an
        // element it reads of that value.
        let held = held_name(l);
        if !over_borrows.is_empty() {
            Self::record_borrows(st, &held, &over_borrows);
        }
        let root = (!taking)
            .then(|| {
                l.over.as_ref().map(|over| match self.place(&over.value) {
                    Some(path) => self.alias.get(&path.0).cloned().unwrap_or(path.0),
                    None => held.clone(),
                })
            })
            .flatten();
        if !taking
            && let Some(over) = &l.over
            && self.place(&over.value).is_none()
            && let Some(ty) = self.types.get(&addr(&over.value)).cloned()
            && self.holds(&ty)
        {
            self.drops.held.insert(addr(l));
            self.track(st, &held, over.value.pos(), &ty);
        }
        if let (Some(root), Some(moved)) = (self.consume.take(), st.as_mut()) {
            moved.own.retain(|o| o.name != root);
        }
        let take_elem = taking
            .then(|| {
                let over = l.over.as_ref()?;
                match self.types.get(&addr(&over.value)) {
                    Some(Ty::List(of)) => Some(of[0].clone()),
                    _ => None,
                }
            })
            .flatten();
        let rest = rest_name(l);
        let undiscardable = if let (Some(over), Some(elem)) = (&l.over, &take_elem)
            && undiscardable(self.defs, self.scope, elem).is_some()
        {
            let target = self.place(&over.value).map(|p| written(&p));
            Some((target, elem.clone()))
        } else {
            None
        };
        if taking {
            self.depth += 1;
            if let (Some(over), Some(elem)) = (&l.over, &take_elem) {
                let list_ty = Ty::List(vec![elem.clone()]);
                self.track(st, &rest, over.value.pos(), &list_ty);
            }
        }
        let entry = st.clone();
        let before: Vec<Held> = entry.as_ref().map(|m| m.held.clone()).unwrap_or_default();
        let reused = self.reused.clone();
        self.breaks.push(BreakFrame {
            depth: if taking { self.depth } else { self.depth + 1 },
            exits: Vec::new(),
            undiscardable,
            held_borrow: (!over_borrows.is_empty()).then(|| (held.clone(), over_owned_list)),
        });
        let saved = self.drops.clone();
        // The body is read again, from what is known at the head of the loop
        // when the loop goes round, until that stops changing. What is known
        // is a set of places given away and a set of values held, `join` only
        // adds to them, and each is among the names, fields and places of the
        // function, so it stops growing after a number of rounds bounded by
        // their count. The limit is far above that, so that a mistake in
        // `join` is a failure and not a loop that never ends. A mistake is
        // reported once, however many rounds read it. A value is known by the
        // statement that made it and not by where it has moved to, so a chain
        // of names that a round moves a value along is known after one round,
        // and no program built for this has needed more than three.
        let mut rounds: Vec<State> = Vec::new();
        let mut before_gone: Vec<(Path, Pos)> = Vec::new();
        let mut head = st.clone();
        loop {
            assert!(
                rounds.len() < ROUNDS,
                "what is known at a loop's head never settles"
            );
            let known = self.reused.len();
            // Only what the last look at the body found is where a name is
            // dropped, as it is the one made from what is known at the head
            // when the loop goes round.
            *self.drops = saved.clone();
            // What a `break` of an earlier look gave away was given away by a
            // round the loop can make, so it is gone after the loop whatever
            // a later look finds: a later look reads the body from what is
            // known at the head by then, and a value given away in it again is
            // reported and no longer recorded.
            if let Some(frame) = self.breaks.last_mut() {
                for (moved, _) in frame.exits.drain(..) {
                    for gone in moved.gone {
                        if !before_gone.iter().any(|(p, _)| *p == gone.0) {
                            before_gone.push(gone);
                        }
                    }
                }
            }
            let mut round = head.clone();
            if taking {
                self.depth += 1;
                if let (Some(over), Some(_)) = (&l.over, &round) {
                    let key = discard_slot(&over.name, over.pos, false);
                    self.bind(&mut round, &key, None);
                    if let Some(elem) = &take_elem {
                        self.own(&mut round, &key, over.pos, elem);
                    }
                }
                self.statements(&mut round, &l.body, Flow::Lend);
                let dying = self.dying(&mut round, self.depth);
                if let Some(last) = l.body.last() {
                    self.record(Site::After(addr(last)), dying);
                } else {
                    self.record(Site::Round(addr(l)), dying);
                }
                if let (Some(over), Some(moved)) = (&l.over, &mut round) {
                    let key = discard_slot(&over.name, over.pos, false);
                    let left: Vec<Held> = moved
                        .held
                        .iter()
                        .filter(|h| h.name == key && h.pos == over.pos)
                        .cloned()
                        .collect();
                    if !left.is_empty() {
                        self.dropped(&Some(Moved {
                            held: left,
                            ..Moved::default()
                        }));
                        moved.held.retain(|h| !(h.name == key && h.pos == over.pos));
                    }
                    moved.gone.retain(|(p, _)| p.0 != key);
                }
                self.leave();
            } else {
                if let (Some(range), Some(_)) = (&l.range, &round)
                    && range.name != "_"
                {
                    self.bind(&mut round, &range.name, None);
                }
                if let (Some(over), Some(_)) = (&l.over, &round)
                    && over.name != "_"
                {
                    self.bind(&mut round, &over.name, Some(element.to_string()));
                    if let Some(root) = &root {
                        self.alias.insert(over.name.clone(), root.clone());
                    }
                }
                self.block(&mut round, &l.body, Flow::Lend);
                if !over_borrows.is_empty() {
                    self.check_held_borrow(&round, &held, over_owned_list);
                }
                if is_for_round
                    && let (Some(keys), Some(moved)) = (self.for_split_keys.last(), &mut round)
                {
                    for (_, slot, _) in keys {
                        moved.gone.retain(|(p, _)| p.0 != *slot);
                    }
                }
            }
            let wider = join(head.clone(), round.clone());
            rounds.push(round);
            // The names used after they were given away are known too, as a
            // loop in the body reads them to tell what it is the first to find.
            if same(&wider, &head) && self.reused.len() == known {
                break;
            }
            head = wider;
        }
        if !taking
            && let Some(over) = &l.over
            && over.name != "_"
        {
            self.alias.remove(&over.name);
        }
        if taking {
            if let Some(moved) = &mut head {
                moved.own.retain(|o| o.name != rest);
            }
            self.leave();
        }
        let exits = self
            .breaks
            .pop()
            .map(|frame| frame.exits)
            .unwrap_or_default();
        // The loop ends where a `break` leaves it, and where its range ends.
        // A path that owns what another handed on drops it before it ends, so
        // that every path leaves with the same names owning.
        let natural = (l.range.is_some() || l.over.is_some()).then(|| head.clone());
        let kept: Vec<Own> = intersection(
            (exits.iter().map(|(moved, _)| moved))
                .chain(natural.iter().filter_map(|st| st.as_ref())),
        );
        for (moved, at) in &exits {
            self.record(Site::Leave(*at), extras(moved, &kept));
        }
        if let Some(Some(moved)) = &natural {
            self.record(Site::Done(addr(l)), extras(moved, &kept));
        }
        let mut after: State = None;
        for (exit, _) in exits {
            after = join(after, Some(exit));
        }
        if let Some(moved) = &mut after {
            for (path, at) in before_gone {
                if !moved.gone.iter().any(|(p, _)| *p == path) {
                    moved.gone.push((path, at));
                }
            }
        }
        if l.range.is_some() || l.over.is_some() {
            after = join(after, entry);
            for round in rounds {
                after = join(after, round);
            }
        }
        if taking && let Some(moved) = &mut after {
            moved.own.retain(|o| o.name != rest);
        }
        if !over_borrows.is_empty()
            && let Some(moved) = &mut after
        {
            moved.borrows.retain(|(h, _)| *h != held);
            moved.invalidated.retain(|(h, _, _)| *h != held);
        }
        // A value the loop was entered with and gives away again in each
        // round is reported there, and not also as dropped before the first.
        if let Some(moved) = &mut after {
            moved.held.retain(|h| {
                let again = self.reused.contains(&h.name) && !reused.contains(&h.name);
                !(again && before.iter().any(|b| b.name == h.name && b.pos == h.pos))
            });
        }
        *st = after;
    }

    /// Reports any active loop borrow invalidated before leaving a loop early
    /// (`break` or `return`) or at the end of a round.
    fn check_held_borrow(&mut self, st: &State, held: &str, over_owned_list: bool) {
        if let Some((_, borrowed, at)) = st
            .as_ref()
            .and_then(|m| m.invalidated.iter().find(|(h, _, _)| *h == held).cloned())
        {
            let msg = if over_owned_list {
                format!(
                    "`{}` cannot be changed or given away while a `loop` is reading its owned elements",
                    written(&borrowed)
                )
            } else {
                format!(
                    "`{}` cannot be changed or given away while a `loop` is reading a slice of it",
                    written(&borrowed)
                )
            };
            self.error(at, msg);
        }
    }

    /// Reads a lambda where it is written, as the block it is. What it gives
    /// away of what it did not define or take is spent from here, and the
    /// lambda is called once, so it is passed to a parameter that takes its
    /// function. Its parameter owns what it is given when `takes` says so.
    fn lambda(
        &mut self,
        st: &mut State,
        l: &Lambda,
        takes: &[bool],
        (kept, spawned): (Kept, bool),
    ) {
        let outer = st
            .as_ref()
            .map(|m| m.held.iter().map(|h| (h.name.clone(), h.pos)).collect())
            .unwrap_or_default();
        self.depth += 1;
        self.inside.push(Frame {
            outer,
            depth: self.depth,
            ..Frame::default()
        });
        for (i, param) in l.params.iter().enumerate() {
            let taken = takes.get(i).copied().unwrap_or(false);
            let lent = (!taken).then(|| "this lambda".to_string());
            self.bind(st, &param.0, lent);
            // What a parameter that is taken is given must be taken.
            if let (true, Some(ty)) = (taken, self.types.get(&addr(param))) {
                self.own(st, &param.0, param.1, &ty.clone());
            }
        }
        self.block(st, &l.body, Flow::Returned);
        // What the lambda owns ends with it.
        let dying = self.dying(st, self.depth);
        if let Some(last) = l.body.last() {
            self.record(Site::After(addr(last)), dying);
        }
        self.leave();
        // What the lambda holds ends with it.
        self.dropped(st);
        if let (Some(moved), Some(frame)) = (st.as_mut(), self.inside.last()) {
            moved
                .held
                .retain(|h| frame.outer.iter().any(|(n, p)| *n == h.name && *p == h.pos));
        }
        let mut frame = self.inside.pop().unwrap_or_default();
        // A `mut` the lambda gives away and assigns again on every path out of
        // it holds a value when it returns, as it did when it began: nothing
        // was given away.
        let var = |name: &str| {
            (statements(&self.f.body).into_iter())
                .any(|s| matches!(s, Stmt::Define { name: n, var: true, .. } if n == name))
        };
        let gone_at_end: Vec<&str> = (st.as_ref())
            .map(|m| m.gone.iter().map(|(p, _)| p.0.as_str()).collect())
            .unwrap_or_default();
        let leaves = std::mem::take(&mut frame.leaves);
        frame.gives.retain(|(name, ..)| {
            let paid = var(name)
                && !gone_at_end.contains(&name.as_str())
                && leaves.iter().all(|gone| !gone.contains(name));
            !paid
        });
        if spawned {
            let mut names: Vec<&String> = Vec::new();
            for (name, ..) in &frame.gives {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            let dropped = (names.into_iter())
                .map(|name| Dropped {
                    name: name.clone(),
                    part: Vec::new(),
                    except: Vec::new(),
                })
                .collect();
            self.record(Site::Start(addr(l)), dropped);
        }
        if frame.gives.is_empty() {
            return;
        }
        if kept == Kept::Lent {
            let mut names: Vec<String> = Vec::new();
            for (name, ..) in &frame.gives {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
            let names = names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>();
            let message = format!(
                "this lambda gives away {}, and the function it is passed to may call it more than once",
                names.join(" and ")
            );
            if let Some(error) = self.error(l.pos, message) {
                error.fix =
                    Some("write `take` before the function type of that parameter".to_string());
            }
            return;
        }
        // A function that is taken is called at most once, so it may not call
        // the lambda, and what the lambda gives away is dropped.
        let lacks = frame.gives.iter().find_map(|(name, _, ty)| {
            if kept == Kept::Called {
                return None;
            }
            let ty = ty.as_ref()?;
            let cause = undiscardable(self.defs, self.scope, ty)?;
            Some((name.clone(), ty.clone(), cause))
        });
        if let Some((name, ty, cause)) = lacks {
            let (why, fix) = why_dropped(self.defs, self.scope, &ty, cause);
            let message = format!(
                "this lambda gives away `{name}`, and the function it is passed to may not call it, which drops `{name}`{why}"
            );
            if let Some(error) = self.error(l.pos, message) {
                error.fix = Some(fix);
            }
        }
        // A lambda inside a lambda that gives a name away is called once too.
        if let Some(outer) = self.inside.last_mut() {
            for give in frame.gives {
                if !outer.own.contains(&give.0) {
                    outer.gives.push(give);
                }
            }
        }
    }

    /// Reads a call: each argument is given away when its parameter is
    /// marked `take`, and lent otherwise, and a struct takes what it holds.
    fn call(&mut self, st: &mut State, call: &Call) -> Vec<Path> {
        let defs = self.defs;
        if let Some(receiver_ty) = self.call_trait_calls.get(&addr(call)) {
            let mut arg_borrows: Vec<Path> = Vec::new();
            let recv_res = if let Some(through) = &call.through {
                self.eval(st, through, Flow::Lend)
            } else if let Some((q, qpos)) = &call.qualifier {
                let recv = Expr::Name {
                    name: q.clone(),
                    pos: *qpos,
                };
                self.read(
                    st,
                    &recv,
                    (q.clone(), vec![call.callee.clone()]),
                    Flow::Lend,
                )
            } else {
                let recv = Expr::Name {
                    name: call.callee.clone(),
                    pos: call.name_pos,
                };
                self.read(st, &recv, (call.callee.clone(), Vec::new()), Flow::Lend)
            };
            merge_borrows(&mut arg_borrows, recv_res.borrows);
            for arg in &call.args {
                let res = self.eval(st, &arg.value, Flow::Lend);
                merge_borrows(&mut arg_borrows, res.borrows);
            }
            let arg_ty = match call.args.as_slice() {
                [] => Some(Ty::Nothing),
                [one] => self.types.get(&addr(&one.value)).cloned(),
                many => many
                    .iter()
                    .map(|a| self.types.get(&addr(&a.value)).cloned())
                    .collect::<Option<Vec<_>>>()
                    .map(Ty::Tuple),
            };
            if let Some(arg_ty) = arg_ty
                && !arg_ty.unknown()
            {
                let k = defs.call;
                let types = vec![receiver_ty.clone(), arg_ty, Ty::Unknown];
                if let Found::Yes(_, traits::By::Impl(im, chosen)) =
                    defs.find(k, &types, self.scope, &mut Vec::new())
                    && let Some(info) = &defs.impls[im]
                    && let Some(fi) = traits::trait_function(&defs.file.traits[k], "call")
                {
                    let sol: Vec<Option<Ty>> = chosen.into_iter().map(Some).collect();
                    let what = format!(
                        "the implementation of `{}` chosen here",
                        defs.file.traits[k].name
                    );
                    self.check_bounds(call.pos, &info.fn_scopes[fi], &sol, &what);
                }
            }
            return arg_borrows;
        }
        let name = call.callee.as_str();
        // What each parameter is: marked `take`, and for a function, what
        // marks its own parameters.
        let params: Option<&[Param]> = match &call.qualifier {
            Some((q, at)) if defs.enum_at(*at, q).is_some() => None,
            Some((q, at)) => defs.trait_at(*at, q).and_then(|k| {
                let t = &defs.file.traits[k];
                traits::trait_function(t, name).map(|fi| t.functions[fi].params.as_slice())
            }),
            None if self
                .f
                .params
                .iter()
                .any(|p| p.name == name && p.ty.function) =>
            {
                None
            }
            None if defs.struct_at(call.name_pos, name).is_some() => None,
            None => match defs.function(call.name_pos, name) {
                Some(f) => Some(defs.file.functions[f].params.as_slice()),
                None => defs
                    .trait_fns_at(call.name_pos, name)
                    .next()
                    .map(|(k, fi)| defs.file.traits[k].functions[fi].params.as_slice()),
            },
        };
        let value_fn = self
            .f
            .params
            .iter()
            .find(|p| call.qualifier.is_none() && p.name == name && p.ty.function);
        let constructs = call
            .qualifier
            .as_ref()
            .is_some_and(|(q, at)| defs.enum_at(*at, q).is_some())
            || (call.qualifier.is_none()
                && value_fn.is_none()
                && defs.struct_at(call.name_pos, name).is_some());
        if let Some(f) = value_fn.filter(|f| f.take) {
            self.spend(st, &f.name, call.pos);
        }
        let written = super::written_name(&call.callee);
        let is_device = self.device_calls.contains(&addr(call));
        let handler_body = call.qualifier.is_none()
            && (super::effects_with_and_try::is_arena_call(defs, call)
                || super::effects_with_and_try::is_gpu_cpu_call(defs, call)
                || is_device
                || defs.effect_def_at(call.name_pos, &call.callee).is_some()
                || super::frames::is_frame_call(call)
                // The work of a child runs once, after the call has moved on,
                // and the body of a group runs once, in its scheduler.
                || (matches!(written, "spawn" | "tasks")
                    && defs
                        .function(call.name_pos, &call.callee)
                        .is_some_and(|f| super::of_std(defs.file.functions[f].pos))));
        let mut position = 0;
        let mut given: Vec<(usize, &Expr)> = Vec::new();
        let mut arg_borrows: Vec<Path> = Vec::new();
        let call_holder = format!("<call@{}>", addr(call));
        if let Some(through) = &call.through {
            let res = self.eval(st, through, Flow::Lend);
            merge_borrows(&mut arg_borrows, res.borrows);
        } else {
            let is_value = |n: &str| {
                self.visible.iter().any(|(v, _)| v == n)
                    || self.f.params.iter().any(|p| p.name == n)
            };
            let callee_holder = match &call.qualifier {
                Some((q, _)) if is_value(q) => Some(q.as_str()),
                None if is_value(name) => Some(name),
                _ => None,
            };
            if let Some(holder) = callee_holder
                && let Some(moved) = st.as_ref()
            {
                if value_fn.is_none_or(|f| !f.take) {
                    let path = match &call.qualifier {
                        Some((q, _)) if q == holder => (holder.to_string(), vec![name.to_string()]),
                        _ => (holder.to_string(), Vec::new()),
                    };
                    if let Some((_, at)) = moved.gone.iter().find(|(p, _)| overlap(p, &path)) {
                        let via = (self.via.as_ref())
                            .map(|f| format!(", and `{f}` holds it"))
                            .unwrap_or_default();
                        let message = format!(
                            "`{}` is used here, after it was given away at {}:{}{via}",
                            self::written(&path),
                            at.line,
                            at.col
                        );
                        self.reused.insert(holder.to_string());
                        self.error(call.pos, message);
                    }
                }
                if let Some((_, borrowed, at)) = moved
                    .invalidated
                    .iter()
                    .find(|(h, _, _)| h == holder)
                    .cloned()
                {
                    let via = (self.via.as_ref())
                        .map(|f| format!(", and `{f}` holds it"))
                        .unwrap_or_default();
                    let message = format!(
                        "`{holder}` is used here, after `{}` that it borrows was changed or given away at {}:{}{via}",
                        self::written(&borrowed),
                        at.line,
                        at.col
                    );
                    self.error(call.pos, message);
                }
                let callee_borrows: Vec<Path> = moved
                    .borrows
                    .iter()
                    .filter(|(h, _)| h == holder)
                    .map(|(_, p)| p.clone())
                    .collect();
                merge_borrows(&mut arg_borrows, callee_borrows);
            }
        }
        Self::record_borrows(st, &call_holder, &arg_borrows);
        let base_holder = format!("<update-base@{}>", addr(call));
        let base_is_place = call.base().is_some_and(|b| self.place(&b.value).is_some());
        if let Some(base_arg) = call.base() {
            if base_is_place {
                if let Some(path) = self
                    .borrow_place(&base_arg.value)
                    .or_else(|| self.place(&base_arg.value))
                {
                    Self::record_borrows(st, &base_holder, &[path]);
                }
            } else {
                self.eval_struct_update_base(
                    st,
                    call,
                    base_arg,
                    (name, written, value_fn.is_some()),
                    &call_holder,
                    &mut arg_borrows,
                );
            }
        }
        for (arg_ix, arg) in call.args.iter().enumerate() {
            if (is_device && arg_ix == 0) || arg.spread.is_some() {
                continue;
            }
            let ix = match (&arg.name, params) {
                (Some((n, _)), Some(ps)) => ps.iter().position(|p| p.name == *n),
                (None, Some(ps)) if arg.after => {
                    // A lambda after the call is for the last parameter given by position.
                    ps.iter()
                        .position(|p| p.by_name)
                        .unwrap_or(ps.len())
                        .checked_sub(1)
                }
                (None, Some(_)) => {
                    position += 1;
                    Some(position - 1)
                }
                _ => None,
            };
            let param = ix.and_then(|i| params.and_then(|ps| ps.get(i)));
            if let Some(i) = ix {
                given.push((i, &arg.value));
            }
            // A slice, array, or text cannot be given where a list is taken,
            // as the callee owns and may grow or return it.
            if param.is_some_and(|p| p.take && p.ty.name == "List")
                && let Some(given_ty) = self.types.get(&addr(&arg.value))
                && matches!(given_ty, Ty::Slice(_) | Ty::Array(..) | Ty::Text)
            {
                let (kind, fix) = match given_ty {
                    Ty::Slice(_) => (
                        "a slice, which cannot change",
                        format!(
                            "write `copy({})`, which is a new list",
                            super::written_expr(&arg.value)
                        ),
                    ),
                    Ty::Array(..) => (
                        "an array, which has a fixed size",
                        "give the binding a `List[...]` type".to_string(),
                    ),
                    Ty::Text => (
                        "a text, which cannot change",
                        format!(
                            "write `copy({})`, which is a new list",
                            super::written_expr(&arg.value)
                        ),
                    ),
                    _ => unreachable!(),
                };
                if let Some(error) = self.error(
                    arg.value.pos(),
                    format!("`{written}` takes a list, which it may grow, and this is {kind}"),
                ) {
                    error.fix = Some(fix);
                }
            }
            let flow = match (param, value_fn) {
                _ if constructs => Flow::Stored,
                // The body of a handler the compiler builds runs once, so a
                // function that is called once is given to it as it is.
                _ if handler_body
                    && matches!(&arg.value, Expr::Name { name: n, .. }
                        if self.f.params.iter().any(|p| p.name == *n && p.ty.function && p.take)) =>
                {
                    Flow::Taken(written)
                }
                // `push` takes its list and its item, `append` its list, and
                // `reshape` takes its array (a no-op for `Copy` arrays, and an
                // ownership transfer for non-`Copy` arrays).
                _ if super::lists_and_text::gives_away(defs, call, arg)
                    || super::for_arrays::is_reshape_call(defs, call) =>
                {
                    Flow::Taken(written)
                }
                (Some(p), _) if p.take => Flow::Taken(written),
                (None, Some(f)) => {
                    let at = if arg.name.is_none() && !arg.after {
                        position += 1;
                        position - 1
                    } else {
                        usize::MAX
                    };
                    if f.takes.get(at).copied().unwrap_or(false) {
                        Flow::Taken(written)
                    } else {
                        Flow::Lend
                    }
                }
                _ => Flow::Lend,
            };
            self.marked(call, arg, flow, constructs);
            let keeps_fn = !constructs
                && call.qualifier.is_none()
                && call.through.is_none()
                && ix.is_some_and(|i| {
                    defs.function(call.name_pos, &call.callee)
                        .is_some_and(|fi| defs.signatures[fi].keeps_param(i))
                });
            let materialized_env = matches!(
                self.types.get(&addr(&arg.value)),
                Some(Ty::Struct(e, _)) if defs.env_lambda(*e).is_some()
            );
            let new_borrows = match &arg.value {
                // A lambda that holds names, stored in a field, materialized as
                // a closure value, or passed to a function that stores or
                // returns it, takes the values.
                Expr::Lambda(l)
                    if defs.env_of(l).is_some() && (constructs || keeps_fn || materialized_env) =>
                {
                    self.eval(st, &arg.value, Flow::Stored).borrows
                }
                Expr::Lambda(l) => {
                    // A handler's lambda for an operation owns what the
                    // operation takes, as a function owns what it takes. The
                    // schedulers of `task` are left as they were.
                    let effect = defs
                        .effect_def_at(call.name_pos, &call.callee)
                        .filter(|e| !defs.is_scheduler(*e));
                    let operation: Vec<bool> = match (&arg.name, effect) {
                        (Some((op, _)), Some(e)) => {
                            let def = &defs.file.effects[e];
                            defs.function(def.pos, op)
                                .map(|f| {
                                    defs.file.functions[f]
                                        .params
                                        .iter()
                                        .map(|p| p.take)
                                        .collect()
                                })
                                .unwrap_or_default()
                        }
                        _ => Vec::new(),
                    };
                    let takes = param.map(|p| p.takes.as_slice()).unwrap_or(&operation);
                    let kept = if handler_body {
                        Kept::Called
                    } else if param.is_some_and(|p| p.take) {
                        Kept::Taken
                    } else {
                        Kept::Lent
                    };
                    let spawned = call.qualifier.is_none()
                        && written == "spawn"
                        && defs
                            .function(call.name_pos, &call.callee)
                            .is_some_and(|f| super::of_std(defs.file.functions[f].pos));
                    self.lambda(st, l, takes, (kept, spawned));
                    Vec::new()
                }
                value => {
                    let eval_flow = if keeps_fn { Flow::Stored } else { flow };
                    self.eval(st, value, eval_flow).borrows
                }
            };
            if let Some(moved) = st.as_mut() {
                let bad: Vec<(Path, Pos)> = moved
                    .invalidated
                    .iter()
                    .filter(|(h, _, _)| *h == call_holder)
                    .map(|(_, p, at)| (p.clone(), *at))
                    .collect();
                moved.invalidated.retain(|(h, _, _)| *h != call_holder);
                for (borrowed, at) in bad {
                    self.error(
                        at,
                        format!(
                            "`{}` cannot be changed or given away here while a slice of it is passed to `{written}`",
                            self::written(&borrowed)
                        ),
                    );
                }
                let bad_base: Vec<(Path, Pos)> = moved
                    .invalidated
                    .iter()
                    .filter(|(h, _, _)| *h == base_holder)
                    .map(|(_, p, at)| (p.clone(), *at))
                    .collect();
                moved.invalidated.retain(|(h, _, _)| *h != base_holder);
                for (borrowed, at) in bad_base {
                    self.error(
                        at,
                        format!(
                            "`{}` cannot be changed or given away here while `{written}` reads it as its base",
                            self::written(&borrowed)
                        ),
                    );
                }
            }
            Self::record_borrows(st, &call_holder, &new_borrows);
            merge_borrows(&mut arg_borrows, new_borrows);
        }
        if let Some(moved) = st.as_mut() {
            moved.borrows.retain(|(h, _)| *h != base_holder);
            moved.invalidated.retain(|(h, _, _)| *h != base_holder);
        }
        if base_is_place && let Some(base_arg) = call.base() {
            self.eval_struct_update_base(
                st,
                call,
                base_arg,
                (name, written, value_fn.is_some()),
                &call_holder,
                &mut arg_borrows,
            );
        }
        if let Some(moved) = st.as_mut() {
            moved.borrows.retain(|(h, _)| *h != call_holder);
            moved.invalidated.retain(|(h, _, _)| *h != call_holder);
        }
        if !constructs && value_fn.is_none() && params.is_some() {
            self.generic(call, &given);
        }
        // Where the call is left because the task was asked to end, the function
        // ends what it owns, as it does where it returns.
        let base = self.inside.last().map_or(0, |f| f.depth);
        let owned: Vec<Dropped> = st.as_ref().map_or_else(Vec::new, |moved| {
            (moved.own.iter().filter(|o| o.depth >= base))
                .map(Dropped::whole)
                .collect()
        });
        // A function that holds a handle of `net`, or a file of `fs`, while it may wait
        // must carry the effect of the handle, which a handler answers.
        let held = (st.as_ref()).and_then(|moved| {
            (moved.own.iter().filter(|o| o.depth >= base)).find_map(|o| {
                self.handles
                    .get(&o.name)
                    .map(|t| (o.name.clone(), t.clone()))
            })
        });
        if let Some((_, (ty, needed))) = held
            && self.may_wait(call)
            && let Some(effect) = needed.into_iter().find(|effect| {
                !(defs.resolve_effects(&self.f.effects).iter())
                    .any(|e| e.written(defs.file) == *effect)
            })
        {
            let message = format!(
                "`{}` holds a `{ty}` while it may wait, so it must carry `{effect}`",
                self.f.name
            );
            if let Some(error) = self.error(call.pos, message) {
                error.fix = Some(format!("add `{effect}` to its effects"));
            }
        }
        self.record(Site::Cancel(addr(call)), owned);
        arg_borrows
    }

    /// Checks that an argument is written `take` exactly when the call gives
    /// it away: when it is a name, a field, or an item, its parameter takes
    /// it, and its type has no `Copy` or it is a function that is called once.
    /// A call that leaves `take` out is kept in `unmarked`, for the checker
    /// to write the call as it should be.
    fn marked(&mut self, call: &Call, arg: &Arg, flow: Flow, constructs: bool) {
        if !arg.written || arg.mutable.is_some() {
            return;
        }
        let place = self.written_place(&arg.value);
        let once =
            (self.place(&arg.value)).is_some_and(|p| self.fn_param(&p).is_some_and(|f| f.take));
        let copies = !once && self.copies(&arg.value);
        let taken = matches!(flow, Flow::Taken(_)) && !constructs;
        let callee = written_name(&call.callee);
        let Some(at) = arg.take else {
            if taken && place && !copies {
                let at = arg.value.pos();
                let i = *self.marking.entry(addr(call)).or_insert_with(|| {
                    self.unmarked.push((call.clone(), Vec::new()));
                    self.unmarked.len() - 1
                });
                if !self.unmarked[i].1.contains(&at) {
                    self.unmarked[i].1.push(at);
                }
            }
            return;
        };
        let why = if constructs {
            format!("`{callee}` is made of it, and `take` marks only what a function takes")
        } else if !taken {
            format!("`{callee}` lends it")
        } else if !place {
            "it is a new value, which nothing else holds".to_string()
        } else if copies {
            // A type that is not known, as after a mistake, says nothing.
            let Some(ty) = (self.types.get(&addr(&arg.value))).filter(|ty| !ty.unknown()) else {
                return;
            };
            format!("its type, `{}`, has `Copy`", self.defs.text(ty, self.scope))
        } else {
            return;
        };
        if let Some(error) = self.error(
            at,
            format!("`take` is written before an argument that is not given away, as {why}"),
        ) {
            error.fix = Some("take away `take`".to_string());
        }
    }

    /// Evaluates the `..base` argument of a struct update, checks `take`
    /// markings, refuses implicitly dropping overridden `without Discard`
    /// fields on consuming updates, and records any borrows into `call_holder`.
    fn eval_struct_update_base(
        &mut self,
        st: &mut State,
        call: &Call,
        base_arg: &Arg,
        (name, written, is_value_fn): (&str, &str, bool),
        call_holder: &str,
        arg_borrows: &mut Vec<Path>,
    ) {
        let defs = self.defs;
        let is_struct_update = call.qualifier.is_none()
            && call.through.is_none()
            && !is_value_fn
            && (defs.struct_with_args_at(call.name_pos, name).is_some()
                || self
                    .scope
                    .aliases
                    .iter()
                    .any(|(n, ty)| n == name && matches!(ty, Ty::Struct(..))));
        let (base_flow, consumes_base) = if is_struct_update {
            let copied_non_copy =
                if let Some(Ty::Struct(s, args)) = self.types.get(&addr(&base_arg.value)) {
                    let def = &defs.file.structs[*s];
                    def.fields.iter().enumerate().any(|(i, f)| {
                        let is_overridden = call
                            .field_args()
                            .iter()
                            .any(|a| a.name.as_ref().is_some_and(|(n, _)| n == &f.name));
                        !is_overridden && !copies(defs, self.scope, &defs.fields[*s][i].subst(args))
                    })
                } else {
                    false
                };
            let base_is_place = self.written_place(&base_arg.value);
            let base_copies = self.copies(&base_arg.value);
            let base_is_temp = self.place(&base_arg.value).is_none();
            if let Some(at) = base_arg.take {
                let why = if !base_is_place {
                    Some("it is a new value, which nothing else holds".to_string())
                } else if base_copies {
                    self.types
                        .get(&addr(&base_arg.value))
                        .filter(|ty| !ty.unknown())
                        .map(|ty| {
                            format!("its type, `{}`, has `Copy`", self.defs.text(ty, self.scope))
                        })
                } else {
                    None
                };
                if let Some(why) = why
                    && let Some(error) = self.error(
                        at,
                        format!(
                            "`take` is written before an argument that is not given away, as {why}"
                        ),
                    )
                {
                    error.fix = Some("take away `take`".to_string());
                }
            } else if copied_non_copy && base_is_place {
                let at = base_arg.value.pos();
                let i = *self.marking.entry(addr(call)).or_insert_with(|| {
                    self.unmarked.push((call.clone(), Vec::new()));
                    self.unmarked.len() - 1
                });
                if !self.unmarked[i].1.contains(&at) {
                    self.unmarked[i].1.push(at);
                }
            }
            let consumes =
                (base_arg.take.is_some() && !base_copies) || copied_non_copy || base_is_temp;
            if consumes
                && let Some(Ty::Struct(s, args)) = self.types.get(&addr(&base_arg.value)).cloned()
            {
                let def = &defs.file.structs[s];
                for (i, f) in def.fields.iter().enumerate() {
                    let Some(over_arg) = call
                        .field_args()
                        .iter()
                        .find(|a| a.name.as_ref().is_some_and(|(n, _)| n == &f.name))
                    else {
                        continue;
                    };
                    let field_ty = defs.fields[s][i].subst(&args);
                    if let Some(cause) = undiscardable(defs, self.scope, &field_ty) {
                        let (why, fix) = why_dropped(defs, self.scope, &field_ty, cause);
                        let message = format!(
                            "the old value of `{}` is dropped here, as replacing it discards it{why}",
                            f.name
                        );
                        if let Some(error) = self.error(over_arg.value.pos(), message) {
                            error.fix = Some(fix);
                        }
                    }
                }
            }
            (if consumes { Flow::Stored } else { Flow::Lend }, consumes)
        } else {
            (Flow::Lend, false)
        };
        let new_borrows = self.eval(st, &base_arg.value, base_flow).borrows;
        if consumes_base {
            self.drops.consumed_updates.insert(addr(call));
        }
        if let Some(moved) = st.as_mut() {
            let bad: Vec<(Path, Pos)> = moved
                .invalidated
                .iter()
                .filter(|(h, _, _)| *h == call_holder)
                .map(|(_, p, at)| (p.clone(), *at))
                .collect();
            moved.invalidated.retain(|(h, _, _)| *h != call_holder);
            for (borrowed, at) in bad {
                self.error(
                    at,
                    format!(
                        "`{}` cannot be changed or given away here while a slice of it is passed to `{written}`",
                        self::written(&borrowed)
                    ),
                );
            }
        }
        Self::record_borrows(st, call_holder, &new_borrows);
        merge_borrows(arg_borrows, new_borrows);
    }

    /// Whether the function a call names carries `net`, `time`, or `task`, which
    /// are the effects a task waits in.
    fn may_wait(&self, call: &Call) -> bool {
        let defs = self.defs;
        call.qualifier.is_none()
            && defs.function(call.name_pos, &call.callee).is_some_and(|f| {
                defs.signatures[f].effects.iter().any(|e| {
                    e.declared().is_some_and(|at| {
                        let e = &defs.file.effects[at];
                        super::of_std(e.pos)
                            && matches!(
                                super::written_name(&e.name),
                                "Net" | "Fs" | "Time" | "Tasks"
                            )
                    })
                })
            })
    }

    /// Reads the call of a function that is called once: its first call
    /// spends it, and a second is a second use of a value given away.
    fn spend(&mut self, st: &mut State, name: &str, pos: Pos) {
        let Some(moved) = st else {
            return;
        };
        if let Some((_, at)) = moved.gone.iter().find(|(p, _)| p.0 == name) {
            let message = format!(
                "`{name}` is called here, after it was given away at {}:{}",
                at.line, at.col
            );
            if let Some(error) = self.error(pos, message) {
                error.fix = Some(format!(
                    "call `{name}` once, or write `{name}` without `take` so that it may be called again"
                ));
            }
            return;
        }
        moved.gone.push(((name.to_string(), Vec::new()), pos));
        if let Some(frame) = self.inside.last_mut()
            && !frame.own.contains(name)
        {
            frame.gives.push((name.to_string(), pos, None));
        }
    }

    /// Refuses a call that gives a type parameter of the function, or of the
    /// implementation it chooses, a type that lacks what a bound of the
    /// parameter asks: `Copy` or `Discard`. One mistake is reported for the
    /// call.
    fn generic(&mut self, call: &Call, given: &[(usize, &Expr)]) {
        let defs = self.defs;
        let name = call.callee.as_str();
        let of_trait = match &call.qualifier {
            Some((q, at)) => defs.trait_at(*at, q).and_then(|k| {
                let at = traits::trait_function(&defs.file.traits[k], name);
                at.map(|fi| (k, fi))
            }),
            None if defs.function(call.name_pos, name).is_some() => None,
            None => defs.trait_fns_at(call.name_pos, name).next(),
        };
        let solve = |params: &[(String, Ty)], gives: &Ty, vars: usize| {
            let mut sol: Vec<Option<Ty>> = vec![None; vars];
            for (i, value) in given {
                if let (Some(t), Some((_, p))) = (self.types.get(&addr(*value)), params.get(*i))
                    && !t.unknown()
                {
                    unify(p, t, &mut sol);
                }
            }
            if let Some(t) = self.types.get(&addr(call))
                && !t.unknown()
            {
                unify(gives, t, &mut sol);
            }
            sol
        };
        // The scope that bounds the types, with the types it is given, and
        // what it is, as an error names it.
        let (bounds, sol, what): (&Scope, Vec<Option<Ty>>, String) = if let Some((k, fi)) = of_trait
        {
            let sig = &defs.trait_sigs[k][fi];
            let mut sol = solve(&sig.params, &sig.gives, sig.scope.names.len());
            if !sig.scope.requires.is_empty() {
                defs.complete_outs(&sig.scope.requires, &mut sol, self.scope);
            }
            // The function's own type parameters follow the trait's types.
            let n = defs.file.traits[k].generics.len();
            let outs = &defs.outs[k];
            if sol[..n]
                .iter()
                .zip(outs)
                .any(|(t, out)| t.is_none() && !out)
            {
                return;
            }
            let types: Vec<Ty> = sol[..n]
                .iter()
                .map(|t| t.clone().unwrap_or(Ty::Unknown))
                .collect();
            let what = format!(
                "the implementation of `{}` chosen here",
                defs.file.traits[k].name
            );
            match defs.find(k, &types, self.scope, &mut Vec::new()) {
                Found::Yes(all, traits::By::Impl(i, chosen)) => {
                    let Some(info) = &defs.impls[i] else {
                        return;
                    };
                    for (slot, ty) in sol[..n].iter_mut().zip(&all) {
                        if slot.is_none() {
                            *slot = Some(ty.clone());
                        }
                    }
                    if !sig.scope.requires.is_empty() {
                        defs.complete_outs(&sig.scope.requires, &mut sol, self.scope);
                    }
                    let own = sol.split_off(n);
                    let mut sol: Vec<Option<Ty>> = chosen.into_iter().map(Some).collect();
                    sol.extend(own);
                    if !info.fn_scopes[fi].requires.is_empty() {
                        defs.complete_outs(&info.fn_scopes[fi].requires, &mut sol, self.scope);
                    }
                    (&info.fn_scopes[fi], sol, what)
                }
                // A bound promises the implementation, and the function's own
                // type parameters are bounded as the trait says.
                Found::Yes(all, _) if sol.len() > n => {
                    for (slot, ty) in sol[..n].iter_mut().zip(&all) {
                        if slot.is_none() {
                            *slot = Some(ty.clone());
                        }
                    }
                    if !sig.scope.requires.is_empty() {
                        defs.complete_outs(&sig.scope.requires, &mut sol, self.scope);
                    }
                    let own = sol.split_off(n);
                    let mut sol: Vec<Option<Ty>> = vec![None; n];
                    sol.extend(own);
                    (&sig.scope, sol, what)
                }
                _ => return,
            }
        } else if let Some(f) = defs.function(call.name_pos, name) {
            let sig = &defs.signatures[f];
            let mut sol = solve(&sig.params, &sig.gives, sig.scope.names.len());
            if !sig.scope.requires.is_empty() {
                defs.complete_outs(&sig.scope.requires, &mut sol, self.scope);
            }
            (&sig.scope, sol, format!("`{name}`"))
        } else {
            return;
        };
        self.check_bounds(call.pos, bounds, &sol, &what);
    }

    /// Refuses `of[index]` when the `Index` implementation it chooses asks for
    /// `Copy` or `Discard` on a type parameter that the given type lacks.
    fn indexed(&mut self, pos: Pos, of: &Expr, index: &Expr) {
        let Some(c) = self.types.get(&addr(of)) else {
            return;
        };
        if matches!(
            c,
            Ty::List(_) | Ty::Slice(_) | Ty::Array(..) | Ty::Text | Ty::Unknown
        ) {
            return;
        }
        let Some(i) = self.types.get(&addr(index)) else {
            return;
        };
        if i.unknown() {
            return;
        }
        let defs = self.defs;
        let k = defs.index;
        let types = vec![c.clone(), i.clone(), Ty::Unknown];
        if let Found::Yes(_, traits::By::Impl(im, chosen)) =
            defs.find(k, &types, self.scope, &mut Vec::new())
        {
            let Some(info) = &defs.impls[im] else {
                return;
            };
            let Some(fi) = traits::trait_function(&defs.file.traits[k], "at") else {
                return;
            };
            let sol: Vec<Option<Ty>> = chosen.into_iter().map(Some).collect();
            let what = format!(
                "the implementation of `{}` chosen here",
                defs.file.traits[k].name
            );
            self.check_bounds(pos, &info.fn_scopes[fi], &sol, &what);
        }
    }

    /// Refuses the first type in `sol` that lacks `Copy` or `Discard` where
    /// `bounds` asks for it.
    fn check_bounds(&mut self, pos: Pos, bounds: &Scope, sol: &[Option<Ty>], what: &str) {
        let defs = self.defs;
        for (i, t) in sol.iter().enumerate() {
            let Some(t) = t else {
                continue;
            };
            let mut lacks: Vec<&str> = Vec::new();
            if bounds.copy.get(i).copied().unwrap_or(false) && !copies(defs, self.scope, t) {
                lacks.push("Copy");
            }
            let discards = has_cached((defs, self.scope), DISCARD, t).is_ok();
            if bounds.discard.get(i).copied().unwrap_or(false) && !discards {
                lacks.push("Discard");
            }
            if lacks.is_empty() {
                continue;
            }
            let param = bounds.names.get(i).cloned().unwrap_or_default();
            let message = format!(
                "`{}` has no {}, which {what} needs of `{param}`",
                defs.text(t, self.scope),
                lacks
                    .iter()
                    .map(|l| format!("`{l}`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            );
            // A type that lacks it only because of a type parameter of the
            // caller is mended by a bound there.
            let fix = lacks.iter().find_map(|l| {
                let which = if *l == "Copy" { COPY } else { DISCARD };
                let p = lacking(defs, self.scope, which, t)?;
                Some(format!("write `{}: {l}`", self.scope.names[p]))
            });
            if let Some(error) = self.error(pos, message) {
                error.fix = fix;
            }
            return;
        }
    }
}
